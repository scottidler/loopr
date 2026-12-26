//! What the daemon puts on the `stage` lines beyond the values it already has
//! at hand, and where a review's checks keep their whole output.

use std::path::PathBuf;

use domain::{Bundle, Role, Tick, now_millis};
use integrator::IntegrationError;
use llm::{LlmClient, StageRun};
use tracing::warn;

use super::DaemonContext;

/// One try of the integrator.
pub(super) struct IntegrationTry {
    stage: StageRun,
    started_at: i64,
}

impl<L: LlmClient + Send + Sync + 'static> DaemonContext<L> {
    /// Write the input line of try `number` (from 1).
    pub(super) fn start_integration_try(&self, work: &domain::Work, bundle: &Bundle, number: u32) -> IntegrationTry {
        let mut stage = StageRun::new(self.integrator_call(work, bundle), "integrate").with_try(number);
        stage.input("plan_id", &work.parent_id);
        stage.input("bundle", bundle);
        stage.start();
        IntegrationTry {
            stage,
            started_at: now_millis(),
        }
    }

    /// Write the output line, with the validation runs that this try stored.
    pub(super) async fn end_integration_try(
        &self,
        mut integration: IntegrationTry,
        bundle: &Bundle,
        result: Result<Result<Tick, IntegrationError>, llm::PanicPayload>,
    ) -> Result<Tick, IntegrationError> {
        let stage = &mut integration.stage;
        let result = stage.or_panic(result);
        match self.store.check_runs().list_by_bundle(&bundle.id).await {
            Ok(mut runs) => {
                runs.retain(|r| r.executor == Role::Integrator && r.created_at >= integration.started_at);
                stage.output("check_runs", &runs);
            }
            Err(e) => {
                warn!(error = %e, bundle_id = %bundle.id, "check-run lookup failed; the trace omits the validation runs");
                stage.output("check_runs", &format!("cannot be read: {e}"));
            }
        }
        match &result {
            Ok(tick) => {
                stage.output("tick", tick);
                stage.succeed();
            }
            Err(e) => stage.fail(e),
        }
        result
    }

    /// Where the checks of a review write output that is too long to pass on.
    /// Beside the `work/<id>` folders of the implementer. `None` leaves it to
    /// the tool layer, which uses the system's temp folder.
    pub(super) fn check_output_dir(&self, bundle: &Bundle) -> Option<PathBuf> {
        telemetry::session_run_dir(&self.session_id, &self.target_slug, &self.process_id)
            .inspect_err(|e| warn!(error = %e, "no run directory; whole check output goes to the temp folder"))
            .ok()
            .map(|dir| dir.join("bundle").join(bundle.id.as_ref()))
    }
}
