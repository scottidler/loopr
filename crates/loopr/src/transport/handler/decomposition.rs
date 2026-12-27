//! The decomposition of a Plan: ask the model, save the background, save the Works, and
//! start the first Implementers.
//!
//! The background and the Works belong to one decomposition. Only one of a Plan runs at a
//! time (`daemon::runner`), and while it does, only the operator writes the Plan. So the
//! version of the Plan says whether a decomposition is still the current one.

use std::sync::Arc;

use llm::LlmClient;
use store::{PlanUpdateError, PlanUpdateSink};
use tracing::{info, warn};

use crate::daemon::DaemonContext;
use crate::daemon::runner::Ended;

/// Decompose a persisted Plan into Works, persist them, and start the first
/// Implementers. A job of `daemon::runner`, which starts the Director after it
/// and stalls the Plan when this gives up. Runs on a `plan_create_tasks` task
/// (Phase B async ACK), so it carries its own span — `tokio::spawn` detaches it
/// from the handler's span.
///
/// The background is saved before the Works. After a crash in between, the
/// Plan has no Works, and the next start decomposes it again. The other way
/// round, its background would be lost.
#[tracing::instrument(level = "info", skip_all, fields(plan_id = %plan.id))]
pub(crate) async fn decompose_and_dispatch<L>(ctx: &Arc<DaemonContext<L>>, mut plan: domain::Plan) -> Ended
where
    L: LlmClient + Send + Sync + 'static,
{
    if let Err(e) = forget_background(ctx, &mut plan).await {
        return Ended::GaveUp(format!(
            "the background of an earlier decomposition could not be cleared: {e}"
        ));
    }
    let mut stage = llm::StageRun::new(ctx.decomposer_call(&plan.id), "decompose");
    stage.input("plan", &plan);
    stage.input("config", &ctx.decomposer_config);
    let config = decomposer::DecomposerConfig {
        final_audit: ctx.audit_config.enabled,
        ..ctx.decomposer_config.clone()
    };
    stage.start();
    let caught = llm::catch_panic(llm::CallContext::scope(
        stage.context.clone(),
        decomposer::decompose(&plan, &ctx.target, &*ctx.llm, &config),
    ))
    .await;
    match stage.or_panic(caught) {
        Ok(decomposer::Decomposition {
            works,
            background,
            unproven_owners,
        }) => {
            stage.output("background", &background);
            stage.output("unproven_owners", &unproven_owners);
            // Saved together with the background.
            plan.unproven_owners = unproven_owners;
            if let Err(ended) = save_background(ctx, &mut plan, background, &mut stage).await {
                return ended;
            }
            save_and_start_works(ctx, plan, works, stage).await
        }
        Err(e) => {
            stage.fail(&e);
            Ended::GaveUp(format!("the decomposition failed: {e}"))
        }
    }
}

/// Save what no Work owns, and set `plan` to the version with it. Without it, no Work is
/// saved: nobody could see what the decomposition left out.
pub(super) async fn save_background<L>(
    ctx: &Arc<DaemonContext<L>>,
    plan: &mut domain::Plan,
    background: Vec<domain::BackgroundItem>,
    stage: &mut llm::StageRun,
) -> Result<(), Ended>
where
    L: LlmClient + Send + Sync + 'static,
{
    plan.background = Some(background);
    match save_plan(ctx, plan).await {
        Ok(updated_at) => {
            plan.updated_at = updated_at;
            Ok(())
        }
        Err(e) => {
            // The operator has written the Plan in between, perhaps to end it.
            still_current(ctx, plan, stage).await?;
            let reason = format!("the background could not be saved: {e}");
            stage.fail(&reason);
            Err(Ended::GaveUp(reason))
        }
    }
}

/// End `stage` when the Plan is not active any more, or when it was stalled and revived
/// since the version of `plan`. Then the runner begins a new decomposition.
async fn still_current<L>(
    ctx: &Arc<DaemonContext<L>>,
    plan: &domain::Plan,
    stage: &mut llm::StageRun,
) -> Result<(), Ended>
where
    L: LlmClient + Send + Sync + 'static,
{
    let mut stored = plan.clone();
    still_active(ctx, &mut stored, stage).await?;
    if stored.updated_at == plan.updated_at {
        return Ok(());
    }
    let reason = "the Plan was revived during its decomposition, so the result is thrown away".to_string();
    info!(plan_id = %plan.id, "{reason}");
    stage.fail(&reason);
    Err(Ended::Broke(reason))
}

/// Empty the background of a Plan without Works before it is decomposed again.
/// It belongs to a decomposition that was lost, and would pass for the new one
/// if that one failed or could not be saved.
async fn forget_background<L>(ctx: &DaemonContext<L>, plan: &mut domain::Plan) -> Result<(), PlanUpdateError>
where
    L: LlmClient + Send + Sync + 'static,
{
    plan.unproven_owners = None;
    if plan.background.take().is_some() {
        plan.updated_at = save_plan(ctx, plan).await?;
    }
    Ok(())
}

/// Save a change of `plan` that is not one of its status. Only for a Plan
/// without Works: its summary then lists none.
async fn save_plan<L>(ctx: &DaemonContext<L>, plan: &domain::Plan) -> Result<i64, PlanUpdateError>
where
    L: LlmClient + Send + Sync + 'static,
{
    let (role, kind) = (domain::Role::Reactor, domain::TargetKind::Normal);
    ctx.summary_fanout
        .update(plan.clone(), Vec::new(), plan.updated_at, role, kind)
        .await
}

/// Read `plan` again. When it is no longer active or cannot be read, end `stage`
/// and return how the decomposition ends.
async fn still_active<L>(
    ctx: &Arc<DaemonContext<L>>,
    plan: &mut domain::Plan,
    stage: &mut llm::StageRun,
) -> Result<(), Ended>
where
    L: LlmClient + Send + Sync + 'static,
{
    match ctx.store.plans().get(&plan.id).await {
        Ok(current) if current.status == domain::PlanStatus::Active => {
            *plan = current;
            Ok(())
        }
        Ok(current) => {
            info!(plan_id = %plan.id, status = %current.status, "Plan is no longer active; none of its Works starts");
            stage.fail(format!(
                "the Plan is {} by now; none of its Works starts",
                current.status
            ));
            Err(Ended::Done)
        }
        Err(e) => {
            let reason = format!("the Plan could not be read after the decomposition: {e}");
            stage.fail(&reason);
            Err(Ended::GaveUp(reason))
        }
    }
}

/// Save the Works of a decomposition whose background is saved in `plan`, and start them.
/// The operator can end or revive the Plan at any time. So its version is read again under
/// the lock that a revival holds, and its status once more before anything starts.
pub(super) async fn save_and_start_works<L>(
    ctx: &Arc<DaemonContext<L>>,
    mut plan: domain::Plan,
    works: Vec<domain::Work>,
    mut stage: llm::StageRun,
) -> Ended
where
    L: LlmClient + Send + Sync + 'static,
{
    // Until the Works are there: a revival that finds none begins a new decomposition.
    let runners = ctx.runners.lock().await;
    if let Err(ended) = still_current(ctx, &plan, &mut stage).await {
        return ended;
    }
    let count = works.len();
    // F4: persist with collision re-minting. `create_many` now
    // rejects an id that collides with an earlier Plan's Work; on
    // collision we re-mint the batch (remapping the dep edges) and
    // retry, then proceed with the (possibly re-minted) works.
    let (works, ids) = match persist_works_with_remint(&ctx.store, works).await {
        Ok(pair) => pair,
        Err(e) => {
            let reason = format!("the Works could not be saved: {e}");
            stage.fail(&reason);
            return Ended::GaveUp(reason);
        }
    };
    drop(runners);
    // Only now: saving can give the Works new ids.
    stage.output("works", &works);
    // Phase 4: the batch just persisted successfully (Works are
    // created here, not transitioned — `transition_and_persist_work`
    // never runs for a brand-new Work, so this is the correct seam).
    if let Ok(mut snap) = ctx.snapshot.lock() {
        snap.works_created += works.len() as u32;
    } else {
        warn!(plan_id = %plan.id, "decompose_and_dispatch: snapshot Mutex poisoned; works_created dropped");
    }
    if let Err(ended) = still_active(ctx, &mut plan, &mut stage).await {
        return ended;
    }
    stage.succeed();
    // Dep gate: partition into unblocked (all deps Done or
    // no deps) and held (at least one dep not Done). Only
    // unblocked Works get an Implementer spawned immediately;
    // held Works stay Pending and are promoted reactively when
    // their deps reach Done (see promote_unblocked_siblings).
    let graph = domain::WorkGraph::from_works(&works);
    let done: std::collections::HashSet<domain::WorkId> = works
        .iter()
        .filter(|w| w.status == domain::WorkStatus::Done)
        .map(|w| w.id.clone())
        .collect();
    let ready: std::collections::HashSet<domain::WorkId> = graph.ready_set(&done).into_iter().collect();
    let (unblocked, held): (Vec<_>, Vec<_>) = works.iter().partition(|w| ready.contains(&w.id));
    let unblocked_count = unblocked.len();
    let held_count = held.len();
    // Warn on any held Work whose dep ids are not in this
    // batch - indicates a decomposer bug (unknown dep ref).
    for w in &held {
        for dep_id in &w.dependencies {
            if !works.iter().any(|s| &s.id == dep_id) {
                warn!(
                    work_id = %w.id,
                    dep_id = %dep_id,
                    "dep_gate: unknown dep id not in decomposed batch; Work may hang Pending"
                );
            }
        }
    }
    info!(
        plan_id = %plan.id,
        work_count = count,
        ids = ?ids,
        unblocked = unblocked_count,
        held = held_count,
        "plan.create decomposed + persisted"
    );
    for work in unblocked {
        ctx.spawn_implementer_registered(work.clone()).await;
    }
    Ended::Done
}

/// Persist a decomposed Work batch, re-minting ids on collision (F4).
///
/// `WorkId`s are 5-char base36 (~60.4M space), so a fresh decomposition's
/// ids can collide with an earlier Plan's persisted Work. `create_many`
/// now rejects such a collision with `AlreadyExists` (it would otherwise
/// `INSERT OR REPLACE`-overwrite the earlier Work). On collision we
/// re-mint EVERY id in the batch and remap the freshly-built dependency
/// edges (which reference the ids we just minted), then retry. Returns the
/// (possibly re-minted) works alongside their persisted ids so the caller's
/// dep-gate + spawn logic operates on the ids that actually landed on disk.
/// Bounded so a pathological store can't loop forever.
async fn persist_works_with_remint(
    store: &store::Store,
    mut works: Vec<domain::Work>,
) -> Result<(Vec<domain::Work>, Vec<domain::WorkId>), store::StoreError> {
    const MAX_REMINT_ATTEMPTS: usize = 5;
    for attempt in 0..MAX_REMINT_ATTEMPTS {
        match store.works().create_many(works.clone()).await {
            Ok(ids) => return Ok((works, ids)),
            Err(store::StoreError::AlreadyExists { id, .. }) => {
                warn!(
                    colliding_id = %id,
                    attempt = attempt + 1,
                    "create_many id collision; re-minting batch and retrying"
                );
                works = remint_work_batch(works);
            }
            Err(other) => return Err(other),
        }
    }
    Err(store::StoreError::AlreadyExists {
        collection: "works",
        id: format!("re-mint exhausted after {MAX_REMINT_ATTEMPTS} attempts"),
    })
}

/// Re-mint every `WorkId` in the batch and rewrite each Work's dependency
/// edges through the old->new remap. Deps referencing ids absent from the
/// batch are kept verbatim (defensive; the decomposer never emits them).
pub(super) fn remint_work_batch(works: Vec<domain::Work>) -> Vec<domain::Work> {
    let remap: std::collections::HashMap<domain::WorkId, domain::WorkId> =
        works.iter().map(|w| (w.id.clone(), domain::WorkId::new())).collect();
    works
        .into_iter()
        .map(|mut w| {
            w.id = remap.get(&w.id).cloned().expect("every batch id is in the remap");
            w.dependencies = w
                .dependencies
                .iter()
                .map(|d| remap.get(d).cloned().unwrap_or_else(|| d.clone()))
                .collect();
            w
        })
        .collect()
}
