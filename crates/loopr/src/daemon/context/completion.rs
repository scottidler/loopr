//! What follows a Work reaching `Done`. Three writers can persist that edge
//! (the integrator, the Director's `override_work`, the operator's
//! `work.override`), and OCC lets exactly one of them win. The one that wins
//! calls `finish_done_work`. A call lost to a crash is made up for by the startup
//! sweep, which promotes dependents and calls `complete_plan_if_finished`.

use std::sync::Arc;

use domain::{PlanId, PlanStatus, Role, Work, WorkStatus};
use llm::LlmClient;
use tracing::{info, instrument, warn};

use super::{
    DaemonContext, compute_plan_summary_extras, promote_unblocked_siblings, reap_terminal_work_worktree,
    transition_and_persist_plan,
};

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
    complete_plan_if_finished(&ctx, &work.parent_id).await;
}

/// Plan `Active -> Complete` when every Work is terminal and at least one is
/// `Done`. The Plan is read here and not passed in: a Plan loaded before the
/// integration would carry a stale OCC version.
pub(crate) async fn complete_plan_if_finished<L: LlmClient + Send + Sync + 'static>(
    ctx: &DaemonContext<L>,
    plan_id: &PlanId,
) {
    let mut plan = match ctx.store.plans().get(plan_id).await {
        Ok(p) => p,
        Err(e) => {
            warn!(error = %e, "plan fetch before completion check failed; skipping");
            return;
        }
    };
    let siblings = match ctx.store.works().list_by_parent_id(&plan.id).await {
        Ok(s) => s,
        Err(e) => {
            warn!(error = %e, "sibling fetch before completion check failed; skipping");
            return;
        }
    };
    let all_terminal = siblings.iter().all(|w| w.status.is_terminal());
    let any_done = siblings.iter().any(|w| w.status == WorkStatus::Done);
    if !(all_terminal && any_done) {
        return;
    }
    let extras = compute_plan_summary_extras(&ctx.store, &plan.id, &siblings).await;
    match transition_and_persist_plan(
        &*ctx.summary_fanout,
        &mut plan,
        siblings,
        PlanStatus::Complete,
        Role::Reactor,
        extras,
        false,
    )
    .await
    {
        Ok(()) => info!(plan_id = %plan.id, "plan Active -> Complete"),
        Err(e) => warn!(error = %e, plan_id = %plan.id, "plan Active -> Complete transition failed (non-fatal)"),
    }
}

#[cfg(test)]
mod tests;
