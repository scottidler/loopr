//! The Director of one Plan, from its wake-up channel to its last status.

use std::sync::Arc;

use agents::{DirectorDeps, DirectorError, run_director};
use domain::PlanId;
use llm::{CallContext, LlmClient};
use tokio::sync::Notify;
use tracing::{error, info, warn};

use super::Ended;
use crate::daemon::DaemonContext;
use crate::daemon::context::{DaemonSpawner, panic_message};

/// Run the Director until it ends. Everything it leaves in the maps of the
/// context is gone afterwards, also after a panic.
pub(super) async fn direct<L: LlmClient + Send + Sync + 'static>(
    ctx: &Arc<DaemonContext<L>>,
    plan_id: &PlanId,
) -> Ended {
    let operator_notify = Arc::new(Notify::new());
    ctx.operator_notifies
        .write()
        .await
        .insert(plan_id.clone(), Arc::clone(&operator_notify));
    // A chain of phases can be much longer than what a goal is cut into.
    let phases = match ctx.store.plans().get(plan_id).await {
        Ok(plan) => plan.doc.map_or(0, |doc| doc.phases.len()),
        Err(e) => {
            warn!(plan_id = %plan_id, error = %e, "the Plan cannot be read; its Director gets the limits of a short one");
            0
        }
    };
    let usual = ctx.decomposer_config.max_children;
    let deps = DirectorDeps {
        llm: Arc::clone(&ctx.llm),
        store: Arc::clone(&ctx.summary_fanout),
        context: Arc::clone(&ctx.context_builder),
        spawner: DaemonSpawner(Arc::clone(ctx)),
        config: ctx.director_config.clone().for_a_chain(phases, usual),
        target: ctx.target.clone(),
        shutdown: ctx.shutdown(),
        operator_notify,
        director_statuses: Arc::clone(&ctx.director_statuses),
    };
    let run = CallContext::scope(ctx.director_call(plan_id), run_director(plan_id, &deps));
    let result = llm::catch_panic(run).await;

    ctx.operator_notifies.write().await.remove(plan_id);
    // Without it, `director.status` says "not running".
    if let Ok(mut statuses) = ctx.director_statuses.write() {
        statuses.remove(plan_id);
    }

    match result {
        Ok(Ok(())) => {
            info!(plan_id = %plan_id, "director task exited Ok");
            Ended::Done
        }
        // It has stalled the Plan already, unless that could not be saved.
        Ok(Err(DirectorError::NeedHelp(reason))) => {
            warn!(plan_id = %plan_id, %reason, "director exited with NeedHelp");
            Ended::GaveUp(format!("the Director stopped: {reason}"))
        }
        Ok(Err(e)) => {
            error!(plan_id = %plan_id, error = %e, "director exited with error");
            let restarts = ctx.director_config.max_restarts;
            Ended::GaveUp(format!("the Director failed after {restarts} restarts: {e}"))
        }
        Err(panic) => {
            let message = panic_message(&*panic);
            error!(plan_id = %plan_id, panic = %message, "director task panicked");
            Ended::Broke(format!("the Director panicked: {message}"))
        }
    }
}
