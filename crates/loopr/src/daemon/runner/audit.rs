//! The final audit of a Plan, from the end of its last Work to `Complete`.
//!
//! [`next_step`] decides what comes next from the store and the tip of the Plan's
//! branch, and every step saves what it did before the next one. So it does not
//! matter where a restart cuts in.

mod step;

use std::collections::BTreeSet;
use std::future::Future;
use std::sync::Arc;
use std::time::Duration;

use domain::{AcceptanceCriteria, Audit, AuditFinding, AuditOutcome, Plan, PlanId, PlanStatus, Role, Work, WorkId};
use llm::LlmClient;
use store::StoreError;
use tracing::{info, instrument, warn};

use self::step::{Step, next_step};
use super::Ended;
use crate::daemon::DaemonContext;
use crate::daemon::context::{
    PlanSummaryExtras, begin_audit_if_finished, compute_plan_summary_extras, panic_message, start_waiting_works,
    transition_and_persist_plan,
};
use crate::daemon::git;

/// How often the audits of one Plan may begin again after they were cut short,
/// all rounds together.
const MAX_RESTARTS: usize = 2;

/// How often a new Work gets another id when its own is taken.
const NEW_IDS: usize = 5;

/// Whoever looks at the merged branch.
pub(super) trait Reviewers: Sync {
    /// Compare `audit.head_commit` with the plan. The future is dropped at the
    /// time limit and when the daemon ends.
    fn look(&self, plan: &Plan, audit: &Audit) -> impl Future<Output = Seen> + Send;
}

pub(super) struct Seen {
    pub outcome: AuditOutcome,
    pub findings: Vec<AuditFinding>,
}

/// Every audit is skipped.
pub(super) struct NoReviewers;

impl Reviewers for NoReviewers {
    async fn look(&self, _plan: &Plan, _audit: &Audit) -> Seen {
        Seen {
            outcome: AuditOutcome::Skipped,
            findings: Vec::new(),
        }
    }
}

/// Take a Plan whose Works have all ended through its audit, until it is
/// complete, has a fix to build, or cannot go on.
#[instrument(name = "daemon.audit", level = "info", skip_all, fields(plan_id = %plan_id))]
pub(super) async fn audit<L, R>(ctx: &Arc<DaemonContext<L>>, plan_id: &PlanId, reviewers: &R) -> Ended
where
    L: LlmClient + Send + Sync + 'static,
    R: Reviewers,
{
    // Why the last audit was cut short. Unknown when it was in another process.
    let mut cut_short = None;
    loop {
        if ctx.shutdown().requested() {
            return Ended::Done;
        }
        match advance(ctx, plan_id, reviewers, &mut cut_short).await {
            Ok(None) => {}
            Ok(Some(ended)) => return ended,
            Err(e) => {
                return Ended::Broke(format!(
                    "every Work is finished, but the audit of the Plan could not go on: {e}"
                ));
            }
        }
    }
}

/// One step. `None` when another one follows.
async fn advance<L, R>(
    ctx: &Arc<DaemonContext<L>>,
    plan_id: &PlanId,
    reviewers: &R,
    cut_short: &mut Option<String>,
) -> Result<Option<Ended>, String>
where
    L: LlmClient + Send + Sync + 'static,
    R: Reviewers,
{
    let begun = begin_audit_if_finished(ctx, plan_id).await;
    let mut plan = ctx.store.plans().get(plan_id).await.map_err(unreadable)?;
    match plan.status {
        PlanStatus::Auditing => {}
        // Its last Work ended somewhere else at the same time, or it has an open one.
        PlanStatus::Active => return begun.map(|_| Some(Ended::Done)),
        _ => return Ok(Some(Ended::Done)),
    }
    let works = ctx.store.works().list_by_parent_id(plan_id).await.map_err(unreadable)?;
    let audits = ctx.store.audits().list_by_plan_id(plan_id).await.map_err(unreadable)?;
    let tip = tip_of(ctx, &plan).await?;

    match next_step(&audits, &works, &tip, ctx.audit_config.max_rounds) {
        Step::Build => {
            leave(ctx, &mut plan, works, PlanStatus::Active, PlanSummaryExtras::default()).await?;
            start_waiting_works(Arc::clone(ctx), plan_id.clone()).await;
            Ok(Some(Ended::Done))
        }
        Step::Begin { round } => {
            let audit = Audit::new(plan_id.clone(), round, plan.base_commit.clone(), tip);
            ctx.store.audits().create(audit.clone()).await.map_err(unsaved)?;
            look(ctx, &plan, audit, reviewers, cut_short).await
        }
        Step::BeginAgain(mut audit) => {
            let so_far = || audits.iter().flat_map(|a| &a.interruptions);
            // After the limit, a revival finds the audit like this again.
            if so_far().count() <= MAX_RESTARTS {
                let why = cut_short.take();
                audit
                    .interruptions
                    .push(why.unwrap_or_else(|| "it had no result, for example because the daemon ended".to_string()));
                audit.head_commit = tip;
                save(ctx, &mut audit).await?;
            }
            let earlier = audits.iter().filter(|a| a.id != audit.id);
            let all: Vec<&str> = earlier
                .chain([&audit])
                .flat_map(|a| &a.interruptions)
                .map(String::as_str)
                .collect();
            if all.len() > MAX_RESTARTS {
                return Ok(Some(Ended::GaveUp(format!(
                    "the audit was cut short {} times, and it begins again at most {MAX_RESTARTS} times per Plan:\n- {}",
                    all.len(),
                    all.join("\n- ")
                ))));
            }
            warn!(audit_id = %audit.id, interruptions = ?all, "the audit begins again");
            look(ctx, &plan, audit, reviewers, cut_short).await
        }
        Step::Fix(audit) => {
            let id = order_fix(ctx, fix_for(&audit, &works)).await?;
            info!(audit_id = %audit.id, work_id = %id, "the audit has blocking findings; a new Work fixes them");
            Ok(None)
        }
        Step::Complete => {
            let extras = compute_plan_summary_extras(&ctx.store, plan_id, &works).await;
            leave(ctx, &mut plan, works, PlanStatus::Complete, extras).await?;
            Ok(Some(Ended::Done))
        }
        Step::Stall(reason) => Ok(Some(Ended::GaveUp(reason))),
    }
}

/// Run the reviewers on `audit`, which is saved, and save what they found. The
/// result is saved also when the operator stalled the Plan meanwhile: the revival
/// then needs no other audit.
async fn look<L, R>(
    ctx: &DaemonContext<L>,
    plan: &Plan,
    mut audit: Audit,
    reviewers: &R,
    cut_short: &mut Option<String>,
) -> Result<Option<Ended>, String>
where
    L: LlmClient + Send + Sync + 'static,
    R: Reviewers,
{
    let limit = ctx.audit_config.time_limit_secs;
    let shutdown = ctx.shutdown();
    let looking = llm::catch_panic(Box::pin(reviewers.look(plan, &audit)));
    let looked = tokio::select! {
        _ = shutdown.wait() => return Ok(Some(Ended::Done)),
        looked = tokio::time::timeout(Duration::from_secs(limit), looking) => looked,
    };
    let seen = match looked {
        Ok(Ok(seen)) => seen,
        Ok(Err(panic)) => {
            *cut_short = Some(format!("it panicked: {}", panic_message(&*panic)));
            return Ok(None);
        }
        Err(_) => {
            *cut_short = Some(format!("it took longer than `audit.time-limit-secs`, which is {limit}"));
            return Ok(None);
        }
    };
    audit.outcome = Some(seen.outcome);
    audit.findings = seen.findings;
    save(ctx, &mut audit).await?;
    info!(
        audit_id = %audit.id,
        round = audit.round,
        head_commit = %audit.head_commit,
        outcome = ?seen.outcome,
        open_findings = audit.open_findings().count(),
        "the audit is finished"
    );
    Ok(None)
}

/// The Work that fixes the open findings of `audit`. It may change what the
/// Works of the Plan could change.
fn fix_for(audit: &Audit, works: &[Work]) -> Work {
    let defects: Vec<&str> = audit.open_findings().map(|f| f.defect.as_str()).collect();
    let mut fix = Work::new(audit.plan_id.clone(), format!("Fix what the audit {} found", audit.id));
    fix.brief = Some(format!(
        "The merged branch was compared with the plan, at commit {}. It breaks the plan here. Fix each defect.\n\n- {}\n",
        audit.head_commit,
        defects.join("\n- ")
    ));
    fix.acceptance_criteria =
        AcceptanceCriteria::from_texts(defects.iter().map(|d| format!("This defect is gone: {d}")).collect());
    let files: BTreeSet<&String> = works.iter().flat_map(|w| &w.files).collect();
    fix.files = files.into_iter().cloned().collect();
    fix.fixes_audit = Some(audit.id.clone());
    fix
}

async fn order_fix<L: LlmClient + Send + Sync + 'static>(
    ctx: &DaemonContext<L>,
    mut fix: Work,
) -> Result<WorkId, String> {
    for _ in 0..NEW_IDS {
        match ctx.store.works().create(fix.clone()).await {
            Err(StoreError::AlreadyExists { .. }) => fix.id = WorkId::new(),
            saved => return saved.map_err(unsaved),
        }
    }
    Err(format!("no free id for the Work after {NEW_IDS} tries"))
}

/// The last commit of the Plan's branch.
async fn tip_of<L: LlmClient + Send + Sync + 'static>(ctx: &DaemonContext<L>, plan: &Plan) -> Result<String, String> {
    let branch = integrator::branch_of(plan, &ctx.target, &ctx.integrator_config)
        .await
        .map_err(|e| format!("the branch of the Plan could not be told: {e}"))?;
    git::tip_of(&ctx.target, &branch)
        .await
        .map_err(|e| format!("the branch of the Plan could not be read: {e}"))
}

async fn save<L: LlmClient + Send + Sync + 'static>(ctx: &DaemonContext<L>, audit: &mut Audit) -> Result<(), String> {
    audit.updated_at = ctx
        .store
        .audits()
        .update(audit.clone(), audit.updated_at)
        .await
        .map_err(unsaved)?;
    Ok(())
}

/// Plan `Auditing` -> `to`.
async fn leave<L: LlmClient + Send + Sync + 'static>(
    ctx: &DaemonContext<L>,
    plan: &mut Plan,
    works: Vec<Work>,
    to: PlanStatus,
    extras: PlanSummaryExtras,
) -> Result<(), String> {
    transition_and_persist_plan(&*ctx.summary_fanout, plan, works, to, Role::Reactor, extras, false).await?;
    info!(%to, "the Plan has left its audit");
    Ok(())
}

fn unreadable(e: StoreError) -> String {
    format!("the store could not be read: {e}")
}

fn unsaved(e: StoreError) -> String {
    format!("the store could not be written: {e}")
}

#[cfg(test)]
mod tests;
