//! The `stage` lines of one Director iteration.

use context::ContextBuilder;
use llm::{CallContext, LlmClient, StageRun, catch_panic};

use super::{DirectorDeps, DirectorError, DirectorIterOutcome, DirectorSession, DirectorStore, WorkSpawner};

impl DirectorSession {
    /// One iteration of the Director loop, without the sleep/shutdown
    /// trailing `select!`. Mutates session state (iteration counter,
    /// pattern tracker, mode, grace counter, history, lifeguard). The
    /// outer caller is responsible for either sleeping + waiting on
    /// shutdown (the production loop) or exiting (tests asserting on
    /// a single iteration's side-effects).
    ///
    /// Writes one input and one output line to the trace, also when the
    /// iteration finds the goal done, fails or panics.
    pub async fn run_once<L, S, C, P>(
        &mut self,
        deps: &DirectorDeps<L, S, C, P>,
    ) -> Result<DirectorIterOutcome, DirectorError>
    where
        L: LlmClient,
        S: DirectorStore,
        C: ContextBuilder,
        P: WorkSpawner,
    {
        self.iteration += 1;
        CallContext::begin_iteration(self.iteration);
        let mut stage = StageRun::new(CallContext::current(), "direct");
        let caught = catch_panic(self.iterate(deps, &mut stage)).await;
        let result = stage.or_panic(caught);
        match &result {
            Ok(_) => stage.succeed(),
            Err(e) => stage.fail(e),
        }
        result
    }
}
