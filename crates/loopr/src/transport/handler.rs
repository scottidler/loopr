//! Exhaustive `ipc::Method` dispatch.
//!
//! Compile-error-driven: adding a variant to `ipc::Method` in a future
//! stage produces a non-exhaustive-match error here. Stage 5 resolves
//! that by adding an arm for `Method::PlanCreate`; the exhaustive match
//! is the mechanism that forces the pair.

use std::sync::Arc;

use tracing::{debug, info, instrument, warn};

use agents::{DirectorDeps, DirectorError, run_director};
use futures_util::FutureExt;
use ipc::{
    BudgetResetResult, BundleSummary, DIRECTOR_CHAT_MESSAGE_BYTE_CAP, DaemonRequest, DaemonResponse,
    DirectorChatParams, DirectorChatResult, DirectorStatusParams, DirectorStatusResult, DirectorStatusSnapshot,
    HandshakeParams, HandshakeResult, Method, PROTOCOL_VERSION, PlanCreateParams, PlanCreateResult, PlanOverrideParams,
    PlanOverrideResult, PlanSummary, RecordGetParams, RecordKind, RecordListParams, RecordResult, RecordsResult,
    RpcError, StatusResult, TickSummary, WorkOverrideParams, WorkOverrideResult, WorkSummary,
};
use llm::LlmClient;
use store::{PlanUpdateError, PlanUpdateSink, StoreError};

use crate::daemon::context::DaemonSpawner;
use crate::daemon::{DAEMON_VERSION, DaemonContext};

/// Per-connection handshake state. Every new connection starts `Pending`;
/// after the client sends `system.handshake` with a matching protocol
/// version the state flips to `Complete`. Any other method received while
/// `Pending` is rejected with `InvalidRequest`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HandshakeState {
    Pending,
    Complete,
}

/// Dispatch a single request to the correct handler. Returns the
/// `DaemonResponse` to be sent back on the wire. Does not perform I/O
/// beyond reading `ctx` fields and allocating the response.
#[instrument(
    name = "ipc.dispatch",
    level = "info",
    skip_all,
    fields(request_id = req.id, method = %req.method, handshake_state = ?state),
)]
pub async fn dispatch<L>(req: &DaemonRequest, state: &mut HandshakeState, ctx: &Arc<DaemonContext<L>>) -> DaemonResponse
where
    L: LlmClient + Send + Sync + 'static,
{
    let method = match Method::try_from(req) {
        Ok(m) => m,
        Err(rpc_err) => {
            warn!(
                request_id = req.id,
                method = %req.method,
                error = %rpc_err,
                "rejected: method-not-found or invalid-params"
            );
            return DaemonResponse::err(req.id, rpc_err);
        }
    };

    // Handshake ordering enforcement (Stage 3 contract).
    if matches!(state, HandshakeState::Pending) && !matches!(method, Method::Handshake(_)) {
        warn!(
            request_id = req.id,
            method = %req.method,
            "rejected: handshake required first"
        );
        return DaemonResponse::err(
            req.id,
            RpcError::InvalidRequest(format!("handshake required before: {}", req.method)),
        );
    }

    // Exhaustive match: adding a variant to ipc::Method causes a compile
    // error here. Stage 5+ adds arms alongside the ipc::Method additions.
    match method {
        Method::Handshake(params) => handle_handshake(req.id, params, state),
        Method::Status => handle_status(req.id, ctx).await,
        Method::PlanCreate(params) => handle_plan_create(req.id, params, ctx).await,
        Method::RecordList(params) => handle_record_list(req.id, params, ctx).await,
        Method::RecordGet(params) => handle_record_get(req.id, params, ctx).await,
        Method::DirectorChat(params) => handle_director_chat(req.id, params, ctx).await,
        Method::PlanOverride(params) => handle_plan_override(req.id, params, ctx).await,
        Method::WorkOverride(params) => handle_work_override(req.id, params, ctx).await,
        Method::DirectorStatus(params) => handle_director_status(req.id, params, ctx).await,
        Method::BudgetReset => handle_budget_reset(req.id, ctx),
        // `events.subscribe` is a LONG-LIVED stream intercepted in
        // `transport::server::handle_client` BEFORE it reaches this
        // one-shot dispatcher (see `serve_event_stream`). Reaching this arm
        // means a caller routed the stream method through the
        // request/response path, which cannot carry a stream — reject it
        // loudly rather than pretend to serve it.
        Method::EventsSubscribe => {
            warn!(
                request_id = req.id,
                "events.subscribe routed through one-shot dispatch; must be served as a stream"
            );
            DaemonResponse::err(
                req.id,
                RpcError::InvalidRequest("events.subscribe is a streaming method; open it as a subscription".into()),
            )
        }
    }
}

fn handle_handshake(id: u64, params: HandshakeParams, state: &mut HandshakeState) -> DaemonResponse {
    if params.protocol_version != PROTOCOL_VERSION {
        warn!(
            request_id = id,
            client_version = params.protocol_version,
            daemon_version = PROTOCOL_VERSION,
            "handshake: protocol version mismatch"
        );
        return DaemonResponse::err(
            id,
            RpcError::protocol_version_mismatch(params.protocol_version, PROTOCOL_VERSION),
        );
    }
    // Phase 6: record the caller's session-id on the current span (the
    // enclosing `ipc.connection` span in `transport::server`). Every event
    // emitted on this connection inherits `client_session_id` for easier
    // correlation across the daemon's log and the client's log. Absent
    // session-id means the caller did not advertise one (legacy client or
    // daemon-internal call) — in that case we omit the field rather than
    // recording an empty placeholder.
    if let Some(ref sid) = params.session_id {
        tracing::Span::current().record("client_session_id", sid.as_str());
        tracing::info!(request_id = id, client_session_id = %sid, "handshake: client session attached");
    } else {
        tracing::info!(request_id = id, "handshake: client did not advertise session_id");
    }
    *state = HandshakeState::Complete;
    let result = HandshakeResult {
        protocol_version: PROTOCOL_VERSION,
        daemon_version: DAEMON_VERSION.to_string(),
    };
    match serde_json::to_value(&result) {
        Ok(v) => DaemonResponse::ok(id, v),
        Err(e) => DaemonResponse::err(id, RpcError::Internal(format!("serialize handshake: {e}"))),
    }
}

#[instrument(name = "ipc.status", level = "debug", skip_all, fields(request_id = id))]
async fn handle_status<L: LlmClient + Send + Sync + 'static>(id: u64, ctx: &Arc<DaemonContext<L>>) -> DaemonResponse {
    // Plans/Works/Bundles are each read once and reused for both the
    // legacy scalar counts (active_plans/active_works) and the Phase 16
    // per-plan rollups below. A store-read failure on any collection
    // degrades to an empty Vec (with a warn!) rather than failing the
    // whole status request — the daemon's other collections may still
    // read fine, and a degraded status beats no status.
    let plans = match ctx.store.plans().list().await {
        Ok(plans) => plans,
        Err(e) => {
            warn!(request_id = id, error = %e, "system.status: plans().list() failed; reporting no plans");
            Vec::new()
        }
    };
    let works = match ctx.store.works().list().await {
        Ok(works) => works,
        Err(e) => {
            warn!(request_id = id, error = %e, "system.status: works().list() failed; reporting no works");
            Vec::new()
        }
    };
    let bundles = match ctx.store.bundles().list().await {
        Ok(bundles) => bundles,
        Err(e) => {
            warn!(request_id = id, error = %e, "system.status: bundles().list() failed; reporting no bundles");
            Vec::new()
        }
    };

    let active_plans = plans.iter().filter(|p| p.status == domain::PlanStatus::Active).count() as u32;
    let active_works = works.iter().filter(|w| !w.status.is_terminal()).count() as u32;

    let plan_rollups = plans
        .iter()
        .map(|plan| build_plan_rollup(plan, &works, &bundles, ctx))
        .collect();

    let cost_so_far_usd = ctx.snapshot.lock().map(|s| s.llm_cost_micros).unwrap_or(0) as f64 / 1_000_000.0;

    let result = StatusResult {
        started_at: ctx.started_at.to_rfc3339(),
        pid: ctx.pid,
        active_plans,
        active_works,
        cost_so_far_usd,
        plans: plan_rollups,
    };
    match serde_json::to_value(&result) {
        Ok(v) => DaemonResponse::ok(id, v),
        Err(e) => DaemonResponse::err(id, RpcError::Internal(format!("serialize status: {e}"))),
    }
}

/// Build one Plan's `PlanRollup` (Phase 16 of
/// `docs/design/2026-07-11-verified-swarm.md`) from the daemon's
/// already-fetched Works/Bundles collections. `O(works + bundles)` per
/// Plan; called once per Plan by `handle_status`, so the overall cost is
/// `O(plans * (works + bundles))` — acceptable at the "fat status is a
/// once-per-operator-glance call" scale this phase targets.
fn build_plan_rollup<L: LlmClient + Send + Sync + 'static>(
    plan: &domain::Plan,
    works: &[domain::Work],
    bundles: &[domain::Bundle],
    ctx: &Arc<DaemonContext<L>>,
) -> ipc::PlanRollup {
    let plan_works: Vec<&domain::Work> = works.iter().filter(|w| w.parent_id == plan.id).collect();

    let mut works_by_state: std::collections::BTreeMap<String, u32> = std::collections::BTreeMap::new();
    let mut total_attempts: u32 = 0;
    for w in &plan_works {
        *works_by_state.entry(w.status.to_string()).or_insert(0) += 1;
        total_attempts = total_attempts.saturating_add(w.attempt_count);
    }

    let plan_work_ids: std::collections::HashSet<&domain::WorkId> = plan_works.iter().map(|w| &w.id).collect();
    let mut bundles_by_state: std::collections::BTreeMap<String, u32> = std::collections::BTreeMap::new();
    for b in bundles.iter().filter(|b| plan_work_ids.contains(&b.work_id)) {
        *bundles_by_state.entry(b.status.to_string()).or_insert(0) += 1;
    }

    let director_mode = ctx
        .director_statuses
        .read()
        .ok()
        .and_then(|m| m.get(&plan.id).map(|s| s.mode.as_str().to_string()));

    // Stuck: the Plan itself is Stalled, or its live Director has
    // escalated to NeedsOperator — both are states an automatic dispatch
    // cannot resolve; only operator intervention can.
    let stuck = plan.status == domain::PlanStatus::Stalled || director_mode.as_deref() == Some("NeedsOperator");

    ipc::PlanRollup {
        plan_id: plan.id.to_string(),
        plan_status: plan.status.to_string(),
        works_by_state,
        bundles_by_state,
        director_mode,
        total_attempts,
        stuck,
    }
}

/// `budget.reset` (Phase 15 of `docs/design/2026-07-11-verified-swarm.md`):
/// clear the daemon's one-shot per-run budget soft-pause guard so a
/// budget-tripped daemon resumes spawning new implementers/Directors on
/// its next reactive sweep. Synchronous and infallible (a single atomic
/// swap), so no `.await` and no error arm.
#[instrument(name = "ipc.budget_reset", level = "info", skip_all, fields(request_id = id))]
fn handle_budget_reset<L: LlmClient + Send + Sync + 'static>(id: u64, ctx: &Arc<DaemonContext<L>>) -> DaemonResponse {
    let was_tripped = ctx.reset_budget_event();
    info!(request_id = id, was_tripped, "budget.reset: soft-pause guard cleared");
    let result = BudgetResetResult { was_tripped };
    match serde_json::to_value(result) {
        Ok(v) => DaemonResponse::ok(id, v),
        Err(e) => DaemonResponse::err(id, RpcError::Internal(format!("serialize budget.reset: {e}"))),
    }
}

#[instrument(
    name = "ipc.plan_create",
    level = "info",
    skip_all,
    fields(request_id = id, goal_len = params.goal.len(), plan_id = tracing::field::Empty),
)]
async fn handle_plan_create<L>(id: u64, params: PlanCreateParams, ctx: &Arc<DaemonContext<L>>) -> DaemonResponse
where
    L: LlmClient + Send + Sync + 'static,
{
    // Stage 8 wiring: construct Plan first (generates PlanId in memory) so
    // we have the branch name before any store write. Then create the
    // integration branch BEFORE persisting anything; if git fails we bail
    // without leaving orphan Plan/Work records on disk. Plan::new births
    // PlanStatus::Active, so no Draft->Active transition is needed here.
    let plan = domain::Plan::new(params.goal);
    let plan_snapshot = plan.clone();
    tracing::Span::current().record("plan_id", plan.id.to_string().as_str());

    // Phase C: only create the per-Plan integration branch in the default
    // (branch) mode. Under the no-branch override the Integrator merges
    // onto the checked-out branch, so there is nothing to create here.
    if ctx.integrator_config.integration_branch
        && let Err(e) = crate::daemon::git::ensure_integration_branch(&ctx.target, &plan.id).await
    {
        warn!(request_id = id, plan_id = %plan.id, error = %e, "plan.create failed at integration-branch creation");
        return DaemonResponse::err(
            id,
            RpcError::Internal(format!("integration branch creation failed: {e}")),
        );
    }

    if let Err(e) = ctx.store.plans().create(plan.clone()).await {
        warn!(request_id = id, error = %e, "plan.create failed at store");
        // We may have just created the per-Plan integration branch above;
        // a Plan-persist failure would otherwise orphan it. Best-effort
        // delete so a failed plan.create leaves no `loopr/plan-<id>` ref.
        if ctx.integrator_config.integration_branch {
            crate::daemon::git::delete_integration_branch(&ctx.target, &plan.id).await;
        }
        return DaemonResponse::err(id, map_store_error(e));
    }

    // Phase 4: the Plan record just persisted successfully (creation, not
    // a status transition — `transition_and_persist_plan` never runs for
    // a brand-new Plan, so this is the correct seam for the counter).
    if let Ok(mut snap) = ctx.snapshot.lock() {
        snap.plans_created += 1;
    } else {
        warn!(
            request_id = id,
            "plan.create: snapshot Mutex poisoned; plans_created dropped"
        );
    }

    // Phase B (async ACK): the Plan is persisted, so the client can be
    // told its id now. Decompose (an ~18s LLM call) + Works persist + the
    // initial Implementer/Director spawns run on a daemon-owned task in
    // `plan_create_tasks`, drained FIRST at shutdown (root of the spawn
    // DAG). This restores Stage 4's ACK-and-exit intent: the client no
    // longer blocks on decompose and never trips the request timeout on a
    // successful Plan.
    {
        let task_ctx = Arc::clone(ctx);
        let plan_for_task = plan_snapshot.clone();
        ctx.plan_create_tasks.lock().await.spawn(async move {
            if task_ctx.shutting_down.load(std::sync::atomic::Ordering::Relaxed) {
                return;
            }
            decompose_and_dispatch(&task_ctx, plan_for_task, id).await;
        });
    }

    let result = PlanCreateResult { plan: plan_snapshot };
    match serde_json::to_value(&result) {
        Ok(v) => DaemonResponse::ok(id, v),
        Err(e) => DaemonResponse::err(id, RpcError::Internal(format!("serialize plan.create: {e}"))),
    }
}

/// Decompose a persisted Plan into Works, persist them, and spawn the
/// initial Implementers + the per-Plan Director. Runs on a
/// `plan_create_tasks` task (Phase B async ACK), so it carries its own
/// span — `tokio::spawn` detaches it from the handler's span.
///
/// The background is saved before the Works. After a crash in between, the
/// Plan has no Works, and the next start decomposes it again. The other way
/// round, its background would be lost.
///
/// On an error the Plan stalls, with the reason.
#[tracing::instrument(level = "info", skip_all, fields(request_id, plan_id = %plan.id))]
pub(crate) async fn decompose_and_dispatch<L>(ctx: &Arc<DaemonContext<L>>, mut plan: domain::Plan, request_id: u64)
where
    L: LlmClient + Send + Sync + 'static,
{
    let mut stage = llm::StageRun::new(ctx.decomposer_call(&plan.id), "decompose");
    stage.input("plan", &plan);
    stage.input("config", &ctx.decomposer_config);
    stage.start();
    let caught = llm::catch_panic(llm::CallContext::scope(
        stage.context.clone(),
        decomposer::decompose(&plan, &ctx.target, &*ctx.llm, &ctx.decomposer_config),
    ))
    .await;
    match stage.or_panic(caught) {
        Ok(decomposer::Decomposition { works, background }) => {
            stage.output("background", &background);
            save_background(ctx, &plan.id, background).await;
            save_and_start_works(ctx, plan, works, request_id, stage).await;
        }
        Err(e) => {
            warn!(
                request_id,
                plan_id = %plan.id,
                error = %e,
                "plan.create persisted Plan but decomposer failed; Plan -> Stalled"
            );
            stage.fail(&e);
            stall_plan(ctx, &mut plan, format!("the decomposition failed: {e}")).await;
        }
    }
}

/// Save what no Work owns, unless the Plan is no longer active: the model takes
/// long enough for the operator to abandon it.
///
/// A failed read or write does not stop the Plan. The background is then "not
/// recorded", and the trace has the list.
async fn save_background<L>(ctx: &DaemonContext<L>, plan_id: &domain::PlanId, background: Vec<domain::BackgroundItem>)
where
    L: LlmClient + Send + Sync + 'static,
{
    loop {
        let mut plan = match ctx.store.plans().get(plan_id).await {
            Ok(plan) if plan.status == domain::PlanStatus::Active => plan,
            Ok(_) => return,
            Err(e) => {
                warn!(plan_id = %plan_id, error = %e, "Plan not readable; background not saved");
                return;
            }
        };
        plan.background = Some(background.clone());
        match save_plan(ctx, &plan).await {
            Ok(_) => return,
            // Somebody else wrote the Plan after the read, perhaps to end it.
            Err(PlanUpdateError::Stale { .. }) => continue,
            Err(e) => {
                warn!(plan_id = %plan_id, error = %e, "background not saved; the Plan goes on without it");
                return;
            }
        }
    }
}

/// Empty the background of a Plan without Works before it is decomposed again.
/// It belongs to a decomposition that was lost, and would pass for the new one
/// if that one failed or could not be saved.
pub(crate) async fn forget_background<L>(ctx: &DaemonContext<L>, plan: &mut domain::Plan) -> Result<(), PlanUpdateError>
where
    L: LlmClient + Send + Sync + 'static,
{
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

/// Read `plan` again, and end `stage` when it is no longer active. A Plan that
/// cannot be read stalls, so that the operator sees it.
async fn still_active<L>(ctx: &Arc<DaemonContext<L>>, plan: &mut domain::Plan, stage: &mut llm::StageRun) -> bool
where
    L: LlmClient + Send + Sync + 'static,
{
    match ctx.store.plans().get(&plan.id).await {
        Ok(current) if current.status == domain::PlanStatus::Active => {
            *plan = current;
            true
        }
        Ok(current) => {
            info!(plan_id = %plan.id, status = %current.status, "Plan is no longer active; none of its Works starts");
            stage.fail(format!(
                "the Plan is {} by now; none of its Works starts",
                current.status
            ));
            false
        }
        Err(e) => {
            warn!(plan_id = %plan.id, error = %e, "Plan not readable after the decomposition; Plan -> Stalled");
            let reason = format!("the Plan could not be read after the decomposition: {e}");
            stage.fail(&reason);
            stall_plan(ctx, plan, reason).await;
            false
        }
    }
}

/// Save the Works of a decomposition, and start them and the Director. The
/// operator can end the Plan at any time, so its status is read again right
/// before the Works are saved, and again before anything starts.
async fn save_and_start_works<L>(
    ctx: &Arc<DaemonContext<L>>,
    mut plan: domain::Plan,
    works: Vec<domain::Work>,
    request_id: u64,
    mut stage: llm::StageRun,
) where
    L: LlmClient + Send + Sync + 'static,
{
    if !still_active(ctx, &mut plan, &mut stage).await {
        return;
    }
    let count = works.len();
    // F4: persist with collision re-minting. `create_many` now
    // rejects an id that collides with an earlier Plan's Work; on
    // collision we re-mint the batch (remapping the dep edges) and
    // retry, then proceed with the (possibly re-minted) works.
    let (works, ids) = match persist_works_with_remint(&ctx.store, works).await {
        Ok(pair) => pair,
        Err(e) => {
            warn!(
                request_id,
                plan_id = %plan.id,
                error = %e,
                "plan.create persisted Plan but works.create_many failed; Plan -> Stalled"
            );
            let reason = format!("the Works could not be saved: {e}");
            stage.fail(&reason);
            stall_plan(ctx, &mut plan, reason).await;
            return;
        }
    };
    // Only now: saving can give the Works new ids.
    stage.output("works", &works);
    // Phase 4: the batch just persisted successfully (Works are
    // created here, not transitioned — `transition_and_persist_work`
    // never runs for a brand-new Work, so this is the correct seam).
    if let Ok(mut snap) = ctx.snapshot.lock() {
        snap.works_created += works.len() as u32;
    } else {
        warn!(request_id, plan_id = %plan.id, "decompose_and_dispatch: snapshot Mutex poisoned; works_created dropped");
    }
    if !still_active(ctx, &mut plan, &mut stage).await {
        return;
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
        request_id,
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
    spawn_director_for_plan(ctx, plan.id.clone()).await;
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
fn remint_work_batch(works: Vec<domain::Work>) -> Vec<domain::Work> {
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

/// Transition a Plan to `Stalled` (Reactor role) after a decompose or
/// Works-persist failure, so the operator sees a stuck Plan via
/// `loopr plans` / `loopr show` instead of a deceptive `Active` Plan
/// with zero Works and no Director. Best-effort: a failed transition is
/// logged, not propagated (the client already received its ACK). Recovery
/// is the operator's `loopr plan override <id> --to active`, which decomposes
/// it again.
async fn stall_plan<L>(ctx: &Arc<DaemonContext<L>>, plan: &mut domain::Plan, reason: String)
where
    L: LlmClient + Send + Sync + 'static,
{
    if let Err(e) = crate::daemon::context::stall_and_persist_plan(
        &*ctx.summary_fanout,
        plan,
        Vec::new(),
        reason,
        domain::Role::Reactor,
    )
    .await
    {
        warn!(plan_id = %plan.id, error = %e, "failed to transition Plan -> Stalled after decompose failure");
    }
}

/// Handle `record.list`. Fetches the full records for the requested kind
/// from the store, then projects each into its summary type so the
/// response stays well under the 1 MiB IPC frame cap. See
/// `docs/design/2026-04-23-cli-plumbing-shape.md`.
#[instrument(
    name = "ipc.record_list",
    level = "debug",
    skip_all,
    fields(request_id = id, kind = ?params.kind),
)]
async fn handle_record_list<L: LlmClient + Send + Sync + 'static>(
    id: u64,
    params: RecordListParams,
    ctx: &Arc<DaemonContext<L>>,
) -> DaemonResponse {
    let result = match params.kind {
        RecordKind::Plan => match ctx.store.plans().list().await {
            Ok(plans) => RecordsResult::Plans(plans.iter().map(PlanSummary::from).collect()),
            Err(e) => return store_err_response(id, e, "plans"),
        },
        RecordKind::Work => match ctx.store.works().list().await {
            Ok(works) => RecordsResult::Works(works.iter().map(WorkSummary::from).collect()),
            Err(e) => return store_err_response(id, e, "works"),
        },
        RecordKind::Bundle => match ctx.store.bundles().list().await {
            Ok(bundles) => RecordsResult::Bundles(bundles.iter().map(BundleSummary::from).collect()),
            Err(e) => return store_err_response(id, e, "bundles"),
        },
        RecordKind::Tick => match ctx.store.ticks().list().await {
            Ok(ticks) => RecordsResult::Ticks(ticks.iter().map(TickSummary::from).collect()),
            Err(e) => return store_err_response(id, e, "ticks"),
        },
    };
    match serde_json::to_value(&result) {
        Ok(v) => DaemonResponse::ok(id, v),
        Err(e) => DaemonResponse::err(id, RpcError::Internal(format!("serialize record.list: {e}"))),
    }
}

/// Handle `record.get`. Routes by id prefix to the right store accessor
/// and returns the full record wrapped in `RecordResult`. The prefix
/// literals mirror the `$prefix` arguments to the `id_type!` macro
/// invocations in `crates/domain/src/id.rs`.
#[instrument(
    name = "ipc.record_get",
    level = "debug",
    skip_all,
    fields(request_id = id, record_id = %params.id),
)]
async fn handle_record_get<L: LlmClient + Send + Sync + 'static>(
    id: u64,
    params: RecordGetParams,
    ctx: &Arc<DaemonContext<L>>,
) -> DaemonResponse {
    use std::str::FromStr;
    let prefix = params.id.split('-').next().unwrap_or("");
    let result = match prefix {
        "pl" => match domain::PlanId::from_str(&params.id) {
            Ok(pid) => match ctx.store.plans().get(&pid).await {
                Ok(plan) => RecordResult::Plan(plan),
                Err(e) => return store_err_response(id, e, "plans"),
            },
            Err(never) => match never {},
        },
        "wk" => match domain::WorkId::from_str(&params.id) {
            Ok(wid) => match ctx.store.works().get(&wid).await {
                Ok(work) => RecordResult::Work(work),
                Err(e) => return store_err_response(id, e, "works"),
            },
            Err(never) => match never {},
        },
        "bd" => match domain::BundleId::from_str(&params.id) {
            Ok(bid) => match ctx.store.bundles().get(&bid).await {
                Ok(bundle) => RecordResult::Bundle(bundle),
                Err(e) => return store_err_response(id, e, "bundles"),
            },
            Err(never) => match never {},
        },
        "tk" => match domain::TickId::from_str(&params.id) {
            Ok(tid) => match ctx.store.ticks().get(&tid).await {
                Ok(tick) => RecordResult::Tick(tick),
                Err(e) => return store_err_response(id, e, "ticks"),
            },
            Err(never) => match never {},
        },
        _ => {
            return DaemonResponse::err(
                id,
                RpcError::InvalidParams(format!(
                    "unknown id prefix in `{}`; expected one of: pl-, wk-, bd-, tk-",
                    params.id
                )),
            );
        }
    };
    let value = match serde_json::to_value(&result) {
        Ok(v) => v,
        Err(e) => return DaemonResponse::err(id, RpcError::Internal(format!("serialize record.get: {e}"))),
    };
    // Length-check BEFORE send: `record.get` returns one full record
    // (unlike `record.list`, which already projects into byte-bounded
    // summaries — see that handler's doc comment), so an outsized field
    // on a single record can produce a line over `ipc::MAX_LINE_BYTES`.
    // Left unchecked, the encode-time `LinesCodec` rejection surfaces at
    // `transport/server.rs`'s response-send site as a generic "response
    // send failed" and drops the connection; checking here instead
    // returns a typed, recoverable `RpcError` and the connection
    // survives to serve the client's next request.
    let encoded_len = match serde_json::to_string(&value) {
        Ok(s) => s.len(),
        Err(e) => return DaemonResponse::err(id, RpcError::Internal(format!("serialize record.get: {e}"))),
    };
    if encoded_len > RECORD_GET_MAX_RESULT_BYTES {
        warn!(
            request_id = id,
            record_id = %params.id,
            encoded_len,
            limit = RECORD_GET_MAX_RESULT_BYTES,
            "record.get result exceeds frame size budget"
        );
        return DaemonResponse::err(
            id,
            RpcError::PayloadTooLarge(format!(
                "record {} serializes to {encoded_len} bytes, over the {RECORD_GET_MAX_RESULT_BYTES}-byte \
                 record.get budget (frame cap {} bytes)",
                params.id,
                ipc::MAX_LINE_BYTES
            )),
        );
    }
    DaemonResponse::ok(id, value)
}

/// Safety margin `record.get` reserves below `ipc::MAX_LINE_BYTES` for the
/// `DaemonResponse` envelope (`{"id":...,"result":...}` wrapping) around
/// the record payload, so a record that just barely fits on its own still
/// fits once framed. `record.list` does not need an equivalent const: it
/// already projects into summaries kept well under the cap by construction
/// (see `handle_record_list`'s doc comment).
const RECORD_GET_ENVELOPE_MARGIN_BYTES: usize = 4096;

/// Byte ceiling on a single `record.get` result payload (the serialized
/// `RecordResult`, before the `DaemonResponse` envelope is added).
const RECORD_GET_MAX_RESULT_BYTES: usize = ipc::MAX_LINE_BYTES - RECORD_GET_ENVELOPE_MARGIN_BYTES;

/// Handle `director.chat`: persist an operator message as an
/// `OperatorNote` routed to the named Plan's Director task. Phase 8
/// of `docs/design/2026-05-09-director-phase-2.md`.
///
/// Steps:
/// 1. Parse `plan_id` (PlanId::from_str is Infallible; string parse
///    just wraps it). Validate the Plan exists by fetching it from
///    the store; missing -> `RpcError::NotFound`.
/// 2. Truncate the message at
///    `DIRECTOR_CHAT_MESSAGE_BYTE_CAP` and append a marker so the
///    LLM sees a bounded payload (prompt-injection-by-volume bound).
/// 3. Construct an `OperatorNote` with the daemon's resolved `USER`
///    env var as author (falls back to `"operator"` if unset).
/// 4. Persist via `NotesStore::create`. Phase 9 will add the
///    `Notify::notify_one()` wakeup on the per-Plan `Arc<Notify>`;
///    this handler only persists so a daemon downtime cannot lose
///    the note.
#[instrument(
    name = "ipc.director_chat",
    level = "info",
    skip_all,
    fields(
        request_id = id,
        plan_id = %params.plan_id,
        message_bytes = params.message.len(),
        note_id = tracing::field::Empty,
    ),
)]
async fn handle_director_chat<L>(id: u64, params: DirectorChatParams, ctx: &Arc<DaemonContext<L>>) -> DaemonResponse
where
    L: LlmClient + Send + Sync + 'static,
{
    use std::str::FromStr;
    let plan_id = match domain::PlanId::from_str(&params.plan_id) {
        Ok(p) => p,
        Err(_) => {
            // PlanId::from_str is Infallible; this branch is
            // unreachable but the match is here for forward
            // compatibility if the typed-id parse ever gains
            // validation.
            return DaemonResponse::err(
                id,
                RpcError::InvalidParams(format!("plan_id parse failed: {}", params.plan_id)),
            );
        }
    };

    // Validate the Plan exists. The Plan record itself is not modified
    // by `director.chat`; this is a foreign-key check only.
    if let Err(e) = ctx.store.plans().get(&plan_id).await {
        warn!(request_id = id, plan_id = %plan_id, error = %e, "director.chat: plan not found");
        return DaemonResponse::err(id, map_store_error(e));
    }

    let message = truncate_chat_message(&params.message);
    let author = std::env::var("USER").unwrap_or_else(|_| "operator".to_string());
    let note = domain::OperatorNote::new(plan_id.clone(), author, message);
    let note_id = note.id.clone();
    tracing::Span::current().record("note_id", note_id.to_string().as_str());

    if let Err(e) = ctx.store.notes().create(note).await {
        warn!(request_id = id, error = %e, "director.chat: note create failed");
        return DaemonResponse::err(id, map_store_error(e));
    }

    info!(
        request_id = id,
        note_id = %note_id,
        "director.chat: note persisted"
    );

    // Phase 9: wake the Director task. The Notify is per-Plan; absence
    // from the map means either the Plan has no live Director (terminal
    // or pre-startup-reconcile) or the Director will pick up the note
    // on its next iteration via `list_unread_notes_for_plan`. Either
    // way, missing the wake-up is recoverable (latency-only).
    if let Some(notify) = ctx.operator_notifies.read().await.get(&plan_id) {
        notify.notify_one();
        debug!(request_id = id, plan_id = %plan_id, "director.chat: wakeup signalled");
    } else {
        debug!(
            request_id = id,
            plan_id = %plan_id,
            "director.chat: no live Director Notify; note will be picked up on next iteration"
        );
    }

    let result = DirectorChatResult {
        note_id: note_id.to_string(),
    };
    match serde_json::to_value(&result) {
        Ok(v) => DaemonResponse::ok(id, v),
        Err(e) => DaemonResponse::err(id, RpcError::Internal(format!("serialize director.chat: {e}"))),
    }
}

/// Handle `plan.override`. The operator nominates a target status; the
/// daemon runs `Plan::override_status(target, Role::Director)` and
/// persists the result. Today the only practical case is `Stalled ->
/// Active` (revive an escalated Plan). On the successful Stalled ->
/// Active transition, the daemon respawns a Director task for the
/// Plan so the operator does not need to restart the daemon to resume
/// supervision. Phase 10 of
/// `docs/design/2026-05-09-director-phase-2.md`.
#[instrument(
    name = "ipc.plan_override",
    level = "info",
    skip_all,
    fields(request_id = id, plan_id = %params.plan_id, target_status = %params.target_status),
)]
async fn handle_plan_override<L>(id: u64, params: PlanOverrideParams, ctx: &Arc<DaemonContext<L>>) -> DaemonResponse
where
    L: LlmClient + Send + Sync + 'static,
{
    use std::str::FromStr;
    let plan_id = match domain::PlanId::from_str(&params.plan_id) {
        Ok(p) => p,
        Err(_) => {
            return DaemonResponse::err(
                id,
                RpcError::InvalidParams(format!("plan_id parse failed: {}", params.plan_id)),
            );
        }
    };
    let target_status = match parse_plan_status(&params.target_status) {
        Ok(s) => s,
        Err(e) => {
            return DaemonResponse::err(id, RpcError::InvalidParams(e));
        }
    };

    let mut plan = match ctx.store.plans().get(&plan_id).await {
        Ok(p) => p,
        Err(e) => {
            warn!(request_id = id, plan_id = %plan_id, error = %e, "plan.override: plan not found");
            return DaemonResponse::err(id, map_store_error(e));
        }
    };
    let prior_status = plan.status;

    // F8: route the override through `transition_and_persist_plan` (the
    // SummaryFanout sink) like every other Plan writer, instead of a raw
    // `store.plans().update`. That gives OCC, the per-record summary
    // fanout, and the terminal-state event — all of which the raw write
    // bypassed. Children are fetched for the summary render (best-effort;
    // an empty list only degrades the summary, never blocks the override).
    let children = ctx.store.works().list_by_parent_id(&plan_id).await.unwrap_or_default();
    // Captured before `children` is moved into the transition: a
    // Stalled->Active revival with zero Works must re-decompose (bullet 13).
    let plan_has_works = !children.is_empty();
    let revived = prior_status == domain::PlanStatus::Stalled && target_status == domain::PlanStatus::Active;
    if revived && !plan_has_works {
        // It belongs to a decomposition whose Works were never saved.
        plan.background = None;
    }
    let persisted = if target_status == domain::PlanStatus::Stalled {
        crate::daemon::context::stall_and_persist_plan(
            &*ctx.summary_fanout,
            &mut plan,
            children,
            "the operator stalled it with `loopr plan override`".to_string(),
            domain::Role::Director,
        )
        .await
    } else {
        crate::daemon::context::transition_and_persist_plan(
            &*ctx.summary_fanout,
            &mut plan,
            children,
            target_status,
            domain::Role::Director,
            crate::daemon::context::PlanSummaryExtras::default(),
            true, // override
        )
        .await
    };
    if let Err(e) = persisted {
        warn!(
            request_id = id,
            plan_id = %plan_id,
            from = %prior_status,
            to = %target_status,
            error = %e,
            "plan.override: FSM/persist failed"
        );
        // FSM rejection and OCC `Stale` are both client-actionable
        // (bad target, or a racing writer already moved the Plan).
        return DaemonResponse::err(id, RpcError::InvalidRequest(format!("plan override failed: {e}")));
    }

    info!(
        request_id = id,
        plan_id = %plan_id,
        from = %prior_status,
        to = %target_status,
        "plan.override: persisted"
    );

    // Stalled -> Active means the operator revived an escalated Plan.
    if revived {
        if plan_has_works {
            // Normal revival: respawn the Director so supervision resumes
            // without a daemon restart. No-op (warn) during shutdown.
            spawn_director_for_plan(ctx, plan_id.clone()).await;
        } else {
            // Bullet 13: a zero-Works Plan stalled during/before
            // decomposition (decompose failure, or a shutdown/drain that
            // skipped `decompose_and_dispatch`). Re-enter
            // `decompose_and_dispatch`, which re-decomposes, persists
            // Works, spawns Implementers, AND spawns the Director —
            // closing the dead-end where `plan override --to active`
            // neither re-decomposed nor revisited. Runs on the
            // `plan_create_tasks` pool (the decompose LLM call is ~18s).
            info!(request_id = id, plan_id = %plan_id, "plan.override: zero-Works revival; re-decomposing");
            let task_ctx = Arc::clone(ctx);
            let plan_for_task = plan.clone();
            ctx.plan_create_tasks.lock().await.spawn(async move {
                if task_ctx.shutting_down.load(std::sync::atomic::Ordering::Relaxed) {
                    return;
                }
                decompose_and_dispatch(&task_ctx, plan_for_task, id).await;
            });
        }
    }

    let result = PlanOverrideResult { plan };
    match serde_json::to_value(&result) {
        Ok(v) => DaemonResponse::ok(id, v),
        Err(e) => DaemonResponse::err(id, RpcError::Internal(format!("serialize plan.override: {e}"))),
    }
}

/// Handle `work.override`. The operator nominates a target status for a
/// single Work; the daemon runs `override_status(target, Role::Director)`
/// at the store chokepoint. Two edges get special daemon action:
///
/// - `InProgress -> Blocked` (ABORT): fire the Work's `AbortHandle` so the
///   in-flight Implementer task is cancelled and its subprocess tree
///   reaped (kill_on_drop + process-group kill in the tools spawn path),
///   then stamp `FailureReason::OperatorAbort` on the record. The
///   post-abort Work goes `Blocked` and the Director is woken for recovery.
/// - `Blocked -> Ready` (RETRY): re-dispatch an Implementer so the Work
///   does not sit `Ready` until an unrelated sibling completion triggers
///   `promote_unblocked_siblings`.
///
/// `Integrated -> Done` runs `finish_done_work`, as every writer of that edge
/// must.
///
/// Phase 18 of `docs/design/2026-07-11-verified-swarm.md`.
#[instrument(
    name = "ipc.work_override",
    level = "info",
    skip_all,
    fields(request_id = id, work_id = %params.work_id, target_status = %params.target_status),
)]
async fn handle_work_override<L>(id: u64, params: WorkOverrideParams, ctx: &Arc<DaemonContext<L>>) -> DaemonResponse
where
    L: LlmClient + Send + Sync + 'static,
{
    use std::str::FromStr;
    let work_id = match domain::WorkId::from_str(&params.work_id) {
        Ok(w) => w,
        Err(_) => {
            return DaemonResponse::err(
                id,
                RpcError::InvalidParams(format!("work_id parse failed: {}", params.work_id)),
            );
        }
    };
    let target_status = match parse_work_status(&params.target_status) {
        Ok(s) => s,
        Err(e) => {
            return DaemonResponse::err(id, RpcError::InvalidParams(e));
        }
    };

    let mut work = match ctx.store.works().get(&work_id).await {
        Ok(w) => w,
        Err(e) => {
            warn!(request_id = id, work_id = %work_id, error = %e, "work.override: work not found");
            return DaemonResponse::err(id, map_store_error(e));
        }
    };
    let prior_status = work.status;

    // Abort path: an operator aborting an in-flight Work. Fire the keyed
    // `AbortHandle` FIRST so the Implementer task is cancelled and its
    // subprocess tree reaped before we stamp the record — the cancelled
    // task will not run its own Blocked-transition arm, so the handler owns
    // the terminalizing write. A missing handle (reconcile-surfaced
    // InProgress with no live task) is benign: we still override to Blocked.
    let is_abort = prior_status == domain::WorkStatus::InProgress && target_status == domain::WorkStatus::Blocked;
    if is_abort {
        let handle = ctx
            .implementer_abort_handles
            .lock()
            .ok()
            .and_then(|mut m| m.remove(&work_id));
        match handle {
            Some(h) => {
                h.abort();
                info!(request_id = id, work_id = %work_id, "work.override: fired implementer AbortHandle");
            }
            None => {
                info!(
                    request_id = id, work_id = %work_id,
                    "work.override: no live implementer task; overriding to Blocked without abort"
                );
            }
        }
        work.failure_reason = Some(domain::FailureReason::OperatorAbort);
        work.blocked_reason = Some("operator abort via work.override".to_string());
    }

    if let Err(e) = crate::daemon::context::transition_and_persist_work(
        &*ctx.summary_fanout,
        &mut work,
        target_status,
        domain::Role::Director,
        true, // override
        &ctx.snapshot,
    )
    .await
    {
        warn!(
            request_id = id,
            work_id = %work_id,
            from = %prior_status,
            to = %target_status,
            error = %e,
            "work.override: FSM/persist failed"
        );
        return DaemonResponse::err(id, RpcError::InvalidRequest(format!("work override failed: {e}")));
    }

    info!(
        request_id = id,
        work_id = %work_id,
        from = %prior_status,
        to = %target_status,
        "work.override: persisted"
    );

    // Phase 19 (verified-swarm): an operator override can itself land the
    // Work on a terminal status (e.g. `loopr work override <id> --status
    // abandoned` on a Work stuck `Blocked` after an `IntegrationFailed`
    // Bundle) -- reap its warm worktree + branch now instead of waiting on
    // the next daemon restart's reconcile sweep. No-op (guarded inside) for
    // every non-terminal target, including this handler's own `Ready` retry
    // and `Blocked` abort edges.
    crate::daemon::context::reap_terminal_work_worktree(&ctx.target, &work.id, work.status).await;

    if work.status == domain::WorkStatus::Done && prior_status != domain::WorkStatus::Done {
        crate::daemon::context::finish_done_work(Arc::clone(ctx), &work).await;
    }

    // Retry path: a Blocked -> Ready override re-dispatches the Implementer.
    if prior_status == domain::WorkStatus::Blocked
        && target_status == domain::WorkStatus::Ready
        && !ctx.shutting_down.load(std::sync::atomic::Ordering::Relaxed)
    {
        ctx.spawn_implementer_registered(work.clone()).await;
    }

    // Abort landed the Work at Blocked: wake the Director so recovery runs
    // now instead of waiting out its idle poll.
    if is_abort && work.status == domain::WorkStatus::Blocked {
        ctx.wake_director(&work.parent_id).await;
    }

    let result = WorkOverrideResult { work };
    match serde_json::to_value(&result) {
        Ok(v) => DaemonResponse::ok(id, v),
        Err(e) => DaemonResponse::err(id, RpcError::Internal(format!("serialize work.override: {e}"))),
    }
}

/// Parse a lowercase Work status string into the typed `WorkStatus` enum.
/// Mirrors the closed set in `domain::WorkStatus`'s `Display` impl.
fn parse_work_status(s: &str) -> Result<domain::WorkStatus, String> {
    match s {
        "draft" => Ok(domain::WorkStatus::Draft),
        "pending" => Ok(domain::WorkStatus::Pending),
        "ready" => Ok(domain::WorkStatus::Ready),
        "inprogress" => Ok(domain::WorkStatus::InProgress),
        "blocked" => Ok(domain::WorkStatus::Blocked),
        "inreview" => Ok(domain::WorkStatus::InReview),
        "integrated" => Ok(domain::WorkStatus::Integrated),
        "done" => Ok(domain::WorkStatus::Done),
        "superseded" => Ok(domain::WorkStatus::Superseded),
        "abandoned" => Ok(domain::WorkStatus::Abandoned),
        other => Err(format!("unknown work status: {other}")),
    }
}

/// Handle `director.status`: look up the Plan, then read the per-Plan
/// snapshot the Director task wrote at the end of its last iteration.
/// `snapshot: None` is the "no live Director" wire form (Plan is
/// Stalled / Complete, or transient pre-spawn). Director Phase 2
/// follow-ups (Item 3) of
/// `docs/design/2026-05-12-director-phase-2-followups.md`.
#[instrument(
    name = "ipc.director_status",
    level = "debug",
    skip_all,
    fields(
        request_id = id,
        plan_id = %params.plan_id,
        plan_status = tracing::field::Empty,
        has_snapshot = tracing::field::Empty,
    ),
)]
async fn handle_director_status<L>(id: u64, params: DirectorStatusParams, ctx: &Arc<DaemonContext<L>>) -> DaemonResponse
where
    L: LlmClient + Send + Sync + 'static,
{
    use std::str::FromStr;
    let plan_id = match domain::PlanId::from_str(&params.plan_id) {
        Ok(p) => p,
        Err(_) => {
            return DaemonResponse::err(
                id,
                RpcError::InvalidParams(format!("plan_id parse failed: {}", params.plan_id)),
            );
        }
    };

    let plan = match ctx.store.plans().get(&plan_id).await {
        Ok(p) => p,
        Err(e) => {
            warn!(request_id = id, plan_id = %plan_id, error = %e, "director.status: plan not found");
            return DaemonResponse::err(id, map_store_error(e));
        }
    };
    tracing::Span::current().record("plan_status", plan.status.to_string().as_str());

    // Read the sidecar under a brief sync lock; clone the snapshot so
    // the lock drops before serde + response construction. Poison
    // degrades to "no snapshot," which the wire form represents as
    // `snapshot: None` — equivalent semantics to "no live Director."
    let snapshot_agents = ctx.director_statuses.read().ok().and_then(|m| m.get(&plan_id).cloned());
    tracing::Span::current().record("has_snapshot", snapshot_agents.is_some());

    let snapshot = snapshot_agents.map(|s| DirectorStatusSnapshot {
        mode: s.mode.as_str().to_string(),
        no_progress_streak: s.no_progress_streak,
        same_action_streak: s.same_action_streak,
        iteration: s.iteration,
        last_action_kind: s.last_action_kind,
        last_action_target_id: s.last_action_target_id,
        last_action_ts: s.last_action_ts,
        unread_note_count: s.unread_note_count,
        needs_operator_iters: s.needs_operator_iters,
    });

    let result = DirectorStatusResult {
        plan_id: plan_id.to_string(),
        plan_status: plan.status.to_string(),
        snapshot,
    };
    match serde_json::to_value(&result) {
        Ok(v) => DaemonResponse::ok(id, v),
        Err(e) => DaemonResponse::err(id, RpcError::Internal(format!("serialize director.status: {e}"))),
    }
}

/// Parse a lowercase Plan status string into the typed `PlanStatus`
/// enum. Mirrors the closed set in `domain::PlanStatus`.
fn parse_plan_status(s: &str) -> Result<domain::PlanStatus, String> {
    match s {
        "draft" => Ok(domain::PlanStatus::Draft),
        "active" => Ok(domain::PlanStatus::Active),
        "complete" => Ok(domain::PlanStatus::Complete),
        "stalled" => Ok(domain::PlanStatus::Stalled),
        // Phase 18: kill a Plan outright (terminal; the Director exits).
        // Reachable FSM edges: `Active -> Abandoned` (Reactor, Director)
        // and `Stalled -> Abandoned` (Director override).
        "abandoned" => Ok(domain::PlanStatus::Abandoned),
        other => Err(format!("unknown plan status: {other}")),
    }
}

/// Truncate the operator's message to `DIRECTOR_CHAT_MESSAGE_BYTE_CAP`
/// bytes, appending a marker so the LLM and downstream log readers
/// see that the payload was clipped. Truncation respects char
/// boundaries — the cut point retreats to the previous codepoint
/// boundary so the result is valid UTF-8 even when the byte cap falls
/// mid-codepoint.
fn truncate_chat_message(message: &str) -> String {
    if message.len() <= DIRECTOR_CHAT_MESSAGE_BYTE_CAP {
        return message.to_string();
    }
    let original_bytes = message.len();
    let mut cut = DIRECTOR_CHAT_MESSAGE_BYTE_CAP;
    while cut > 0 && !message.is_char_boundary(cut) {
        cut -= 1;
    }
    let mut out = String::with_capacity(cut + 64);
    out.push_str(&message[..cut]);
    out.push_str(&format!("\n[truncated: original {original_bytes} bytes]"));
    out
}

fn store_err_response(id: u64, err: StoreError, collection: &'static str) -> DaemonResponse {
    warn!(request_id = id, collection = collection, error = %err, "record query failed at store");
    DaemonResponse::err(id, map_store_error(err))
}

/// Translate `store::StoreError` into a wire-level `RpcError`. Kept in the
/// handler crate (not in `store`) so the anti-corruption boundary is
/// explicit: the protocol chooses which internal errors surface as which
/// RPC codes and how their messages are shaped.
fn map_store_error(err: StoreError) -> RpcError {
    match err {
        StoreError::RecordNotFound { collection, id } => RpcError::NotFound(format!("{collection}/{id}")),
        StoreError::AlreadyExists { collection, id } => {
            RpcError::InvalidRequest(format!("already exists: {collection}/{id}"))
        }
        StoreError::Io(msg) => RpcError::Internal(format!("store io: {msg}")),
        StoreError::Closed => RpcError::Internal("store closed (shutting down)".to_string()),
        StoreError::VersionMismatch { found, expected } => {
            RpcError::Internal(format!("store version mismatch: on-disk={found}, expected={expected}"))
        }
        StoreError::UnparseableVersion { raw } => {
            RpcError::Internal(format!("store .version file is not a valid version number: {raw:?}"))
        }
        StoreError::Serde(msg) => RpcError::Internal(format!("store serde: {msg}")),
        StoreError::Stale { expected, actual } => {
            RpcError::InvalidRequest(format!("stale record: expected updated_at={expected}, actual={actual}"))
        }
        StoreError::DuplicateTick {
            tick_id,
            plan_id,
            bundles,
        } => RpcError::InvalidRequest(format!(
            "duplicate tick: existing tick_id={tick_id} for plan_id={plan_id} with bundles={bundles:?}"
        )),
        StoreError::IllegalTransition {
            record_kind,
            from,
            to,
            role,
        } => RpcError::InvalidRequest(format!(
            "illegal FSM transition on {record_kind}: {from} -> {to} (role: {role})"
        )),
    }
}

/// Spawn a Director task into `ctx.director_tasks` for the given Plan.
/// Director Phase 3 wiring: every newly-created Plan gets a per-Plan
/// Director task that polls TaskStore, accepts Reviewed Bundles, and
/// recovers Blocked Works. Errors at task-exit emit `error!`; the
/// Director's restart logic and lifeguard handle recoverable failures
/// in-task.
async fn spawn_director_for_plan<L>(ctx: &Arc<DaemonContext<L>>, plan_id: domain::PlanId)
where
    L: LlmClient + Send + Sync + 'static,
{
    if ctx.shutting_down.load(std::sync::atomic::Ordering::Relaxed) {
        warn!(plan_id = %plan_id, "shutdown in progress; skipping Director spawn");
        return;
    }
    // Budget soft pause (vision Budgets): the per-run cost cap also gates
    // Director spawns (Opus is the most expensive role). On breach, do not
    // spawn; the Plan stays Active and a Director is reconciled later when
    // budget is reset by an operator.
    if ctx.budget_blocks_spawn("director", plan_id.as_ref()) {
        return;
    }
    let operator_notify = Arc::new(tokio::sync::Notify::new());
    ctx.operator_notifies
        .write()
        .await
        .insert(plan_id.clone(), Arc::clone(&operator_notify));
    let call_ctx = ctx.director_call(&plan_id);
    let deps = DirectorDeps {
        llm: Arc::clone(&ctx.llm),
        store: Arc::clone(&ctx.summary_fanout),
        context: Arc::clone(&ctx.context_builder),
        spawner: DaemonSpawner(Arc::clone(ctx)),
        config: ctx.director_config.clone(),
        shutdown: Arc::clone(&ctx.shutdown_notify),
        operator_notify,
        director_statuses: Arc::clone(&ctx.director_statuses),
    };
    let mut directors = ctx.director_tasks.lock().await;
    let plan_id_for_log = plan_id.clone();
    let operator_notifies = Arc::clone(&ctx.operator_notifies);
    let director_statuses = Arc::clone(&ctx.director_statuses);
    let plan_id_for_cleanup = plan_id.clone();
    // Capture the exact Notify this task inserted so the exit cleanup can
    // compare-before-remove: a Stalled -> Active override may respawn a
    // fresh Director (inserting a NEW Notify) before this task's cleanup
    // runs; an unconditional remove would delete the respawn's Notify.
    let notify_for_cleanup = Arc::clone(&deps.operator_notify);
    directors.spawn(async move {
        // Panic posture: `catch_unwind` so a panic inside `run_director`
        // is logged and the per-Plan Notify + status-snapshot cleanup
        // below still runs (the JoinSet would otherwise swallow the
        // panic and leak both sidecar entries).
        let result = std::panic::AssertUnwindSafe(llm::CallContext::scope(call_ctx, run_director(&plan_id, &deps)))
            .catch_unwind()
            .await;
        match result {
            Ok(Ok(())) => info!(plan_id = %plan_id_for_log, "director task exited Ok"),
            Ok(Err(DirectorError::NeedHelp(reason))) => warn!(
                plan_id = %plan_id_for_log,
                reason = %reason,
                "director exited with NeedHelp"
            ),
            Ok(Err(e)) => tracing::error!(plan_id = %plan_id_for_log, error = %e, "director exited with error"),
            Err(panic) => {
                let msg = crate::daemon::context::panic_message(&*panic);
                tracing::error!(plan_id = %plan_id_for_log, panic = %msg, "director task panicked");
            }
        }
        // Phase 9: drop the per-Plan operator Notify on Director task
        // exit, but ONLY if the map still holds the Notify THIS task
        // inserted (compare-before-remove) — a respawned Director may have
        // replaced it. See startup_reconcile_directors for the rationale.
        {
            let mut map = operator_notifies.write().await;
            if map
                .get(&plan_id_for_cleanup)
                .is_some_and(|n| Arc::ptr_eq(n, &notify_for_cleanup))
            {
                map.remove(&plan_id_for_cleanup);
            }
        }
        // Director Phase 2 follow-ups (Item 3): drop the per-Plan
        // status snapshot on task exit so a subsequent
        // `director.status` IPC call returns `snapshot: None` (the
        // "not running" wire form) instead of stale data.
        if let Ok(mut m) = director_statuses.write() {
            m.remove(&plan_id_for_cleanup);
        }
    });
}

#[cfg(test)]
mod tests;
