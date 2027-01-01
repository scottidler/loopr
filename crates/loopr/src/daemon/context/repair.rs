//! Giving up the repair of an audit, so that the audit of the Plan goes on with what the
//! Director says. `Work::given_up` decides when.

use std::sync::Arc;

use domain::{FailureReason, GivenUp, PlanId, Role, Work, WorkStatus};
use llm::LlmClient;
use tracing::{info, instrument};

use super::{DaemonContext, TransitionError, reap_terminal_work_worktree, transition_and_persist_work};

impl<L: LlmClient + Send + Sync + 'static> DaemonContext<L> {
    /// Give up every repair of the Plan that is over. The running Director asks the same
    /// at the start of each pass.
    pub(crate) async fn give_up_ended_repairs(self: &Arc<Self>, plan_id: &PlanId) -> Result<(), String> {
        let works = self.store.works().list_by_parent_id(plan_id).await;
        for work in works.map_err(|e| format!("the Works could not be read: {e}"))? {
            if let Some(why) = work.given_up(self.director_config.max_work_attempts) {
                self.give_up_repair(work, why).await.map_err(|e| e.to_string())?;
            }
        }
        Ok(())
    }

    /// `Blocked -> Abandoned`, with the reason in the Work. `false` when somebody else has
    /// moved the Work meanwhile. No other Work waits for a repair. The runner of the Plan
    /// calls this, or the Director that it runs, and goes on with the audit when nothing
    /// is open any more.
    #[instrument(name = "daemon.give_up_repair", level = "info", skip_all, fields(work_id = %work.id, %why))]
    pub(super) async fn give_up_repair(
        self: &Arc<Self>,
        mut work: Work,
        why: GivenUp,
    ) -> Result<bool, TransitionError> {
        work.failure_reason = Some(FailureReason::Other(format!("loopr gave this repair up: {why}")));
        let (sink, snapshot) = (&*self.summary_fanout, &self.snapshot);
        match transition_and_persist_work(sink, &mut work, WorkStatus::Abandoned, Role::Reactor, false, snapshot).await
        {
            Ok(()) => {}
            Err(TransitionError::Stale { .. }) => {
                info!("the Work has moved on; nothing is given up");
                return Ok(false);
            }
            Err(e) => return Err(e),
        }
        info!("the repair is given up");
        reap_terminal_work_worktree(&self.target, &work.id, work.status).await;
        Ok(true)
    }
}

#[cfg(test)]
mod tests;
