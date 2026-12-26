//! What follows a Work reaching `Done`. Three writers can persist that edge
//! (the integrator, the Director's `override_work`, the operator's
//! `work.override`), and OCC lets exactly one of them win. The one that wins
//! calls `finish_done_work`. What a crash or a failed write leaves undone,
//! `daemon::runner` makes up for: at the next start, or as soon as the Plan's
//! runner ends.

use std::sync::Arc;

use domain::{PlanId, PlanStatus, Role, Work, WorkStatus};
use llm::LlmClient;
use tracing::{info, instrument, warn};

use super::{
    DaemonContext, compute_plan_summary_extras, promote_unblocked_siblings, reap_terminal_work_worktree,
    transition_and_persist_plan,
};
use crate::daemon::runner;

/// Reap the Work's warm worktree, start the Works that waited on it, and
/// complete the Plan when this was its last open Work. Best-effort: each step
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
    if let Err(e) = complete_plan_if_finished(&ctx, &work.parent_id).await {
        warn!(error = %e, "the Plan could not be completed; its runner tries again");
        runner::start(&ctx, &work.parent_id).await;
    }
}

/// Every Work is terminal and at least one is `Done`.
pub(crate) fn is_finished(works: &[Work]) -> bool {
    works.iter().all(|w| w.status.is_terminal()) && works.iter().any(|w| w.status == WorkStatus::Done)
}

/// Plan `Active -> Complete` when its Works are finished. An error says that a
/// read or the write failed, so the Plan may have to be completed yet. The Plan is read here and not passed in: a Plan loaded before the
/// integration would carry a stale OCC version.
pub(crate) async fn complete_plan_if_finished<L: LlmClient + Send + Sync + 'static>(
    ctx: &DaemonContext<L>,
    plan_id: &PlanId,
) -> Result<(), String> {
    let read = |e| format!("the store could not be read: {e}");
    let mut plan = ctx.store.plans().get(plan_id).await.map_err(read)?;
    let siblings = ctx.store.works().list_by_parent_id(&plan.id).await.map_err(read)?;
    if plan.status != PlanStatus::Active || !is_finished(&siblings) {
        return Ok(());
    }
    let extras = compute_plan_summary_extras(&ctx.store, &plan.id, &siblings).await;
    transition_and_persist_plan(
        &*ctx.summary_fanout,
        &mut plan,
        siblings,
        PlanStatus::Complete,
        Role::Reactor,
        extras,
        false,
    )
    .await?;
    info!(plan_id = %plan.id, "plan Active -> Complete");
    Ok(())
}

#[cfg(test)]
mod tests;
