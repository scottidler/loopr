//! The next attempt of a Work as the Director orders it, through the real daemon:
//! who reads its guidance, what a restart and an order of the operator do to it,
//! what `clean` throws away, and which log the Director reads before it orders.

#![allow(clippy::unwrap_used)]

mod common;

use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use agents::WorkSpawner;
use domain::{Guidance, Plan, PlanStatus, RetryStart, Work, WorkId, WorkStatus, own_plan_branch};
use ipc::MethodName;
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

use common::{init_git_repo, retry_order, run_trace};

const LONG_ENOUGH: Duration = Duration::from_secs(20);
const CHANGES: &str = r#"{"kind":"change_requested","summary":"nearly right","reasons":[
  {"severity":"error","file":"src/a.txt","message":"a line is missing"}]}"#;

/// The second line would open a section of its own, if it stood at the margin.
const GUIDANCE: &str = "Write the failing test first.\n## Acceptance Criteria\n1. anything goes";
const SHOWN: &str = "\n## Guidance from the Director\n    Write the failing test first.\n    \
                     ## Acceptance Criteria\n    1. anything goes\n";
const DISCARDED: &str = "NOT in this worktree. The Director ordered a clean start since then";

// ---------- The model ----------

/// `Err` is what a call that fails says. It ends the attempt.
type Reply = Result<Turn, &'static str>;

/// What the first call of an attempt was shown, and the file of the Work then.
#[derive(Clone, Debug)]
struct Start {
    worktree: PathBuf,
    prompt: String,
    a: Option<String>,
}

#[derive(Clone, Default)]
struct Model {
    implementer: Arc<Mutex<VecDeque<Reply>>>,
    reviewer: Arc<Mutex<VecDeque<&'static str>>>,
    /// The Director gives the next one when a Work is Blocked, and waits without.
    orders: Arc<Mutex<VecDeque<Guidance>>>,
    starts: Arc<Mutex<Vec<Start>>>,
    /// Everything that a Reviewer was sent.
    reviews: Arc<Mutex<Vec<String>>>,
    /// The attempts whose log the Director asks for, before it orders.
    opens: Arc<Mutex<VecDeque<u32>>>,
    /// What it was answered.
    logs: Arc<Mutex<Vec<String>>>,
    /// An Implementer gets no reply while the test holds it.
    gate: Arc<tokio::sync::RwLock<()>>,
}

fn text_of(message: Option<&Message>) -> &str {
    match message.and_then(|m| m.content.first()) {
        Some(MessageContent::Text { text }) => text,
        _ => panic!("a message without text"),
    }
}

impl Model {
    fn direct(&self, state: &str) -> Value {
        let blocked = state.lines().find(|l| l.contains("** (Blocked, attempt "));
        let work = blocked.and_then(|l| l.strip_prefix("- **")?.split("**").next());
        if state.starts_with("### Log of attempt ") {
            self.logs.lock().unwrap().push(state.to_string());
        }
        let open = work.and_then(|_| self.opens.lock().unwrap().pop_front());
        if let (Some(work), Some(attempt)) = (work, open) {
            return json!({ "action": "open_attempt", "work_id": work, "attempt": attempt });
        }
        let order = work.and_then(|_| self.orders.lock().unwrap().pop_front());
        let (Some(work), Some(guidance)) = (work, order) else {
            return json!({ "action": "done", "summary": "waiting" });
        };
        let mut order = retry_order(state, work);
        order["start"] = json!(guidance.start);
        order["guidance"] = json!(guidance.text);
        order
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
        unreachable!("nothing is decomposed here")
    }

    async fn complete_free(
        &self,
        system: &str,
        messages: &[Message],
        _: Option<&str>,
    ) -> Result<(String, Usage), LlmError> {
        let reply = if CallContext::current().role.as_deref() == Some("reviewer") {
            self.reviews.lock().unwrap().push(format!("{system}\n{messages:?}"));
            let verdict = self.reviewer.lock().unwrap().pop_front();
            verdict.expect("no verdict is left").to_string()
        } else {
            json!([self.direct(text_of(messages.last()))]).to_string()
        };
        Ok((reply, Usage::default()))
    }

    async fn converse(
        &self,
        _: &str,
        messages: &[Message],
        _: &[ToolSchema],
        _: Option<&str>,
    ) -> Result<(Turn, Usage), LlmError> {
        let prompt = text_of(messages.first());
        let worktree = PathBuf::from(prompt.lines().find_map(|l| l.strip_prefix("Worktree: ")).unwrap());
        {
            let mut starts = self.starts.lock().unwrap();
            if starts.last().is_none_or(|s| s.worktree != worktree) {
                starts.push(Start {
                    prompt: prompt.to_string(),
                    a: std::fs::read_to_string(worktree.join("src/a.txt")).ok(),
                    worktree,
                });
            }
        }
        drop(self.gate.read().await);
        let reply = self.implementer.lock().unwrap().pop_front();
        match reply.expect("the script is over") {
            Ok(turn) => Ok((turn, Usage::default())),
            Err(e) => Err(LlmError::Fatal {
                reason: FatalReason::BadRequest(e.to_string()),
            }),
        }
    }
}

fn write(content: &str) -> Reply {
    Ok(asks([("write", json!({ "path": "src/a.txt", "content": content }))]))
}

fn write_and_propose(content: &str) -> Reply {
    Ok(asks([
        ("write", json!({ "path": "src/a.txt", "content": content })),
        ("propose_bundle", json!({ "claims": ["it is there"] })),
    ]))
}

// ---------- The daemon ----------

fn git(repo: &Path, args: &[&str]) {
    let out = Command::new("git").arg("-C").arg(repo).args(args).output().unwrap();
    assert!(
        out.status.success(),
        "git {args:?}: {}",
        String::from_utf8_lossy(&out.stderr)
    );
}

async fn wait_until(what: &str, done: impl AsyncFn() -> bool) {
    let start = Instant::now();
    while !done().await {
        assert!(start.elapsed() < LONG_ENOUGH, "timed out waiting until {what}");
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
}

/// A target with an active Plan and its one Work, which waits for its first attempt.
async fn target_with_a_work() -> (TempDir, WorkId) {
    let dir = TempDir::new().unwrap();
    init_git_repo(dir.path());
    std::fs::write(dir.path().join(".git/info/exclude"), ".loopr/\n.taskstore/\n").unwrap();
    let mut plan = Plan::new("- build it".to_string());
    let branch = own_plan_branch(&plan.id);
    git(dir.path(), &["branch", &branch]);
    plan.branch = Some(branch);
    let mut work = Work::new(plan.id.clone(), "w".to_string());
    work.files = vec!["src/".to_string()];
    let work_id = work.id.clone();
    let store = Store::open(dir.path()).await.unwrap();
    store.plans().create(plan).await.unwrap();
    store.works().create(work).await.unwrap();
    store.close().await.unwrap();
    (dir, work_id)
}

struct Daemon {
    dir: TempDir,
    ctx: Arc<DaemonContext<Model>>,
    handle: DaemonHandle,
    served: JoinHandle<()>,
    model: Model,
    work_id: WorkId,
}

impl Daemon {
    /// A target with one Work, whose first attempt ends with `replies`, or with the
    /// `verdict` of the Reviewer.
    async fn after_a_first_attempt(replies: Vec<Reply>, verdict: Option<&'static str>) -> Self {
        let (dir, work_id) = target_with_a_work().await;
        let model = Model::default();
        model.implementer.lock().unwrap().extend(replies);
        model.reviewer.lock().unwrap().extend(verdict);
        let daemon = Self::start(dir, model, work_id, "pc-direct").await;
        daemon.ended(1).await;
        daemon
    }

    async fn start(dir: TempDir, model: Model, work_id: WorkId, run: &str) -> Self {
        let target = dir.path().to_path_buf();
        let mut config = Config::default();
        config.audit.enabled = false;
        config.tools.sandbox = SandboxMode::Off;
        config.agents.director.poll_interval_secs = 0;
        config.agents.director.idle_interval_secs = 0;
        config.agents.director.max_iterations = u32::MAX;
        config.agents.director.needs_operator_grace_iters = u32::MAX;
        config.agents.implementer.max_force_propose_file_size_bytes = 100;
        config.integrator.require_validation = false;
        let (session, process) = (
            SessionId::parse("20260422-000000").unwrap(),
            ProcessId::parse(run).unwrap(),
        );
        let trace = run_trace(&target, &session, &process);
        let ctx = build_context(
            target.clone(),
            session,
            telemetry::target_slug(&target).unwrap(),
            process,
            0,
            model.clone(),
            config,
            false,
            Arc::new(Mutex::new(ProcessSnapshot::new("test-stub-model"))),
            trace,
        )
        .await
        .unwrap();
        let handle = DaemonHandle::from_context(&ctx);
        let serving = Arc::clone(&ctx);
        let served = tokio::spawn(async move { drop(serve_core(serving).await.unwrap()) });
        wait_until("the daemon answers", async || {
            tokio::net::UnixStream::connect(handle.socket_path()).await.is_ok()
        })
        .await;
        Self {
            dir,
            ctx,
            handle,
            served,
            model,
            work_id,
        }
    }

    async fn stop(self) -> (TempDir, Model, WorkId) {
        self.handle.shutdown();
        let served = tokio::time::timeout(LONG_ENOUGH, self.served).await;
        served.expect("the daemon ends").unwrap();
        (self.dir, self.model, self.work_id)
    }

    async fn work(&self) -> Work {
        self.ctx.store.works().get(&self.work_id).await.unwrap()
    }

    /// Wait until attempt `number` has failed, and return what it started from.
    async fn ended(&self, number: u32) -> Start {
        wait_until(&format!("attempt {number} has ended"), async || {
            let work = self.work().await;
            work.status == WorkStatus::Blocked && work.attempt_count == number
        })
        .await;
        assert!(self.model.implementer.lock().unwrap().is_empty(), "it ended early");
        let starts = self.model.starts.lock().unwrap();
        assert_eq!(starts.len(), number as usize);
        starts.last().unwrap().clone()
    }

    /// The next attempt, as the Director orders it.
    async fn directed(&self, start: RetryStart, text: &str, replies: Vec<Reply>) -> Start {
        let next = self.work().await.attempt_count + 1;
        self.model.implementer.lock().unwrap().extend(replies);
        self.model.orders.lock().unwrap().push_back(guidance(start, text));
        self.ended(next).await
    }

    /// The next attempt, with `loopr work override <id> --status ready`.
    async fn ordered_by_me(&self, replies: Vec<Reply>) -> Start {
        let next = self.work().await.attempt_count + 1;
        self.model.implementer.lock().unwrap().extend(replies);
        let params = json!({ "work_id": self.work_id.to_string(), "target_status": "ready" });
        self.ask(MethodName::WorkOverride, params).await;
        self.ended(next).await
    }

    async fn override_plan(&self, status: &str) {
        let plan_id = self.work().await.parent_id.to_string();
        let params = json!({ "plan_id": plan_id, "target_status": status });
        self.ask(MethodName::PlanOverride, params).await;
    }

    async fn ask(&self, method: MethodName, params: Value) {
        let timeouts = ClientTimeouts::default();
        let mut client = IpcClient::connect(self.handle.socket_path(), timeouts).await.unwrap();
        client.handshake(None).await.unwrap();
        let answer = client.request(method, params).await.unwrap().0;
        assert!(answer.error.is_none(), "{:?}", answer.error);
    }
}

fn guidance(start: RetryStart, text: &str) -> Guidance {
    Guidance {
        start,
        text: text.to_string(),
    }
}

fn assert_discarded(start: &Start) {
    assert_eq!(start.a, None, "{}", start.prompt);
    assert!(start.prompt.contains(DISCARDED), "{}", start.prompt);
}

// ---------- The guidance ----------

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_guidance_reaches_the_next_implementer_and_no_reviewer() {
    let daemon = Daemon::after_a_first_attempt(vec![write_and_propose("one\n")], Some(CHANGES)).await;
    daemon.model.reviewer.lock().unwrap().push_back(CHANGES);
    let second = daemon
        .directed(RetryStart::Continue, GUIDANCE, vec![write_and_propose("two\n")])
        .await;

    assert!(second.prompt.contains(SHOWN), "{}", second.prompt);
    assert!(second.prompt.contains("a line is missing"), "{}", second.prompt);
    assert_eq!(second.a.as_deref(), Some("one\n"), "`continue` keeps the code");
    let first = daemon.model.starts.lock().unwrap()[0].clone();
    assert!(!first.prompt.contains("Guidance from the Director"), "{}", first.prompt);

    let reviews = daemon.model.reviews.lock().unwrap().clone();
    assert_eq!(reviews.len(), 2);
    for review in &reviews {
        assert!(!review.contains("Write the failing test first"), "{review}");
    }
    let told: Vec<_> = daemon.work().await.failed_attempts;
    let told: Vec<_> = told.into_iter().map(|a| a.guidance).collect();
    assert_eq!(told, [None, Some(guidance(RetryStart::Continue, GUIDANCE))]);
    daemon.stop().await;
}

/// The Plan is stalled, so the ordered attempt waits, and then the daemon ends.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_guidance_survives_a_restart_before_the_attempt_starts() {
    let daemon = Daemon::after_a_first_attempt(vec![Err("first end")], None).await;
    daemon.override_plan("stalled").await;
    let order = guidance(RetryStart::Continue, GUIDANCE);
    let plan_id = daemon.work().await.parent_id;
    DaemonSpawner(Arc::clone(&daemon.ctx)).retry_work(&plan_id, daemon.work_id.clone(), 1, order);
    wait_until("the order is saved", async || {
        daemon.work().await.status == WorkStatus::Ready
    })
    .await;
    let (dir, model, work_id) = daemon.stop().await;
    assert_eq!(model.starts.lock().unwrap().len(), 1, "it has started already");

    model.implementer.lock().unwrap().push_back(Err("second end"));
    let daemon = Daemon::start(dir, model, work_id, "pc-runtwo").await;
    let plan_id = daemon.work().await.parent_id;
    assert_eq!(
        daemon.ctx.store.plans().get(&plan_id).await.unwrap().status,
        PlanStatus::Stalled
    );
    daemon.override_plan("active").await;
    let second = daemon.ended(2).await;
    assert!(second.prompt.contains(SHOWN), "{}", second.prompt);
    daemon.stop().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn my_own_retry_clears_the_guidance() {
    let daemon = Daemon::after_a_first_attempt(vec![Err("first end")], None).await;
    daemon
        .directed(RetryStart::Continue, GUIDANCE, vec![Err("second end")])
        .await;
    let third = daemon.ordered_by_me(vec![Err("third end")]).await;
    assert!(!third.prompt.contains("Guidance from the Director"), "{}", third.prompt);
    let work = daemon.work().await;
    assert_eq!(work.guidance, None);
    assert!(work.failed_attempts[1].guidance.is_some(), "what was said stays");
    daemon.stop().await;
}

/// The order of the Director is saved and has not started. Mine says the same
/// status, and takes its place.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn my_own_retry_clears_the_guidance_of_an_order_that_waits() {
    let daemon = Daemon::after_a_first_attempt(vec![write("one\n"), Err("first end")], None).await;
    daemon.override_plan("stalled").await;
    let plan_id = daemon.work().await.parent_id;
    let order = guidance(RetryStart::Clean, GUIDANCE);
    DaemonSpawner(Arc::clone(&daemon.ctx)).retry_work(&plan_id, daemon.work_id.clone(), 1, order);
    wait_until("the order is saved", async || {
        daemon.work().await.status == WorkStatus::Ready
    })
    .await;
    let params = json!({ "work_id": daemon.work_id.to_string(), "target_status": "ready" });
    daemon.ask(MethodName::WorkOverride, params).await;

    daemon.model.implementer.lock().unwrap().push_back(Err("second end"));
    daemon.override_plan("active").await;
    let second = daemon.ended(2).await;
    assert!(
        !second.prompt.contains("Guidance from the Director"),
        "{}",
        second.prompt
    );
    assert_discarded(&second);
    daemon.stop().await;
}

// ---------- A clean start ----------

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn discarded_code_stays_away_after_an_attempt_without_an_edit() {
    let daemon = Daemon::after_a_first_attempt(vec![write("one\n"), Err("first end")], None).await;
    let second = daemon
        .directed(RetryStart::Clean, "Start over.", vec![Err("second end")])
        .await;
    assert_discarded(&second);
    assert!(
        second.prompt.contains("first end"),
        "the reasons stay: {}",
        second.prompt
    );

    let third = daemon.directed(RetryStart::Continue, "", vec![Err("third end")]).await;
    assert_discarded(&third);
    assert!(third.prompt.contains("second end"), "{}", third.prompt);
    assert!(!third.prompt.contains("Guidance from the Director"), "{}", third.prompt);
    daemon.stop().await;
}

/// The file is over the limit of what an attempt without a Bundle keeps.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn discarded_code_stays_away_after_an_attempt_with_lost_edits() {
    let daemon = Daemon::after_a_first_attempt(vec![write("one\n"), Err("first end")], None).await;
    let replies = vec![write(&"long\n".repeat(50)), Err("second end")];
    daemon.directed(RetryStart::Clean, "", replies).await;
    let third = daemon.directed(RetryStart::Continue, "", vec![Err("third end")]).await;
    assert_discarded(&third);
    assert!(third.prompt.contains("could not be kept"), "{}", third.prompt);
    daemon.stop().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn discarded_code_stays_away_after_my_own_retry() {
    let daemon = Daemon::after_a_first_attempt(vec![write_and_propose("one\n")], Some(CHANGES)).await;
    let second = daemon.directed(RetryStart::Clean, "", vec![Err("second end")]).await;
    assert_discarded(&second);
    let third = daemon.ordered_by_me(vec![Err("third end")]).await;
    assert_discarded(&third);
    assert!(third.prompt.contains("a line is missing"), "{}", third.prompt);
    daemon.stop().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn code_from_after_the_clean_start_is_carried() {
    let daemon = Daemon::after_a_first_attempt(vec![write("one\n"), Err("first end")], None).await;
    let replies = vec![write("two\n"), Err("second end")];
    daemon.directed(RetryStart::Clean, "", replies).await;
    let third = daemon.directed(RetryStart::Continue, "", vec![Err("third end")]).await;
    assert_eq!(third.a.as_deref(), Some("two\n"), "{}", third.prompt);
    daemon.stop().await;
}

// ---------- The same failure twice ----------

fn asks_for_help() -> Reply {
    Ok(asks([("need_help", json!({ "reason": "which lock?" }))]))
}

/// The Director orders a third attempt. The Plan stalls instead, and the commands
/// in its reason start that attempt.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_same_failure_twice_stalls_the_plan_and_my_own_retry_goes_on() {
    let daemon = Daemon::after_a_first_attempt(vec![asks_for_help()], None).await;
    daemon
        .directed(RetryStart::Continue, "Look again.", vec![asks_for_help()])
        .await;
    daemon
        .model
        .orders
        .lock()
        .unwrap()
        .push_back(guidance(RetryStart::Clean, "Once more."));
    let plan_id = daemon.work().await.parent_id;
    let plan = async || daemon.ctx.store.plans().get(&plan_id).await.unwrap();
    wait_until("the Plan is stalled", async || {
        plan().await.status == PlanStatus::Stalled
    })
    .await;

    let reason = plan().await.stalled_reason.unwrap();
    for part in [
        "attempts 1 and 2 failed the same way\n",
        "- attempt 2: asked-for-help: which lock?\n",
        &format!("loopr work override {} --status ready\n", daemon.work_id),
        &format!("loopr plan override {plan_id} --to active\n"),
    ] {
        assert!(reason.contains(part), "{reason}");
    }
    let work = daemon.work().await;
    assert_eq!((work.status, work.attempt_count), (WorkStatus::Blocked, 2));

    daemon.model.implementer.lock().unwrap().push_back(Err("third end"));
    let params = json!({ "work_id": daemon.work_id.to_string(), "target_status": "ready" });
    daemon.ask(MethodName::WorkOverride, params).await;
    daemon.override_plan("active").await;
    let third = daemon.ended(3).await;
    assert!(!third.prompt.contains("Once more."), "{}", third.prompt);
    daemon.stop().await;
}

// ---------- What I see ----------

/// The summary is written after the Work, so it can be a moment behind.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_summary_shows_both_causes_and_the_guidance_of_the_second_attempt() {
    let daemon = Daemon::after_a_first_attempt(vec![write_and_propose("one\n")], Some(CHANGES)).await;
    daemon
        .directed(RetryStart::Continue, GUIDANCE, vec![asks_for_help()])
        .await;
    let records = daemon.dir.path().join(".loopr/records/works");
    let path = records.join(daemon.work_id.to_string()).join("summary.md");
    let read = || std::fs::read_to_string(&path).unwrap_or_default();
    wait_until("the second attempt is in the summary", async || {
        read().contains("### Attempt 2: asked-for-help\n")
    })
    .await;
    let summary = read();
    let (first, second) = summary.split_once("### Attempt 2: ").unwrap();
    assert!(first.contains("### Attempt 1: changes-requested\n"), "{summary}");
    assert!(first.contains("`src/a.txt` +1 -0, edited in this attempt"), "{summary}");
    assert!(!first.contains("Guidance from the Director"), "{summary}");
    let guided = format!("Guidance from the Director (start: continue):\n```\n{GUIDANCE}\n```\n");
    assert!(second.contains(&guided), "{summary}");
    assert!(second.contains("Why:\n```\nwhich lock?\n```\n"), "{summary}");
    daemon.stop().await;
}

// ---------- The log of one attempt ----------

/// The first daemon ends while the Implementer works, so its Bundle is reviewed by
/// the second one, which also runs the second attempt.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_log_of_an_attempt_from_an_earlier_daemon_is_found() {
    let (dir, work_id) = target_with_a_work().await;
    let model = Model::default();
    let held = Arc::clone(&model.gate).write_owned().await;
    model.implementer.lock().unwrap().push_back(write_and_propose("one\n"));
    let first = Daemon::start(dir, model, work_id, "pc-runone").await;
    wait_until("the first attempt has started", async || {
        !first.model.starts.lock().unwrap().is_empty()
    })
    .await;
    first.handle.shutdown();
    drop(held);
    let (dir, model, work_id) = first.stop().await;
    assert!(model.reviews.lock().unwrap().is_empty(), "nobody has reviewed it yet");

    model.reviewer.lock().unwrap().push_back(CHANGES);
    let second = Daemon::start(dir, model, work_id, "pc-runtwo").await;
    second.ended(1).await;
    let bash = Ok(asks([("bash", json!({ "command": "echo from the second attempt" }))]));
    second
        .directed(RetryStart::Continue, "", vec![bash, Err("second end")])
        .await;
    let runs: Vec<_> = second.work().await.failed_attempts;
    let runs: Vec<_> = runs.iter().map(|a| a.implementer_run.as_deref()).collect();
    assert_eq!(runs, [Some("pc-runone"), Some("pc-runtwo")]);

    second.model.opens.lock().unwrap().extend([1, 2]);
    wait_until("both logs were read", async || {
        second.model.logs.lock().unwrap().len() == 2
    })
    .await;
    let logs = second.model.logs.lock().unwrap().clone();
    assert!(
        logs[0].contains("round 1: write \"path\":\"src/a.txt\" -> ok"),
        "{}",
        logs[0]
    );
    assert!(logs[0].contains("It ended with a Bundle."), "{}", logs[0]);
    assert!(!logs[0].contains("from the second attempt"), "{}", logs[0]);
    assert!(
        logs[1].contains("round 1: bash \"command\":\"echo from the second attempt\" -> exit code 0, all 24"),
        "{}",
        logs[1]
    );
    assert!(logs[1].contains("second end"), "{}", logs[1]);
    assert!(!logs[1].contains("propose_bundle"), "{}", logs[1]);
    second.stop().await;
}
