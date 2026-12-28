#![allow(clippy::unwrap_used)]
//! Phase 2 regression: the restart-budget healthy-run reset must apply
//! on the FINAL-restart arm too, not only while `restart < max_restarts`.
//! Pulled into its own submodule (mirroring `operator.rs`) to keep the
//! parent `tests.rs` under the 1500-line bloat-task cap.
//!
//! `use super::*;` imports the scaffolding (`FakeLlm`, `FakeStore`,
//! `RecordingSpawner`, `make_work`, `fast_config`, `make_deps`, etc.)
//! from the parent `tests` module via submodule privilege.

use std::sync::Arc;
use std::sync::Mutex;

use serde_json::json;

use domain::{Plan, PlanId, PlanStatus, WorkStatus};
use llm::{FatalReason, LlmClient, LlmError, Message, ToolCall, ToolSchema as LlmToolSchema, Usage};

use super::{FakeStore, RecordingSpawner, fast_config, make_deps, make_work};
use crate::config::DirectorConfig;
use crate::director::{DirectorError, run_director};
use crate::reply::script::Script;
use crate::shutdown::Shutdown;

/// `FakeLlm` variant that returns `Err` on specific 1-based call numbers
/// and a fixed `{action: done}` response otherwise. The queue-based
/// `FakeLlm` in the parent module only ever returns `Ok`, so it cannot
/// drive `run_director`'s outer restart dispatcher through a real
/// `LlmError` — which is exactly what this regression needs to exercise
/// the healthy-run restart-budget reset.
struct FlakyLlm {
    call_count: Mutex<u32>,
    error_at: Vec<u32>,
    /// Mirrors `FakeLlm::with_shutdown_after`: ask for a shutdown once
    /// `call_count` reaches `threshold`, so the test can end the (otherwise-infinite) Director loop deterministically once it has
    /// proven it survived past the budget-exhaustion point.
    shutdown_after: Option<(Shutdown, u32)>,
}

impl FlakyLlm {
    fn new(error_at: Vec<u32>) -> Self {
        Self {
            call_count: Mutex::new(0),
            error_at,
            shutdown_after: None,
        }
    }

    fn with_shutdown_after(mut self, shutdown: Shutdown, calls: u32) -> Self {
        self.shutdown_after = Some((shutdown, calls));
        self
    }

    fn calls(&self) -> u32 {
        *self.call_count.lock().unwrap()
    }
}

impl LlmClient for FlakyLlm {
    async fn complete_with_tool(
        &self,
        _system: &str,
        _user: &str,
        _tool: LlmToolSchema,
        _model: Option<&str>,
    ) -> Result<(ToolCall, Usage), LlmError> {
        panic!("FlakyLlm: complete_with_tool not used in Director tests")
    }

    async fn complete_free(
        &self,
        _system: &str,
        _messages: &[Message],
        _model: Option<&str>,
    ) -> Result<(String, Usage), LlmError> {
        let count = {
            let mut c = self.call_count.lock().unwrap();
            *c += 1;
            *c
        };
        if let Some((shutdown, threshold)) = &self.shutdown_after
            && count >= *threshold
        {
            shutdown.request();
        }
        if self.error_at.contains(&count) {
            // A retryable one is tried again inside the call, and no session ends.
            return Err(LlmError::Fatal {
                reason: FatalReason::BadRequest("flaky".to_string()),
            });
        }
        Ok((
            json!([{ "action": "done", "summary": "ok" }]).to_string(),
            Usage::default(),
        ))
    }
}

/// Break-to-prove: on pre-fix code the healthy-run reset only fired
/// inside the `restart < max_restarts` guard. With `max_restarts = 1`:
///
/// - Restart attempt 1 fails immediately (call #1; 0 healthy
///   iterations). `0 < 1` -> budget check applies, no reset (0 < 10
///   healthy iters), `restart` becomes 1.
/// - Restart attempt 2 runs 10 healthy iterations (calls #2-#11) then
///   fails (call #12). Now `restart == max_restarts` (`1 == 1`): the
///   OLD guard (`restart < max_restarts`) is false here, so pre-fix
///   code fell straight to `Err(e) => return Err(e)` and the Director
///   died on its very next transient blip despite 10 healthy
///   iterations — exactly the bug bullet 7 exists to prevent. The FIXED
///   guard also matches when `iterations_completed >=
///   HEALTHY_ITERS_BEFORE_RESTART_RESET`, so the budget resets and a
///   3rd restart attempt begins instead of the loop terminating.
/// - Restart attempt 3's first call (#13) succeeds and fires the
///   shutdown, so the test observes a clean `Ok(())` exit rather
///   than the `Err` a pre-fix run would have returned at call #12.
#[tokio::test]
async fn run_director_healthy_run_resets_budget_on_final_restart_arm() {
    let plan_id = PlanId::new();
    let pending = make_work(plan_id.clone(), "wk-pending", WorkStatus::Pending);
    let store = FakeStore::with(vec![pending], vec![]);
    let shutdown = Shutdown::default();

    let llm = FlakyLlm::new(vec![1, 12]).with_shutdown_after(shutdown.clone(), 13);
    let spawner = Arc::new(RecordingSpawner::default());
    let mut config = fast_config();
    config.max_restarts = 1;
    let deps = make_deps(llm, store, spawner, config, shutdown.clone());

    run_director(&plan_id, &deps)
        .await
        .expect("director must survive the 2nd (final-restart-arm) failure and exit cleanly on shutdown");

    assert!(
        deps.llm.calls() >= 13,
        "expected the Director to reach a 3rd restart attempt (>= 13 LLM calls); got {}",
        deps.llm.calls()
    );
}

/// Ten good passes give the restarts back, so sessions that fail after them follow
/// each other for ever, unless the limits go on. The shutdown ends the test on code
/// that counts per session.
async fn stopped_over_restarts(config: DirectorConfig) -> (String, u32) {
    let store = FakeStore::with(vec![make_work(PlanId::new(), "w", WorkStatus::Pending)], vec![]);
    let shutdown = Shutdown::default();
    let failures = (1..20).map(|n| n * 11).collect();
    let llm = FlakyLlm::new(failures).with_shutdown_after(shutdown.clone(), 100);
    let deps = make_deps(llm, store, Arc::new(RecordingSpawner::default()), config, shutdown);
    match run_director(&PlanId::new(), &deps).await {
        Err(DirectorError::NeedHelp(reason)) => (reason, deps.llm.calls()),
        other => panic!("no limit ended it: {other:?}"),
    }
}

#[tokio::test(start_paused = true)]
async fn the_limit_on_passes_goes_on_over_restarts() {
    let config = DirectorConfig {
        max_restarts: 1,
        max_iterations: 25,
        ..fast_config()
    };
    let (reason, calls) = stopped_over_restarts(config).await;
    assert!(
        reason.starts_with("max_iterations reached (25 iterations)\n"),
        "{reason}"
    );
    assert_eq!(calls, 27, "25 passes and the two calls that failed");
}

/// A session of ten passes takes 6,000 seconds.
#[tokio::test(start_paused = true)]
async fn the_limit_on_time_goes_on_over_restarts() {
    let config = DirectorConfig {
        max_restarts: 1,
        idle_interval_secs: 600,
        max_wall_clock_secs: 10_000,
        ..fast_config()
    };
    let (reason, _) = stopped_over_restarts(config).await;
    assert!(reason.starts_with("wall-clock budget exceeded (10"), "{reason}");
}

#[tokio::test(start_paused = true)]
async fn over_the_budget_there_is_no_restart() {
    for (spent, calls) in [(true, 1), (false, 2)] {
        let store = FakeStore::with(vec![make_work(PlanId::new(), "w", WorkStatus::Pending)], vec![]);
        let shutdown = Shutdown::default();
        let llm = FlakyLlm::new(vec![1]).with_shutdown_after(shutdown.clone(), 2);
        let spawner = Arc::new(RecordingSpawner::default());
        *spawner.budget_is_spent.lock().unwrap() = spent;
        let config = DirectorConfig {
            max_restarts: 1,
            ..fast_config()
        };
        let deps = make_deps(llm, store, spawner, config, shutdown);
        run_director(&PlanId::new(), &deps).await.unwrap();
        assert_eq!(deps.llm.calls(), calls);
    }
}

#[tokio::test(start_paused = true)]
async fn a_refused_director_stalls_the_plan_and_makes_no_second_call() {
    let plan = Plan::new("p".to_string());
    let plan_id = plan.id.clone();
    let works = vec![make_work(plan_id.clone(), "w", WorkStatus::Pending)];
    let store = FakeStore::with_plan(works, vec![], plan);
    let config = DirectorConfig {
        max_restarts: 3,
        ..fast_config()
    };
    // It panics on a second call.
    let llm = Script::default().refused();
    let deps = make_deps(llm, store, Arc::default(), config, Shutdown::default());
    let error = run_director(&plan_id, &deps).await.unwrap_err();
    assert!(
        matches!(&error, DirectorError::NeedHelp(why) if why.starts_with("the model refused to answer")),
        "{error:?}"
    );
    assert_eq!(deps.llm.calls(), 1);
    assert_eq!(deps.store.plan_status(), Some(PlanStatus::Stalled));
    let reason = deps.store.stalled_reason().unwrap();
    assert!(reason.contains("the model refused to answer"), "{reason}");
}
