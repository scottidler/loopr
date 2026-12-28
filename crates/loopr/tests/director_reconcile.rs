#![allow(clippy::unwrap_used)]

//! Integration tests for how a start of the daemon resumes the active Plans
//! (`daemon/runner.rs`; Director Phase 1 follow-up, Phase 2 of `docs/design/2026-05-09-director-phase-1-followups.md`).
//!
//! The startup reconcile path is what allows a daemon restart to resume
//! per-Plan Director supervision without manual intervention. Two cases:
//!
//! 1. An `Active` Plan on disk gets a fresh Director task spawned into
//!    `ctx.director_tasks` — this is the cold-boot recovery path.
//! 2. A `Stalled` Plan is skipped — this is what closes the cold-boot
//!    death loop introduced when a Director exhausts its retry budget
//!    (the new `PlanStatus::Stalled` marker; Phase 1).
//!
//! The tests pre-seed `plans.jsonl` via a real `Store` opened on a fresh
//! `TempDir`, close that store, then call `build_context` (which runs
//! reconcile -> resume_active_plans). They assert `director_tasks`
//! count immediately, before any `.await` between the lock and the
//! assertion gives the runtime a chance to schedule the spawned task —
//! `JoinSet::len` counts spawned-but-not-joined tasks regardless of
//! whether they have begun running, so the count is robust either way.

mod common;

use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use domain::{AcceptanceCriteria, BackgroundItem, Plan, PlanStatus, Role, Work, WorkStatus};
use llm::{
    FatalReason, LlmClient, LlmError, Message, MeteredLlmClient, ScriptedLlm, ToolCall, ToolSchema, Turn, Usage,
};
use loopr::config::Config;
use loopr::daemon::{DaemonContext, build_context};
use serde_json::json;
use store::Store;
use telemetry::digest::process::ProcessSnapshot;
use telemetry::{ProcessId, SessionId};
use tempfile::TempDir;
use tools::SandboxMode;

use common::init_git_repo;

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn cold_boot_respawns_director_for_active_plan() {
    let tempdir = TempDir::new().unwrap();
    init_git_repo(tempdir.path());
    let target = tempdir.path().to_path_buf();

    // Pre-seed: one Active Plan WITH a Work — a mid-flight Plan that was
    // already decomposed. `Plan::new` defaults to `Active`. (A zero-Works
    // Active Plan now re-decomposes instead of respawning a Director; see
    // `cold_boot_redecomposes_active_plan_with_zero_works`.)
    {
        let store = Store::open(&target).await.unwrap();
        let plan = Plan::new("active-cold-boot".to_string());
        let mut work = Work::new(plan.id.clone(), "wk-1".to_string());
        work.acceptance_criteria = AcceptanceCriteria::from_texts(vec!["assert it works".to_string()]);
        store.plans().create(plan).await.unwrap();
        store.works().create(work).await.unwrap();
        store.close().await.unwrap();
    }

    let ctx = build_test_context(&target).await;
    {
        let tasks = ctx.director_tasks.lock().await;
        assert_eq!(
            tasks.len(),
            1,
            "Active Plan with Works must respawn exactly one Director task on cold boot"
        );
    }
    teardown(ctx).await;
}

/// Bullet 13: an Active Plan with ZERO Works on cold boot was stalled
/// during/before decomposition (a shutdown/drain that skipped
/// `decompose_and_dispatch`, or a crash mid-decompose). The reconcile
/// must re-enter `decompose_and_dispatch` (a `plan_create_tasks` task),
/// NOT spawn a Director to supervise nothing.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn cold_boot_redecomposes_active_plan_with_zero_works() {
    let tempdir = TempDir::new().unwrap();
    init_git_repo(tempdir.path());
    let target = tempdir.path().to_path_buf();

    {
        let store = Store::open(&target).await.unwrap();
        let plan = Plan::new("active-zero-works".to_string());
        store.plans().create(plan).await.unwrap();
        store.close().await.unwrap();
    }

    // If the re-decompose task is scheduled before teardown, let decompose
    // fail gracefully (three retryable tool errors → DecomposerError, then
    // Plan->Stalled) rather than panic on an empty tool queue.
    let llm = ScriptedLlm::new();
    for _ in 0..3 {
        llm.queue_tool(Err(llm::LlmError::Retryable {
            reason: llm::RetryableReason::Network {
                detail: "test: no decompose".to_string(),
            },
        }));
    }
    let ctx = build_test_context_with_llm(&target, llm).await;
    {
        let dtasks = ctx.director_tasks.lock().await;
        assert_eq!(
            dtasks.len(),
            0,
            "zero-Works Active Plan must NOT spawn a Director directly"
        );
    }
    {
        let ptasks = ctx.plan_create_tasks.lock().await;
        assert_eq!(
            ptasks.len(),
            1,
            "zero-Works Active Plan must spawn exactly one re-decompose task"
        );
    }
    teardown(ctx).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn cold_boot_skips_stalled_plan() {
    let tempdir = TempDir::new().unwrap();
    init_git_repo(tempdir.path());
    let target = tempdir.path().to_path_buf();

    // Pre-seed: one Stalled Plan. The transition is Director-role-only
    // per the FSM table; we apply it here so the on-disk record matches
    // exactly what a retry-budget-exhausted Plan looks like in production.
    {
        let store = Store::open(&target).await.unwrap();
        let mut plan = Plan::new("stalled-cold-boot".to_string());
        plan.transition(PlanStatus::Stalled, Role::Director).unwrap();
        store.plans().create(plan).await.unwrap();
        store.close().await.unwrap();
    }

    let ctx = build_test_context(&target).await;
    {
        let tasks = ctx.director_tasks.lock().await;
        assert_eq!(
            tasks.len(),
            0,
            "Stalled Plan must NOT respawn a Director — that is the cold-boot loop fix"
        );
    }
    teardown(ctx).await;
}

/// Convergence test: end-to-end proof that the Phase 1-4 stack closes
/// the cold-boot death loop.
///
/// Setup: a Plan with one Work pre-seeded as Blocked + attempt_count=99.
/// The Director's first iteration receives a single `retry_work`
/// action; Layer-2's retry-budget cap (default 3, so 99 >= 3)
/// transitions the Plan to Stalled and exits with NeedHelp. We then
/// build a fresh DaemonContext on the same target and assert that the
/// resume_active_plans filter does NOT respawn a Director —
/// this is what would have happened pre-fix and would have looped on
/// every restart.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn convergence_retry_exhaustion_stalls_plan_and_skips_on_restart() {
    let tempdir = TempDir::new().unwrap();
    init_git_repo(tempdir.path());
    let target = tempdir.path().to_path_buf();

    // Pre-seed a Plan + a Blocked Work with attempt_count well above
    // the default cap. We bypass the FSM here because this is a fixture,
    // not a state walk; production callers go through
    // `transition_and_persist_work` and don't hand-write `status`.
    let plan_id = {
        let store = store::Store::open(&target).await.unwrap();
        let plan = Plan::new("converge".to_string());
        let plan_id = plan.id.clone();
        store.plans().create(plan.clone()).await.unwrap();

        let mut work = Work::new(plan.id.clone(), "wk-stuck".to_string());
        work.status = WorkStatus::Blocked;
        work.attempt_count = 99;
        work.acceptance_criteria = AcceptanceCriteria::from_texts(vec!["fix it".to_string()]);
        let work_id_s = work.id.to_string();
        store.works().create(work).await.unwrap();
        store.close().await.unwrap();

        // First context: queue a single `retry_work` action so the
        // Director's first iteration trips the cap. NeedHelp doesn't
        // restart, so one response is enough — `repeating` would mask a
        // bug where the cap doesn't fire.
        let llm = ScriptedLlm::new();
        llm.queue_free_for(
            "claude-opus-5-6",
            Ok(json!([{
                "action": "retry_work",
                "work_id": work_id_s,
                "failed_attempt": 99,
                "start": "continue",
                "guidance": ""
            }])
            .to_string()),
        );

        let ctx = build_test_context_with_llm(&target, llm).await;

        // Poll: the Director runs in a spawned task, so we wait for the
        // Plan -> Stalled persist before tearing down.
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            let p = ctx.store.plans().get(&plan_id).await.unwrap();
            if p.status == PlanStatus::Stalled {
                break;
            }
            if Instant::now() > deadline {
                panic!("Plan never reached Stalled within 5s (status={:?})", p.status);
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }

        teardown(ctx).await;
        plan_id
    };

    // Second context: a fresh daemon boot against the same target. The
    // Plan is now Stalled on disk; resume_active_plans's filter
    // (`status == PlanStatus::Active`) skips it, and director_tasks
    // stays empty — exactly the cold-boot loop fix.
    let ctx = build_test_context(&target).await;
    {
        let tasks = ctx.director_tasks.lock().await;
        assert_eq!(
            tasks.len(),
            0,
            "after Stalled persist, daemon restart MUST NOT respawn a Director"
        );
    }
    let p = ctx.store.plans().get(&plan_id).await.unwrap();
    assert_eq!(p.status, PlanStatus::Stalled, "Plan must remain Stalled across boots");
    teardown(ctx).await;
}

/// Start a daemon whose model refuses its first call, on a Plan with `works`. Returns the Plan and
/// its cost. The script has one reply, so a second call panics, and the reason would say that.
async fn refused_plan(works: &[&str], reply: impl Fn(&ScriptedLlm, LlmError)) -> (Plan, u64) {
    let tempdir = TempDir::new().unwrap();
    init_git_repo(tempdir.path());
    let target = tempdir.path();
    let plan = Plan::new("refused".to_string());
    let store = Store::open(target).await.unwrap();
    store.plans().create(plan.clone()).await.unwrap();
    for title in works {
        let mut work = Work::new(plan.id.clone(), title.to_string());
        work.status = WorkStatus::Blocked;
        work.acceptance_criteria = AcceptanceCriteria::from_texts(vec!["it works".to_string()]);
        store.works().create(work).await.unwrap();
    }
    store.close().await.unwrap();

    let llm = ScriptedLlm::new();
    let refused = LlmError::Fatal {
        reason: FatalReason::Refused {
            message: "the model refused to answer".to_string(),
            usage: Usage {
                output_tokens: 1_000_000,
                model: Some("claude-opus-5-6".to_string()),
                ..Usage::default()
            },
        },
    };
    reply(&llm, refused);
    let snapshot = Arc::new(std::sync::Mutex::new(ProcessSnapshot::new("claude-opus-5-6")));
    let metered = MeteredLlmClient::new(llm.clone(), Arc::clone(&snapshot));
    let ctx = build_test_context_with_llm(target, metered).await;
    let deadline = Instant::now() + Duration::from_secs(10);
    let plan = loop {
        let now = ctx.store.plans().get(&plan.id).await.unwrap();
        if now.status == PlanStatus::Stalled {
            break now;
        }
        assert!(Instant::now() < deadline, "not stalled: {:?}", now.status);
        tokio::time::sleep(Duration::from_millis(20)).await;
    };
    assert!(llm.is_empty());
    teardown(ctx).await;
    let snapshot = snapshot.lock().unwrap();
    assert_eq!(snapshot.llm_calls, 1);
    (plan, snapshot.llm_cost_micros)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_refused_director_or_decomposer_stalls_the_plan_with_the_reason_and_its_cost() {
    let director = refused_plan(&["wk-1"], |llm, refused| {
        llm.queue_free_for("claude-opus-5-6", Err(refused));
    });
    let decomposer = refused_plan(&[], |llm, refused| llm.queue_tool(Err(refused)));
    for (plan, cost) in [director.await, decomposer.await] {
        let reason = plan.stalled_reason.unwrap();
        assert!(reason.contains("the model refused to answer"), "{reason}");
        assert!(cost > 0);
    }
}

/// Decomposes [`GOAL`], or fails. No other role gets anywhere.
struct SecondDecomposer {
    fails: bool,
    /// Replaced by a directory during the decomposition, so that every later
    /// write to it fails.
    breaks: Option<PathBuf>,
}

const GOAL: &str = "- build it\n- it was slow";

impl LlmClient for SecondDecomposer {
    async fn complete_with_tool(
        &self,
        _system: &str,
        _user: &str,
        _tool: ToolSchema,
        _model: Option<&str>,
    ) -> Result<(ToolCall, Usage), LlmError> {
        if let Some(file) = &self.breaks {
            std::fs::remove_file(file).unwrap();
            std::fs::create_dir(file).unwrap();
        }
        if self.fails {
            return Err(no_model());
        }
        let call = ToolCall {
            tool_name: "submit_decomposition".to_string(),
            input: json!({
                "children": [{
                    "title": "Build it",
                    "content": "Build it.",
                    "acceptance_criteria": ["it is there"],
                    "files": ["it.txt"],
                    "plan_requirements": [{"items": ["1"]}],
                }],
                "background": [{"items": ["2"], "reason": "history"}],
            }),
        };
        Ok((call, Usage::default()))
    }

    async fn complete_free(
        &self,
        _system: &str,
        _messages: &[Message],
        _model: Option<&str>,
    ) -> Result<(String, Usage), LlmError> {
        Ok((r#"[{"action":"done","summary":"test"}]"#.to_string(), Usage::default()))
    }

    async fn converse(
        &self,
        _system: &str,
        _messages: &[Message],
        _tools: &[ToolSchema],
        _model: Option<&str>,
    ) -> Result<(Turn, Usage), LlmError> {
        Err(no_model())
    }

    fn model(&self) -> &str {
        "second-decomposer"
    }
}

fn no_model() -> LlmError {
    LlmError::Fatal {
        reason: FatalReason::BadRequest("no model".to_string()),
    }
}

/// Start a daemon on a Plan that a crash left with a background and no Works,
/// and wait for its decomposition. Returns the Plan and the number of its Works.
async fn restart_after_a_lost_decomposition(fails: bool, breaks_writes: bool) -> (Plan, usize) {
    let tempdir = TempDir::new().unwrap();
    init_git_repo(tempdir.path());
    let target = tempdir.path();
    let mut plan = Plan::new(GOAL.to_string());
    plan.background = Some(vec![BackgroundItem {
        number: 1,
        text: "build it".to_string(),
        headings: Vec::new(),
        context: Vec::new(),
        reason: "from the lost decomposition".to_string(),
        checked_by_no_work: false,
    }]);
    let store = Store::open(target).await.unwrap();
    store.plans().create(plan.clone()).await.unwrap();
    store.close().await.unwrap();

    let llm = SecondDecomposer {
        fails,
        breaks: breaks_writes.then(|| target.join(".loopr/taskstore/plans.jsonl")),
    };
    let ctx = build_test_context_with_llm(target, llm).await;
    while ctx.plan_create_tasks.lock().await.join_next().await.is_some() {}
    let saved = ctx.store.plans().get(&plan.id).await.unwrap();
    let work_count = ctx.store.works().list().await.unwrap().len();
    teardown(ctx).await;
    (saved, work_count)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn restart_replaces_the_background_of_a_lost_decomposition() {
    let (plan, work_count) = restart_after_a_lost_decomposition(false, false).await;
    assert_eq!(plan.background.unwrap()[0].reason, "history");
    assert_eq!(work_count, 1);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn restart_shows_no_old_background_when_the_new_one_cannot_be_saved() {
    let (plan, work_count) = restart_after_a_lost_decomposition(false, true).await;
    assert_eq!(work_count, 0, "no Work without its background");
    assert_eq!(plan.background, None);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn restart_shows_no_old_background_when_the_decomposition_fails() {
    let (plan, work_count) = restart_after_a_lost_decomposition(true, false).await;
    assert_eq!((plan.status, work_count), (PlanStatus::Stalled, 0));
    assert_eq!(plan.background, None);
}

/// Otherwise Works would start under a list that is not theirs.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn restart_stalls_when_the_old_background_cannot_be_cleared() {
    let tempdir = TempDir::new().unwrap();
    init_git_repo(tempdir.path());
    let target = tempdir.path();
    let mut plan = Plan::new(GOAL.to_string());
    plan.background = Some(Vec::new());
    let store = Store::open(target).await.unwrap();
    store.plans().create(plan.clone()).await.unwrap();
    store.close().await.unwrap();
    let file = target.join(".loopr/taskstore/plans.jsonl");
    let mut permissions = std::fs::metadata(&file).unwrap().permissions();
    permissions.set_readonly(true);
    std::fs::set_permissions(&file, permissions).unwrap();

    let llm = SecondDecomposer {
        fails: false,
        breaks: None,
    };
    let ctx = build_test_context_with_llm(target, llm).await;
    while ctx.plan_create_tasks.lock().await.join_next().await.is_some() {}
    // The stall is a write of the Plan too. It is tried until it works.
    let mut permissions = std::fs::metadata(&file).unwrap().permissions();
    permissions.set_mode(0o644);
    std::fs::set_permissions(&file, permissions).unwrap();
    while ctx.director_tasks.lock().await.join_next().await.is_some() {}

    let saved = ctx.store.plans().get(&plan.id).await.unwrap();
    assert_eq!(saved.status, PlanStatus::Stalled);
    let reason = saved.stalled_reason.unwrap();
    assert!(reason.contains("could not be cleared"), "{reason}");
    assert!(ctx.store.works().list().await.unwrap().is_empty());
    teardown(ctx).await;
}

/// Build a `DaemonContext` against a pre-seeded target. Mirrors
/// `common::harness::spawn_test_daemon` minus the IPC listener — these
/// tests only exercise the reconcile path that runs inside `build_context`,
/// so no socket is needed.
async fn build_test_context(target: &Path) -> Arc<DaemonContext<ScriptedLlm>> {
    let llm = ScriptedLlm::new();
    // Queue a single Director "done" response in case the Active-Plan
    // case's task is scheduled before teardown — keeps the runtime quiet
    // rather than letting a queue-empty panic surface in the test log.
    llm.queue_free_for(
        "claude-opus-5-6",
        Ok(r#"[{"type":"done","summary":"reconcile-test"}]"#.to_string()),
    );
    build_test_context_with_llm(target, llm).await
}

/// Sibling of `build_test_context` that lets a caller pre-seed the
/// `ScriptedLlm` with a specific Director response. Used by the
/// convergence test where a single `retry_work` action must trip
/// the Layer-2 retry-budget cap.
async fn build_test_context_with_llm<L>(target: &Path, llm: L) -> Arc<DaemonContext<L>>
where
    L: LlmClient + Send + Sync + 'static,
{
    let session_id = SessionId::parse("20260509-000000").unwrap();
    let process_id = ProcessId::parse("pc-rec001").unwrap();
    let target_slug = "-test-reconcile".to_string();

    let mut config = Config::default();
    config.audit.enabled = false;
    config.tools.sandbox = SandboxMode::Off;
    // Tight intervals so any spawned Director iterates quickly during the
    // brief lifetime of this test. Production overrides via .loopr/config.yml.
    config.agents.director.poll_interval_secs = 0;
    config.agents.director.idle_interval_secs = 0;
    // Phase 12 (validation-by-default): this file tests Director
    // reconcile, not Integrator validation; opt out of the
    // require-validation-by-default startup gate.
    config.integrator.require_validation = false;

    let snapshot = Arc::new(std::sync::Mutex::new(ProcessSnapshot::new("test-stub-model")));

    build_context(
        target.to_path_buf(),
        session_id,
        target_slug,
        process_id,
        0,
        llm,
        config,
        false,
        snapshot,
        common::test_trace(target),
    )
    .await
    .unwrap()
}

/// Tear down a context: cancel any spawned Director tasks, then unwrap
/// the Arc and close the store. Mirrors `TestDaemon::shutdown` minus the
/// IPC accept-loop drain.
async fn teardown<L: LlmClient + Send + Sync + 'static>(ctx: Arc<DaemonContext<L>>) {
    ctx.shutting_down.store(true, std::sync::atomic::Ordering::Relaxed);
    ctx.shutdown_notify.notify_waiters();
    {
        let mut tasks = ctx.plan_create_tasks.lock().await;
        tasks.shutdown().await;
    }
    {
        let mut tasks = ctx.director_tasks.lock().await;
        tasks.shutdown().await;
    }
    if let Ok(owned) = Arc::try_unwrap(ctx) {
        let store_clone = Arc::clone(&owned.store);
        drop(owned);
        if let Ok(store) = Arc::try_unwrap(store_clone) {
            let _ = store.close().await;
        }
    }
}
