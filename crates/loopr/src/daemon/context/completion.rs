//! What follows a Work that somebody moved from outside: [`follow_override`]. And
//! what follows a Work reaching `Done`. Three writers can persist that edge
//! (the integrator, the Director's sweep, the operator's
//! `work.override`), and OCC lets exactly one of them win. The one that wins
//! calls `finish_done_work`. What a crash or a failed write leaves undone,
//! `daemon::runner` makes up for: at the next start, or as soon as the Plan's
//! runner ends.

use std::sync::Arc;

use domain::{PlanId, PlanStatus, Role, Work, WorkStatus};
use llm::LlmClient;
use tracing::{info, instrument, warn};

use super::{
    DaemonContext, PlanSummaryExtras, block_dependent_siblings, promote_unblocked_siblings,
    reap_terminal_work_worktree, transition_and_persist_plan,
};
use crate::daemon::runner;

/// Reap the Work's warm worktree, start the Works that waited on it, and
/// begin the audit of the Plan when this was its last open Work. Best-effort: each step
/// logs its own failure.
#[instrument(
    name = "daemon.finish_done_work",
    level = "info",
    skip_all,
    fields(work_id = %work.id, plan_id = %work.parent_id),
)]
pub(crate) async fn finish_done_work<L: LlmClient + Send + Sync + 'static>(ctx: Arc<DaemonContext<L>>, work: &Work) {
    reap_terminal_work_worktree(&ctx.target, &work.id, work.status).await;
    promote_unblocked_siblings(Arc::clone(&ctx), work.parent_id.clone()).await;
    audit_if_finished(&ctx, &work.parent_id).await;
}

/// What follows an override of `work` that was saved, by the Director's sweep or by
/// the operator. `prior` is its status before. An override to the same status has
/// nothing to follow: that ran when the status was written.
pub(crate) async fn follow_override<L: LlmClient + Send + Sync + 'static>(
    ctx: &Arc<DaemonContext<L>>,
    work: &Work,
    prior: WorkStatus,
) {
    if work.status == prior {
        return;
    }
    match work.status {
        // Else it would wait until some other Work is done.
        WorkStatus::Ready => {
            if !ctx.shutting_down.load(std::sync::atomic::Ordering::Relaxed) {
                ctx.spawn_implementer_registered(work.clone()).await;
            }
        }
        WorkStatus::Done => finish_done_work(Arc::clone(ctx), work).await,
        // Nothing that depends on it can start any more.
        WorkStatus::Abandoned | WorkStatus::Superseded => {
            block_dependent_siblings(Arc::clone(ctx), work.parent_id.clone(), work.id.clone(), work.status).await;
            reap_terminal_work_worktree(&ctx.target, &work.id, work.status).await;
            audit_if_finished(ctx, &work.parent_id).await;
        }
        WorkStatus::Draft
        | WorkStatus::Pending
        | WorkStatus::InProgress
        | WorkStatus::Blocked
        | WorkStatus::InReview
        | WorkStatus::Integrated => {}
    }
}

/// Every Work is terminal and at least one is `Done`.
pub(crate) fn is_finished(works: &[Work]) -> bool {
    works.iter().all(|w| w.status.is_terminal()) && works.iter().any(|w| w.status == WorkStatus::Done)
}

/// Plan `Active -> Auditing` when its Works are finished. The runner of the Plan
/// does the rest. `true` when this call made the change. An error says that a
/// read or the write failed, so the audit may have to begin yet. The Plan is read
/// here and not passed in: a Plan loaded before the integration would carry a
/// stale OCC version.
pub(crate) async fn begin_audit_if_finished<L: LlmClient + Send + Sync + 'static>(
    ctx: &DaemonContext<L>,
    plan_id: &PlanId,
) -> Result<bool, String> {
    let read = |e| format!("the store could not be read: {e}");
    let mut plan = ctx.store.plans().get(plan_id).await.map_err(read)?;
    let siblings = ctx.store.works().list_by_parent_id(&plan.id).await.map_err(read)?;
    if plan.status != PlanStatus::Active || !is_finished(&siblings) {
        return Ok(false);
    }
    transition_and_persist_plan(
        &*ctx.summary_fanout,
        &mut plan,
        siblings,
        PlanStatus::Auditing,
        Role::Reactor,
        PlanSummaryExtras::default(),
        false,
    )
    .await?;
    info!(plan_id = %plan.id, "plan Active -> Auditing");
    Ok(true)
}

/// What follows the end of a Work: when it was the last open one, the audit.
async fn audit_if_finished<L: LlmClient + Send + Sync + 'static>(ctx: &Arc<DaemonContext<L>>, plan_id: &PlanId) {
    match begin_audit_if_finished(ctx, plan_id).await {
        Ok(false) => return,
        Ok(true) => {}
        Err(e) => warn!(error = %e, "the audit of the Plan could not begin; its runner tries again"),
    }
    runner::start(ctx, plan_id).await;
    // It is the runner until it ends, and it can be asleep.
    ctx.wake_director(plan_id).await;
}

#[cfg(test)]
mod tests;
