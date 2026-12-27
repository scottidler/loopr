//! An attempt owns its Bundle: what a crash between two writes, a dirty target,
//! a retry and another branch in the target leave behind, through the real
//! daemon.

#![allow(clippy::unwrap_used)]

mod common;

use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use agents::WorkSpawner;
use domain::{
    AcceptanceCriteria, AuditOutcome, Bundle, BundleStatus, CheckRun, FailureCause, FailureReason, Plan, PlanStatus,
    Role, Work, WorkId, WorkStatus,
};
use ipc::{DaemonResponse, MethodName, PlanCreateResult};
use llm::{
    CallContext, FatalReason, LlmClient, LlmError, Message, MessageContent, ToolCall, ToolSchema, Turn, Usage, asks,
};
use loopr::config::Config;
use loopr::daemon::context::DaemonSpawner;
use loopr::daemon::{DaemonContext, DaemonHandle, build_context, serve_core};
use loopr::transport::{ClientTimeouts, IpcClient};
use serde_json::{Value, json};
use store::Store;
use telemetry::digest::process::ProcessSnapshot;
use telemetry::{ProcessId, SessionId};
use tempfile::TempDir;
use tokio::task::JoinHandle;
use tools::SandboxMode;

use common::{init_git_repo, test_trace, test_trace_path};

const LONG_ENOUGH: Duration = Duration::from_secs(8);
const ACCEPT: &str = r#"{"kind":"accept","summary":"fine","evidence":[{"criterion":1,"sources":[{"run":1}]}]}"#;

// ---------- The model ----------

#[derive(Clone, Copy)]
enum Does {
    /// Write `work.txt` with this text and propose it.
    Propose(&'static str),
    /// Declare that no change is needed.
    Nothing,
    Fail,
}

/// The Implementer waits for its next order. The Reviewer accepts everything,
/// and the Director accepts what was reviewed and does nothing else.
#[derive(Clone, Default)]
struct Model {
    orders: Arc<Mutex<VecDeque<Does>>>,
    /// The worktree of each attempt that asked the model.
    asked_in: Arc<Mutex<Vec<PathBuf>>>,
}

impl Model {
    fn order(&self, does: Does) {
        self.orders.lock().unwrap().push_back(does);
    }

    fn worktrees(&self) -> Vec<PathBuf> {
        self.asked_in.lock().unwrap().clone()
    }
}

fn first_text(message: Option<&Message>) -> &str {
    match message.and_then(|m| m.content.first()) {
        Some(MessageContent::Text { text }) => text,
        _ => panic!("a message without text"),
    }
}

impl LlmClient for Model {
    async fn complete_with_tool(
        &self,
        _: &str,
        _: &str,
        _: ToolSchema,
        _: Option<&str>,
    ) -> Result<(ToolCall, Usage), LlmError> {
        Err(LlmError::Fatal {
            reason: FatalReason::BadRequest("no decomposition here".to_string()),
        })
    }

    async fn complete_free(&self, _: &str, messages: &[Message], _: Option<&str>) -> Result<(String, Usage), LlmError> {
        if CallContext::current().role.as_deref() == Some("reviewer") {
            return Ok((ACCEPT.to_string(), Usage::default()));
        }
        let reviewed = first_text(messages.last())
            .lines()
            .filter(|l| l.contains("Reviewed"))
            .find_map(|l| {
                l.split(|c: char| !c.is_alphanumeric() && c != '-')
                    .find(|t| t.starts_with("bd-") && t.len() > 3)
            });
        let action = match reviewed {
            Some(id) => json!({"action": "accept_bundle", "bundle_id": id}),
            None => json!({"action": "done", "summary": "waiting"}),
        };
        Ok((json!([action]).to_string(), Usage::default()))
    }

    async fn converse(
        &self,
        _: &str,
        messages: &[Message],
        _: &[ToolSchema],
        _: Option<&str>,
    ) -> Result<(Turn, Usage), LlmError> {
        let worktree = first_text(messages.first())
            .lines()
            .find_map(|l| l.strip_prefix("Worktree: "))
            .unwrap();
        self.asked_in.lock().unwrap().push(PathBuf::from(worktree));
        let start = Instant::now();
        while start.elapsed() < LONG_ENOUGH {
            let order = self.orders.lock().unwrap().pop_front();
            match order {
                Some(Does::Propose(text)) => {
                    let turn = asks([
                        ("write", json!({"path": "work.txt", "content": text})),
                        ("bash", json!({"command": "test -f work.txt"})),
                        ("propose_bundle", json!({"claims": ["wrote work.txt"]})),
                    ]);
                    return Ok((turn, Usage::default()));
                }
                Some(Does::Nothing) => {
                    let turn = asks([
                        ("bash", json!({"command": "test -f README"})),
                        ("done", json!({"message": "it is there already"})),
                    ]);
                    return Ok((turn, Usage::default()));
                }
                Some(Does::Fail) => break,
                None => tokio::time::sleep(Duration::from_millis(2)).await,
            }
        }
        Err(LlmError::Fatal {
            reason: FatalReason::BadRequest("the test says no".to_string()),
        })
    }

    fn model(&self) -> &str {
        "does-as-told"
    }
}

// ---------- A target as an earlier daemon left it ----------

fn git(repo: &Path, args: &[&str]) -> String {
    let out = Command::new("git").arg("-C").arg(repo).args(args).output().unwrap();
    assert!(
        out.status.success(),
        "git {args:?}: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8_lossy(&out.stdout).trim().to_string()
}

/// Commit `name` on `branch` and leave `main` checked out.
fn commit_on(repo: &Path, branch: &str, name: &str) -> String {
    git(repo, &["checkout", "-q", branch]);
    std::fs::write(repo.join(name), name).unwrap();
    git(repo, &["add", name]);
    git(repo, &["commit", "-q", "-m", name]);
    let commit = git(repo, &["rev-parse", "HEAD"]);
    git(repo, &["checkout", "-q", "main"]);
    commit
}

/// An active Plan on its own branch, with one Work.
struct Left {
    dir: TempDir,
    plan: Plan,
    branch: String,
    work: Work,
    bundles: Vec<Bundle>,
    runs: Vec<CheckRun>,
}

impl Left {
    fn new(status: WorkStatus, attempt_count: u32) -> Self {
        let dir = TempDir::new().unwrap();
        init_git_repo(dir.path());
        // Without it, the integrator takes the store for changes of the operator.
        std::fs::write(dir.path().join(".git/info/exclude"), ".loopr/\n.taskstore/\n").unwrap();
        commit_on(dir.path(), "main", "README");
        let mut plan = Plan::new("- build it".to_string());
        let branch = domain::own_plan_branch(&plan.id);
        git(dir.path(), &["branch", &branch]);
        plan.branch = Some(branch.clone());
        let mut work = Work::new(plan.id.clone(), "Write work.txt".to_string());
        work.acceptance_criteria = AcceptanceCriteria::from_texts(vec!["it is there".to_string()]);
        work.files = vec!["work.txt".to_string()];
        (work.status, work.attempt_count) = (status, attempt_count);
        Self {
            dir,
            plan,
            branch,
            work,
            bundles: Vec::new(),
            runs: Vec::new(),
        }
    }

    fn repo(&self) -> &Path {
        self.dir.path()
    }

    /// A Bundle of attempt 1 with a commit on its branch.
    fn with_bundle(mut self, status: BundleStatus) -> Self {
        let branch = format!("loopr/wk-{}-1", self.work.id);
        git(self.repo(), &["branch", &branch, &self.branch]);
        let mut bundle = Bundle::new(self.work.id.clone(), branch.clone(), Vec::new());
        bundle.base_commit = Some(git(self.repo(), &["rev-parse", &self.branch]));
        bundle.head_commit = Some(commit_on(self.repo(), &branch, "first-attempt.txt"));
        bundle.status = status;
        self.bundles.push(bundle);
        self
    }

    /// The merge of the Bundle, as the integrator makes it.
    fn merge(&self) -> String {
        git(self.repo(), &["checkout", "-q", &self.branch]);
        let bundle = &self.bundles[0];
        git(
            self.repo(),
            &["merge", "-q", "--no-ff", "--no-edit", &bundle.branch_name],
        );
        let merge = git(self.repo(), &["rev-parse", "HEAD"]);
        git(self.repo(), &["checkout", "-q", "main"]);
        merge
    }

    /// The run of `true` after the merge.
    fn with_validation(self, exit_code: i32) -> Self {
        self.with_run_of("true", exit_code)
    }

    fn with_run_of(mut self, command: &str, exit_code: i32) -> Self {
        let bundle = &self.bundles[0];
        self.runs.push(CheckRun::new(
            bundle.id.clone(),
            bundle.work_id.clone(),
            command.to_string(),
            exit_code,
            String::new(),
            String::new(),
            Role::Integrator,
            1,
        ));
        self
    }

    /// Changes of the operator that no `git clean` removes.
    fn make_dirty(&self) {
        std::fs::write(self.repo().join("README"), "the operator is editing").unwrap();
    }

    async fn save(&self) {
        let store = Store::open(self.repo()).await.unwrap();
        store.plans().create(self.plan.clone()).await.unwrap();
        store.works().create(self.work.clone()).await.unwrap();
        for bundle in &self.bundles {
            store.bundles().create(bundle.clone()).await.unwrap();
        }
        for run in &self.runs {
            store.check_runs().create(run.clone()).await.unwrap();
        }
        store.close().await.unwrap();
    }

    /// Save it all and start a daemon on it.
    async fn serve(self, model: &Model, customize: impl FnOnce(&mut Config)) -> Daemon {
        self.save().await;
        Daemon::start(self.dir, model, &self.work.id, customize).await
    }
}

struct Daemon {
    dir: TempDir,
    ctx: Arc<DaemonContext<Model>>,
    handle: DaemonHandle,
    served: JoinHandle<()>,
    work_id: WorkId,
}

/// The Director's sweep brings back what is stuck without waiting.
fn sweep_at_once(config: &mut Config) {
    config.agents.director.reconcile_grace_secs = 0;
}

fn validated(config: &mut Config) {
    config.integrator.validation_commands = vec!["true".to_string()];
}

impl Daemon {
    async fn start(dir: TempDir, model: &Model, work_id: &WorkId, customize: impl FnOnce(&mut Config)) -> Self {
        let target = dir.path().to_path_buf();
        let mut config = Config::default();
        config.audit.enabled = false;
        config.tools.sandbox = SandboxMode::Off;
        config.agents.director.poll_interval_secs = 0;
        config.agents.director.idle_interval_secs = 0;
        config.agents.director.needs_operator_grace_iters = u32::MAX;
        config.integrator.require_validation = false;
        customize(&mut config);
        let ctx = build_context(
            target.clone(),
            SessionId::parse("20260422-000000").unwrap(),
            "-test-attempt-ownership".to_string(),
            ProcessId::parse("pc-owns01").unwrap(),
            0,
            model.clone(),
            config,
            false,
            Arc::new(Mutex::new(ProcessSnapshot::new("test-stub-model"))),
            test_trace(&target),
        )
        .await
        .unwrap();
        let handle = DaemonHandle::from_context(&ctx);
        let serving = Arc::clone(&ctx);
        let served = tokio::spawn(async move { drop(serve_core(serving).await.unwrap()) });
        // An earlier daemon leaves its socket file, so the file alone says nothing.
        wait_until("the daemon answers", async || {
            tokio::net::UnixStream::connect(handle.socket_path()).await.is_ok()
        })
        .await;
        Self {
            dir,
            ctx,
            handle,
            served,
            work_id: work_id.clone(),
        }
    }

    fn repo(&self) -> &Path {
        self.dir.path()
    }

    /// Undo [`Left::make_dirty`]. Not with git, which an integrator can be using.
    fn make_clean(&self) {
        std::fs::write(self.repo().join("README"), "README").unwrap();
    }

    async fn ask(&self, method: MethodName, params: Value) -> DaemonResponse {
        let mut client = IpcClient::connect(self.handle.socket_path(), ClientTimeouts::default())
            .await
            .unwrap();
        client.handshake(None).await.unwrap();
        client.request(method, params).await.unwrap().0
    }

    async fn override_work(&self, target: &str) {
        let params = json!({"work_id": self.work_id.to_string(), "target_status": target});
        let resp = self.ask(MethodName::WorkOverride, params).await;
        assert!(resp.error.is_none(), "{:?}", resp.error);
    }

    async fn work(&self) -> Work {
        self.ctx.store.works().get(&self.work_id).await.unwrap()
    }

    async fn plan(&self) -> Plan {
        self.ctx.store.plans().get(&self.work().await.parent_id).await.unwrap()
    }

    /// It went through its audit, which looked at the tip of its branch.
    async fn is_audited_and_complete(&self) {
        wait_until("the Plan is complete", async || {
            self.plan().await.status == PlanStatus::Complete
        })
        .await;
        let plan = self.plan().await;
        let audits = self.ctx.store.audits().list_by_plan_id(&plan.id).await.unwrap();
        assert_eq!(audits.len(), 1);
        assert_eq!(audits[0].outcome, Some(AuditOutcome::Skipped));
        let tip = git(self.repo(), &["rev-parse", plan.branch.as_deref().unwrap()]);
        assert_eq!(audits[0].head_commit, tip);
    }

    /// By attempt.
    async fn bundles(&self) -> Vec<Bundle> {
        let mut bundles = self.ctx.store.bundles().list_by_work_id(&self.work_id).await.unwrap();
        bundles.sort_by_key(|b| b.branch_name.clone());
        bundles
    }

    async fn is(&self, status: WorkStatus) -> Work {
        wait_until(&format!("the Work is {status}"), async || {
            self.work().await.status == status
        })
        .await;
        self.work().await
    }

    /// Let the Director make a few more passes.
    async fn passes(&self, count: u64) {
        let plan_id = self.work().await.parent_id;
        let iteration = || {
            let statuses = self.ctx.director_statuses.read().unwrap();
            statuses.get(&plan_id).map_or(0, |s| u64::from(s.iteration))
        };
        let before = iteration();
        wait_until("the Director has passed", async || iteration() >= before + count).await;
    }

    async fn stop(self) -> TempDir {
        self.handle.shutdown();
        tokio::time::timeout(LONG_ENOUGH, self.served)
            .await
            .expect("the daemon ends")
            .unwrap();
        self.dir
    }
}

async fn wait_until(what: &str, done: impl AsyncFn() -> bool) {
    let start = Instant::now();
    while !done().await {
        assert!(start.elapsed() < LONG_ENOUGH, "timed out waiting until {what}");
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
}

// ---------- A Work that needs no change ----------

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_work_that_needs_no_change_is_done_and_completes_the_plan() {
    let model = Model::default();
    let left = Left::new(WorkStatus::Ready, 1);
    let (branch, before) = (left.branch.clone(), git(left.repo(), &["rev-parse", &left.branch]));
    let daemon = left.serve(&model, validated).await;
    model.order(Does::Nothing);
    let work = daemon.is(WorkStatus::Done).await;
    assert_eq!((work.attempt_count, work.failed_attempts.len()), (1, 0));
    let bundles = daemon.bundles().await;
    assert_eq!(bundles.len(), 1);
    assert_eq!(
        (bundles[0].status, &bundles[0].head_commit),
        (BundleStatus::Merged, &None)
    );
    let plan_id = daemon.plan().await.id;
    let ticks = daemon.ctx.store.ticks().list_by_plan_id(&plan_id).await.unwrap();
    assert_eq!(ticks.len(), 1);
    let runs = daemon
        .ctx
        .store
        .check_runs()
        .list_by_bundle(&bundles[0].id)
        .await
        .unwrap();
    assert!(runs.iter().any(|r| r.executor == Role::Integrator && r.passed()));
    daemon.is_audited_and_complete().await;
    assert_eq!(git(daemon.repo(), &["rev-parse", &branch]), before);
    daemon.stop().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_merge_of_the_last_work_leads_to_the_audit() {
    let model = Model::default();
    let left = Left::new(WorkStatus::Ready, 1);
    let (branch, before) = (left.branch.clone(), git(left.repo(), &["rev-parse", &left.branch]));
    let daemon = left.serve(&model, validated).await;
    model.order(Does::Propose("work"));
    daemon.is(WorkStatus::Done).await;
    daemon.is_audited_and_complete().await;
    assert_ne!(git(daemon.repo(), &["rev-parse", &branch]), before);
    daemon.stop().await;
}

/// The Bundle is `Merged`, and the daemon died before it wrote the Work.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_repair_of_the_last_work_leads_to_the_audit() {
    let left = after_the_first_write(BundleStatus::Merged);
    let daemon = left.serve(&Model::default(), |_| {}).await;
    daemon.is(WorkStatus::Done).await;
    daemon.is_audited_and_complete().await;
    daemon.stop().await;
}

// ---------- A crash between the two writes ----------

/// What the first write left behind, and why the Work is blocked for it.
fn ended_bundles() -> [(BundleStatus, &'static str); 4] {
    [
        (BundleStatus::Rejected, "Rejected: wrong approach"),
        (
            BundleStatus::IntegrationFailed,
            "the validation command `true` exited 1",
        ),
        (BundleStatus::Superseded, "the check gave no verdict"),
        (BundleStatus::Merged, ""),
    ]
}

fn after_the_first_write(status: BundleStatus) -> Left {
    let mut left = Left::new(WorkStatus::InReview, 1).with_bundle(status);
    match status {
        BundleStatus::Rejected => left.bundles[0].verification = "Rejected: wrong approach".to_string(),
        BundleStatus::IntegrationFailed => left = left.with_validation(1),
        BundleStatus::Superseded => {
            left.bundles[0].failure_reason = Some(FailureReason::Other("the check gave no verdict".to_string()));
            left.bundles[0].failure_cause = Some(FailureCause::environment("make"));
        }
        _ => drop(left.merge()),
    }
    left
}

fn check_repaired(work: &Work, status: BundleStatus, cause: &str) {
    if status == BundleStatus::Merged {
        assert_eq!(work.status, WorkStatus::Done);
        assert!(work.failed_attempts.is_empty());
        return;
    }
    let from_the_records = match status {
        BundleStatus::Rejected => FailureCause::Rejected,
        BundleStatus::IntegrationFailed => FailureCause::IntegrationFailed {
            kind: Some("validation-failed".to_string()),
            validated: Some(true),
        },
        _ => FailureCause::environment("make"),
    };
    assert_eq!(work.blocked_cause, Some(from_the_records.clone()), "{status}");
    let [entry] = work.failed_attempts.as_slice() else {
        panic!("{:?}", work.failed_attempts);
    };
    assert_eq!((entry.attempt, &entry.cause), (1, &from_the_records));
    assert!(entry.bundle_id.is_some());
    assert_eq!(work.status, WorkStatus::Blocked, "{status}");
    let reason = work.blocked_reason.as_deref().unwrap();
    assert!(reason.contains(cause), "{status}: {reason}");
    let rejected = work.failure_reason == Some(FailureReason::ReviewerRejection);
    assert_eq!(rejected, status == BundleStatus::Rejected);
}

/// The repair is done before the daemon serves anyone, and the second start
/// writes nothing.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_crash_after_the_first_write_is_repaired_at_the_start_once() {
    for (status, cause) in ended_bundles() {
        let left = after_the_first_write(status);
        left.save().await;
        // Without a Director, only the start can repair it.
        let model = Model::default();
        let mut plan = left.plan.clone();
        let store = Store::open(left.repo()).await.unwrap();
        let before = plan.updated_at;
        plan.stall("for this test".to_string(), Role::Director).unwrap();
        store
            .plans()
            .update(plan, before, Role::Director, domain::TargetKind::Normal)
            .await
            .unwrap();
        store.close().await.unwrap();

        let first = Daemon::start(left.dir, &model, &left.work.id, |_| {}).await;
        let repaired = first.work().await;
        check_repaired(&repaired, status, cause);
        let snapshot = first.ctx.snapshot.lock().unwrap().clone();
        assert_eq!(snapshot.works_blocked + snapshot.works_completed, 1, "{status}");
        let dir = first.stop().await;

        let second = Daemon::start(dir, &model, &left.work.id, |_| {}).await;
        let again = second.work().await;
        assert_eq!((again.status, again.updated_at), (repaired.status, repaired.updated_at));
        assert_eq!(again.attempt_count, 1);
        second.stop().await;
    }
}

/// The same while the daemon runs, for a write that failed without a crash. The
/// Work that is repaired is a second one, so that the Plan stays open.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_sweep_of_the_director_repairs_it_too_once() {
    for (status, cause) in ended_bundles() {
        let model = Model::default();
        let mut daemon = Left::new(WorkStatus::Blocked, 1).serve(&model, |_| {}).await;
        let Left {
            mut work,
            mut bundles,
            runs,
            ..
        } = after_the_first_write(status);
        work.parent_id = daemon.work().await.parent_id;
        for run in runs {
            daemon.ctx.store.check_runs().create(run).await.unwrap();
        }
        let bundle = bundles.remove(0);
        daemon.ctx.store.bundles().create(bundle).await.unwrap();
        daemon.ctx.store.works().create(work.clone()).await.unwrap();
        daemon.work_id = work.id;

        wait_until("the Work is repaired", async || {
            matches!(daemon.work().await.status, WorkStatus::Blocked | WorkStatus::Done)
        })
        .await;
        let repaired = daemon.work().await;
        check_repaired(&repaired, status, cause);
        daemon.passes(3).await;
        assert_eq!(daemon.work().await.updated_at, repaired.updated_at, "{status}");
        daemon.stop().await;
    }
}

/// `loopr work override <id> --status blocked` has ended the Bundle, and the daemon
/// was killed before it could write the Work. Neither the start nor the Director's
/// sweep may start the Work again, now or after one more restart.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_abort_that_a_kill_cut_in_two_is_still_an_abort_after_two_restarts() {
    let model = Model::default();
    let mut left = Left::new(WorkStatus::InProgress, 1).with_bundle(BundleStatus::Superseded);
    left.bundles[0].failure_reason = Some(FailureReason::Other("operator abort".to_string()));
    left.bundles[0].failure_cause = Some(FailureCause::OperatorAbort);
    let work_id = left.work.id.clone();
    left.save().await;
    let mut dir = left.dir;
    let mut written = None;
    for _ in 0..2 {
        let daemon = Daemon::start(dir, &model, &work_id, sweep_at_once).await;
        daemon.passes(3).await;
        let work = daemon.work().await;
        assert_eq!((work.status, work.attempt_count), (WorkStatus::Blocked, 1));
        assert_eq!(work.blocked_cause, Some(FailureCause::OperatorAbort));
        assert!(work.failed_attempts.is_empty(), "{:?}", work.failed_attempts);
        assert_eq!(*written.get_or_insert(work.updated_at), work.updated_at);
        dir = daemon.stop().await;
    }
    assert!(model.worktrees().is_empty(), "the Work ran again");
}

// ---------- The open Bundles of an attempt that failed ----------

/// Row 1 of the table: not landed. The target has uncommitted changes, so the
/// integration fails. Then the Work is retried and the target is clean again.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_bundle_that_has_not_landed_is_superseded_and_never_merged() {
    let model = Model::default();
    let left = Left::new(WorkStatus::InReview, 1).with_bundle(BundleStatus::Accepted);
    left.make_dirty();
    let branch = left.branch.clone();
    let daemon = left.serve(&model, |_| {}).await;
    let blocked = daemon.is(WorkStatus::Blocked).await;
    let reason = blocked.blocked_reason.unwrap();
    assert!(reason.contains("working tree is dirty"), "{reason}");
    // Settled first: whoever sees the Work blocked finds no open Bundle.
    let settled = daemon.bundles().await.remove(0);
    assert_eq!(settled.status, BundleStatus::Superseded);
    // For the repair, when the daemon dies before the Work is written.
    assert_eq!(settled.failure_cause, blocked.blocked_cause);
    assert!(settled.failure_cause.is_some());
    match settled.failure_reason {
        Some(FailureReason::Other(reason)) => assert!(reason.contains("working tree is dirty"), "{reason}"),
        other => panic!("{other:?}"),
    }
    let dir = daemon.stop().await;

    // Now with a sweep that brings back everything that is stuck.
    let daemon = Daemon::start(dir, &model, &settled.work_id, sweep_at_once).await;
    let before = git(daemon.repo(), &["rev-parse", &branch]);
    daemon.override_work("ready").await;
    wait_until("attempt 2 asks the model", async || model.worktrees().len() == 1).await;
    daemon.make_clean();
    daemon.passes(3).await;
    let running = daemon.work().await;
    assert_eq!((running.status, running.attempt_count), (WorkStatus::InProgress, 2));
    assert_eq!(git(daemon.repo(), &["rev-parse", &branch]), before);

    model.order(Does::Propose("second"));
    daemon.is(WorkStatus::Done).await;
    let statuses: Vec<_> = daemon.bundles().await.iter().map(|b| b.status).collect();
    assert_eq!(statuses, [BundleStatus::Superseded, BundleStatus::Merged]);
    daemon.stop().await;
}

/// Row 2: landed, and the validation was green. The target is dirty again, so
/// the integrator cannot finish it itself.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_green_bundle_that_has_landed_is_adopted() {
    let left = Left::new(WorkStatus::InReview, 1)
        .with_bundle(BundleStatus::Integrating)
        .with_validation(0);
    let merge = left.merge();
    left.make_dirty();
    let daemon = left.serve(&Model::default(), validated).await;
    daemon.is(WorkStatus::Done).await;
    assert_eq!(daemon.bundles().await[0].status, BundleStatus::Merged);
    let plan = daemon.plan().await;
    let ticks = daemon.ctx.store.ticks().list_by_plan_id(&plan.id).await.unwrap();
    assert_eq!(ticks.len(), 1);
    assert_eq!(ticks[0].merge_commits, [merge]);
    daemon.is_audited_and_complete().await;
    daemon.stop().await;
}

/// Row 3: landed, and the validation was red or has no result. When the target
/// is clean, a revival validates the merge again.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_landed_bundle_that_is_red_or_unknown_stalls_the_plan() {
    for (exit_code, problem) in [(Some(1), "failed"), (None, "has no result")] {
        let mut left = Left::new(WorkStatus::InReview, 1).with_bundle(BundleStatus::Integrating);
        if let Some(exit_code) = exit_code {
            left = left.with_validation(exit_code);
        }
        let merge = left.merge();
        left.make_dirty();
        let daemon = left
            .serve(&Model::default(), |config| {
                validated(config);
                sweep_at_once(config);
            })
            .await;
        wait_until("the Plan is stalled", async || {
            daemon.plan().await.status == PlanStatus::Stalled
        })
        .await;
        let reason = daemon.plan().await.stalled_reason.unwrap();
        assert!(reason.contains(&merge), "{reason}");
        assert!(reason.contains(&format!("its validation `true` {problem}")), "{reason}");
        assert_eq!(daemon.work().await.status, WorkStatus::InReview);
        assert_eq!(daemon.bundles().await[0].status, BundleStatus::Integrating);

        daemon.make_clean();
        let params = json!({"plan_id": daemon.plan().await.id.to_string(), "target_status": "active"});
        let resp = daemon.ask(MethodName::PlanOverride, params).await;
        assert!(resp.error.is_none(), "{:?}", resp.error);
        daemon.is(WorkStatus::Done).await;
        daemon.stop().await;
    }
}

/// The daemon went away after a green validation and before the Bundle was
/// `Merged`. The next start validates the merge again, and this time the command
/// cannot finish. The old result says nothing about that.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_validation_that_could_not_run_outweighs_an_older_green_one() {
    let left = Left::new(WorkStatus::InReview, 1)
        .with_bundle(BundleStatus::Integrating)
        .with_run_of("sleep 60", 0);
    let merge = left.merge();
    let daemon = left
        .serve(&Model::default(), |config| {
            config.integrator.validation_commands = vec!["sleep 60".to_string()];
            config.integrator.validation_timeout_secs = 1;
        })
        .await;
    wait_until("the integration has ended", async || {
        daemon.plan().await.status != PlanStatus::Active
    })
    .await;
    let plan = daemon.plan().await;
    assert_eq!(plan.status, PlanStatus::Stalled);
    let reason = plan.stalled_reason.unwrap();
    assert!(reason.contains(&merge), "{reason}");
    assert!(reason.contains("its validation `sleep 60` has no result"), "{reason}");
    assert_eq!(daemon.work().await.status, WorkStatus::InReview);
    assert_eq!(daemon.bundles().await[0].status, BundleStatus::Integrating);
    daemon.stop().await;
}

/// The operator gave the Work up while its merge landed. The Plan stalls over it
/// once, and not again after the revival.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_landed_bundle_of_a_work_that_was_given_up_stalls_the_plan_once() {
    let left = Left::new(WorkStatus::Abandoned, 1).with_bundle(BundleStatus::Integrating);
    let merge = left.merge();
    // The Plan needs a Work that is open.
    let mut open = Work::new(left.plan.id.clone(), "Another one".to_string());
    (open.status, open.attempt_count) = (WorkStatus::Blocked, 1);
    left.save().await;
    let store = Store::open(left.repo()).await.unwrap();
    store.works().create(open).await.unwrap();
    store.close().await.unwrap();
    let daemon = Daemon::start(left.dir, &Model::default(), &left.work.id, sweep_at_once).await;
    wait_until("the Bundle is settled", async || {
        daemon.bundles().await[0].status == BundleStatus::Superseded
    })
    .await;
    let plan = daemon.plan().await;
    assert_eq!(plan.status, PlanStatus::Stalled);
    let reason = plan.stalled_reason.unwrap();
    assert!(
        reason.contains(&merge) && reason.contains("the attempt that made it is over"),
        "{reason}"
    );

    let params = json!({"plan_id": plan.id.to_string(), "target_status": "active"});
    assert!(daemon.ask(MethodName::PlanOverride, params).await.error.is_none());
    daemon.passes(3).await;
    assert_eq!(daemon.plan().await.status, PlanStatus::Active);
    daemon.stop().await;
}

/// Row 4: without the Plan's branch it cannot be told. Nothing changes until the
/// branch is back, and then the next sweep finishes it.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_bundle_of_which_it_cannot_be_told_waits_for_the_next_sweep() {
    let left = Left::new(WorkStatus::InReview, 1).with_bundle(BundleStatus::Integrating);
    left.merge();
    let branch = left.branch.clone();
    git(left.repo(), &["branch", "-m", &branch, "elsewhere"]);
    let daemon = left.serve(&Model::default(), sweep_at_once).await;
    let tries = || {
        let trace = std::fs::read_to_string(test_trace_path(daemon.repo())).unwrap_or_default();
        trace.matches(r#""stage":"integrate""#).count()
    };
    // Two lines for each try.
    wait_until("the sweep has tried again", async || tries() >= 6).await;
    assert_eq!(daemon.work().await.status, WorkStatus::InReview);
    assert_eq!(daemon.bundles().await[0].status, BundleStatus::Integrating);
    assert_eq!(daemon.plan().await.status, PlanStatus::Active);

    git(daemon.repo(), &["branch", "-m", "elsewhere", &branch]);
    daemon.is(WorkStatus::Done).await;
    daemon.stop().await;
}

/// Bundles of attempt 1 that are open while attempt 2 runs, as an older loopr
/// left them. The Reviewer and the integrator refuse them.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_old_bundle_does_not_touch_the_running_attempt() {
    let model = Model::default();
    let left = Left::new(WorkStatus::Ready, 2);
    let branch = left.branch.clone();
    let old: Vec<Bundle> = [BundleStatus::Accepted, BundleStatus::Triaged, BundleStatus::Reviewed]
        .into_iter()
        .map(|status| {
            let mut bundle = Bundle::new(left.work.id.clone(), format!("loopr/wk-{}-1", left.work.id), Vec::new());
            bundle.head_commit = Some(git(left.repo(), &["rev-parse", "main"]));
            bundle.status = status;
            bundle
        })
        .collect();
    let daemon = left.serve(&model, sweep_at_once).await;
    wait_until("attempt 2 asks the model", async || model.worktrees().len() == 1).await;
    let before = git(daemon.repo(), &["rev-parse", &branch]);
    for bundle in &old {
        daemon.ctx.store.bundles().create(bundle.clone()).await.unwrap();
    }
    // The Director's sweep and its model never accept this one: no Review.
    DaemonSpawner(Arc::clone(&daemon.ctx)).accept_bundle(old[2].id.clone());

    wait_until("the old Bundles are superseded", async || {
        let bundles = daemon.bundles().await;
        bundles.iter().all(|b| b.status == BundleStatus::Superseded)
    })
    .await;
    let running = daemon.work().await;
    assert_eq!((running.status, running.attempt_count), (WorkStatus::InProgress, 2));
    assert_eq!(git(daemon.repo(), &["rev-parse", &branch]), before);
    model.order(Does::Propose("second"));
    daemon.is(WorkStatus::Done).await;
    daemon.stop().await;
}

/// The Implementer had saved its Bundle when the attempt ended: the operator
/// stopped it, or it went away without a word.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_attempt_that_is_stopped_settles_the_bundle_it_had_saved() {
    for by_operator in [true, false] {
        let mut daemon = Left::new(WorkStatus::Blocked, 1).serve(&Model::default(), |_| {}).await;
        let Left { mut work, bundles, .. } = Left::new(WorkStatus::InProgress, 1).with_bundle(BundleStatus::Proposed);
        work.parent_id = daemon.work().await.parent_id;
        work.implementer_run = Some("pc-before".to_string());
        daemon.work_id = work.id.clone();
        daemon.ctx.store.bundles().create(bundles[0].clone()).await.unwrap();
        daemon.ctx.store.works().create(work).await.unwrap();
        if by_operator {
            daemon.override_work("blocked").await;
            let work = daemon.work().await;
            assert_eq!(work.failure_reason, Some(FailureReason::OperatorAbort));
            assert_eq!(work.blocked_cause, Some(FailureCause::OperatorAbort));
            assert!(work.blocked_reason.unwrap().contains("operator abort"));
            assert!(work.failed_attempts.is_empty(), "it says nothing about the attempt");
        } else {
            let spawner = DaemonSpawner(Arc::clone(&daemon.ctx));
            spawner.recover_in_progress_work(daemon.work_id.clone(), "it is gone".to_string());
            wait_until("the Work goes on", async || daemon.work().await.attempt_count == 2).await;
            let work = daemon.work().await;
            assert_eq!(work.failed_attempts.len(), 1, "it used up an attempt");
            let entry = &work.failed_attempts[0];
            assert_eq!((entry.attempt, &entry.cause), (1, &FailureCause::Interrupted));
            assert!(entry.reason.contains("it is gone"), "{}", entry.reason);
            assert_eq!(entry.bundle_id.as_ref(), Some(&bundles[0].id));
            assert_eq!(entry.implementer_run.as_deref(), Some("pc-before"));
            assert_eq!(entry.changed_files, domain::ChangedFiles::Unknown);
        }
        assert_eq!(daemon.bundles().await[0].status, BundleStatus::Superseded);
        daemon.stop().await;
    }
}

/// The Reviewer could not save its first write and went away. No other Reviewer
/// is there, so the sweep has to start one.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_orphaned_proposed_bundle_is_reviewed() {
    let mut left = Left::new(WorkStatus::InReview, 1).with_bundle(BundleStatus::Proposed);
    // Saved below: the start of the daemon would order the review itself.
    let bundle = left.bundles.remove(0);
    let daemon = left.serve(&Model::default(), sweep_at_once).await;
    daemon.ctx.store.bundles().create(bundle).await.unwrap();
    // It gets its review. This Bundle has no run to show, so it is a rejection.
    let work = daemon.is(WorkStatus::Blocked).await;
    assert_eq!(work.failure_reason, Some(FailureReason::ReviewerRejection));
    assert_eq!(daemon.bundles().await[0].status, BundleStatus::Rejected);
    daemon.stop().await;
}

/// The first try merges and cannot save its validation run. A second try with
/// the Bundle as it was before would find it stale for ever.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_integrator_tries_again_with_the_bundle_as_it_is_now() {
    let mut left = Left::new(WorkStatus::InReview, 1).with_bundle(BundleStatus::Accepted);
    // Saved below: the start of the daemon would integrate it at once.
    let bundle = left.bundles.remove(0);
    let daemon = left.serve(&Model::default(), validated).await;
    let runs = daemon.repo().join(".loopr/taskstore/checkruns.jsonl");
    let _ = std::fs::remove_file(&runs);
    std::fs::create_dir(&runs).unwrap();
    daemon.ctx.store.bundles().create(bundle.clone()).await.unwrap();
    DaemonSpawner(Arc::clone(&daemon.ctx)).spawn_integrator(bundle.id);
    let trace = test_trace_path(daemon.repo());
    wait_until("the first try has failed", async || {
        let trace = std::fs::read_to_string(&trace).unwrap_or_default();
        trace.contains(r#""outcome":"error""#)
    })
    .await;
    assert_eq!(daemon.bundles().await[0].status, BundleStatus::Integrating);
    std::fs::remove_dir(&runs).unwrap();
    daemon.is(WorkStatus::Done).await;
    daemon.stop().await;
}

// ---------- Where a Work starts ----------

/// `main` is checked out, and the merged Work is only on the Plan's branch.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_work_starts_from_the_branch_of_its_plan() {
    for old_plan in [false, true] {
        let model = Model::default();
        let mut left = Left::new(WorkStatus::Ready, 1);
        let tip = commit_on(left.repo(), &left.branch, "merged-before.txt");
        if old_plan {
            left.plan.branch = None;
        }
        assert_eq!(git(left.repo(), &["branch", "--show-current"]), "main");
        let daemon = left.serve(&model, |_| {}).await;
        wait_until("the attempt asks the model", async || model.worktrees().len() == 1).await;
        assert!(model.worktrees()[0].join("merged-before.txt").exists());
        model.order(Does::Propose("on top of it"));
        daemon.is(WorkStatus::Done).await;
        assert_eq!(daemon.bundles().await[0].base_commit.as_deref(), Some(tip.as_str()));
        daemon.stop().await;
    }
}

/// A `post-checkout` hook that waits inside `git worktree add`, for at most two
/// seconds.
struct Hook {
    path: PathBuf,
    inside: PathBuf,
    go_on: PathBuf,
}

impl Hook {
    fn of(left: &Left) -> Self {
        let path = left.repo().join(".git/hooks/post-checkout");
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        let signals = left.repo().join(".loopr");
        std::fs::create_dir_all(&signals).unwrap();
        let (inside, go_on) = (signals.join("inside"), signals.join("go-on"));
        Self { path, inside, go_on }
    }

    fn install(&self) {
        use std::os::unix::fs::PermissionsExt;

        let script = format!(
            "#!/bin/sh\ntouch '{}'\ni=0\nwhile [ ! -e '{}' ] && [ $i -lt 200 ]; do sleep 0.01; i=$((i+1)); done\n",
            self.inside.display(),
            self.go_on.display()
        );
        std::fs::write(&self.path, script).unwrap();
        std::fs::set_permissions(&self.path, std::fs::Permissions::from_mode(0o755)).unwrap();
    }

    async fn is_reached(&self) {
        wait_until("git makes the worktree", async || self.inside.exists()).await;
    }

    fn release(&self) {
        std::fs::write(&self.go_on, "").unwrap();
    }
}

/// The lock is held from reading the branch until the worktree exists, and not
/// while the model is asked.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_start_of_a_work_holds_the_git_lock_until_the_worktree_exists() {
    let model = Model::default();
    let left = Left::new(WorkStatus::Blocked, 0);
    let branch = left.branch.clone();
    let hook = Hook::of(&left);
    let daemon = left.serve(&model, |_| {}).await;
    let git_lock = Arc::clone(&daemon.ctx.git_lock);

    let integrating = git_lock.lock().await;
    daemon.override_work("ready").await;
    daemon.is(WorkStatus::InProgress).await;
    // Time for an attempt that does not wait to read the branch.
    tokio::time::sleep(Duration::from_millis(100)).await;
    commit_on(daemon.repo(), &branch, "merged-meanwhile.txt");
    hook.install();
    drop(integrating);

    hook.is_reached().await;
    assert!(git_lock.try_lock().is_err(), "a merge could come in between");
    hook.release();
    wait_until("the attempt asks the model", async || model.worktrees().len() == 1).await;
    assert!(git_lock.try_lock().is_ok(), "held across a model call");
    assert!(model.worktrees()[0].join("merged-meanwhile.txt").exists());
    model.order(Does::Fail);
    daemon.is(WorkStatus::Blocked).await;
    daemon.stop().await;
}

/// An abort ends the task that waits for the worktree, and not git itself.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_abort_while_the_worktree_is_made_does_not_free_the_git_lock() {
    let left = Left::new(WorkStatus::Blocked, 0);
    let hook = Hook::of(&left);
    let daemon = left.serve(&Model::default(), |_| {}).await;
    hook.install();
    daemon.override_work("ready").await;
    hook.is_reached().await;

    daemon.override_work("blocked").await;
    wait_until("the task is gone", async || {
        let mut tasks = daemon.ctx.implementer_tasks.lock().await;
        while tasks.try_join_next().is_some() {}
        tasks.is_empty()
    })
    .await;
    assert!(
        daemon.ctx.git_lock.try_lock().is_err(),
        "git still writes, and a merge could start"
    );
    hook.release();
    wait_until("git has ended", async || daemon.ctx.git_lock.try_lock().is_ok()).await;
    daemon.stop().await;
}

// ---------- One number for an attempt ----------

/// Attempt 1 gets no worktree, attempt 2 ends without a Bundle, attempt 3
/// proposes one.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_worktree_that_cannot_be_created_does_not_shift_the_numbers() {
    let model = Model::default();
    let left = Left::new(WorkStatus::Blocked, 0);
    let in_the_way = left.repo().join(".loopr/worktrees");
    std::fs::create_dir_all(in_the_way.parent().unwrap()).unwrap();
    std::fs::write(&in_the_way, "a file").unwrap();
    let daemon = left.serve(&model, |_| {}).await;
    let branch = |attempt: u32| format!("loopr/wk-{}-{attempt}", daemon.work_id);
    let ended = async |attempt: u32| {
        wait_until("the attempt has ended", async || {
            let work = daemon.work().await;
            work.attempt_count == attempt && !matches!(work.status, WorkStatus::Ready | WorkStatus::InProgress)
        })
        .await;
        daemon.work().await
    };

    daemon.override_work("ready").await;
    let first = ended(1).await;
    assert!(
        first
            .blocked_reason
            .unwrap()
            .contains("the worktree could not be created")
    );
    std::fs::remove_file(&in_the_way).unwrap();

    model.order(Does::Fail);
    daemon.override_work("ready").await;
    let second = ended(2).await;
    assert_eq!(second.unfinished_attempt.unwrap().branch_name, branch(2));

    model.order(Does::Propose("third"));
    daemon.override_work("ready").await;
    ended(3).await;
    daemon.is(WorkStatus::Done).await;
    let bundles = daemon.bundles().await;
    assert_eq!(bundles.len(), 1);
    assert_eq!(bundles[0].branch_name, branch(3));

    let entries = daemon.work().await.failed_attempts;
    let ended: Vec<_> = entries.iter().map(|e| (e.attempt, e.cause.clone())).collect();
    assert_eq!(ended, [(1, FailureCause::GitError), (2, FailureCause::LlmError)]);

    let trace = std::fs::read_to_string(test_trace_path(daemon.repo())).unwrap();
    let lines: Vec<Value> = trace.lines().map(|l| serde_json::from_str(l).unwrap()).collect();
    let inputs = |stage: &str| -> Vec<u64> {
        let of_stage = |l: &&Value| l["data"]["stage"] == stage && l["data"]["event"] == "input";
        lines
            .iter()
            .filter(of_stage)
            .map(|l| l["attempt"].as_u64().unwrap())
            .collect()
    };
    assert_eq!(inputs("implement"), [1, 2, 3]);
    assert_eq!((inputs("review"), inputs("integrate")), (vec![3], vec![3]));
    daemon.stop().await;
}

// ---------- The branch of a new Plan ----------

/// The integrator leaves the target on the branch of its Plan.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_new_plan_keeps_its_branch_and_does_not_start_on_another_plan() {
    for own_branch in [true, false] {
        let left = Left::new(WorkStatus::Blocked, 1);
        let other = left.branch.clone();
        let daemon = left
            .serve(&Model::default(), |config| {
                config.integrator.integration_branch = own_branch
            })
            .await;
        let create = async || daemon.ask(MethodName::PlanCreate, json!({"goal": "- the next"})).await;

        git(daemon.repo(), &["checkout", "-q", &other]);
        let refused = create().await.error.expect("refused").to_string();
        assert!(
            refused.contains(&other) && refused.contains("git checkout main"),
            "{refused}"
        );
        assert_eq!(daemon.ctx.store.plans().list().await.unwrap().len(), 1);
        let branches = git(daemon.repo(), &["branch", "--list", "loopr/plan-*"]);
        assert_eq!(branches.lines().count(), 1, "{branches}");

        git(daemon.repo(), &["checkout", "-q", "main"]);
        let created: PlanCreateResult = serde_json::from_value(create().await.result.unwrap()).unwrap();
        let plan = daemon.ctx.store.plans().get(&created.plan.id).await.unwrap();
        let main = git(daemon.repo(), &["rev-parse", "main"]);
        let branch = if own_branch { domain::own_plan_branch(&plan.id) } else { "main".to_string() };
        assert_eq!(plan.branch.as_deref(), Some(branch.as_str()));
        assert_eq!(plan.base_commit.as_deref(), Some(main.as_str()));
        assert_eq!(git(daemon.repo(), &["rev-parse", &branch]), main);
        daemon.stop().await;
    }
}

/// Without a branch of its own, a Plan needs one that it can merge into.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_plan_without_any_branch_is_refused() {
    let left = Left::new(WorkStatus::Blocked, 1);
    git(left.repo(), &["checkout", "-q", "--detach"]);
    let daemon = left
        .serve(&Model::default(), |config| config.integrator.integration_branch = false)
        .await;
    let resp = daemon.ask(MethodName::PlanCreate, json!({"goal": "- the next"})).await;
    let refused = resp.error.expect("refused").to_string();
    assert!(refused.contains("no branch checked out"), "{refused}");
    daemon.stop().await;
}
