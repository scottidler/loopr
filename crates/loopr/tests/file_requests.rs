//! A phase asks the Director for files while its attempt runs, and a question for the
//! operator stops the Plan, also after a crash. In a real daemon, with a script for the
//! Implementer and for the Director.

#![allow(clippy::unwrap_used)]

mod common;

use std::collections::{HashMap, VecDeque};
use std::path::Path;
use std::process::Command;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use agents::WorkSpawner;
use domain::{
    AnsweredBy, AuditId, Bundle, ChangedFiles, FailureCause, FileAnswer, FileRequest, PathUse, Plan, PlanStatus, Role,
    SortedPath, Work, WorkId, WorkStatus,
};
use ipc::{MethodName, WorkAllowResult};
use llm::{
    CallContext, FatalReason, LlmClient, LlmError, Message, MessageContent, ToolCall, ToolSchema, Turn, Usage, asks,
};
use loopr::config::Config;
use loopr::daemon::context::DaemonSpawner;
use serde_json::{Value, json};
use store::Store;
use tempfile::TempDir;
use tokio::sync::Notify;

use common::audited::{Daemon, Target, wait_until};
use common::command::{Sentinel, ask, loopr};
use common::{init_git_repo, retry_order};

const DOC: &str = "# Planning Doc: A shop\n\n## Goals\n\n- It opens\n\n## Implementation Plan\n\n\
                   ### Phase 1: Build it\n- Write `src/a.txt`\n- **Success criteria:**\n  - it is there\n";
const CHANGES: &str = r#"{"kind":"change_requested","summary":"nearly right","reasons":[
  {"severity":"error","file":"src/a.txt","message":"a line is missing"}]}"#;
const QUESTION: &str = "`src/c.txt`: the non-goals name it, may it change?";

type Tool = (&'static str, Value);

enum Does {
    Ask(Vec<Tool>),
    Fail,
    Panic,
}

/// Its Reviewer always wants changes.
#[derive(Clone, Default)]
struct Models {
    implementer: Arc<Mutex<VecDeque<Does>>>,
    /// The Director's answer and its text per path.
    answers: Arc<Mutex<HashMap<String, (String, String)>>>,
    /// Questions about files that the Director was asked.
    questions: Arc<AtomicUsize>,
    /// While it is there, the Director does not answer them.
    held: Arc<Mutex<Option<Arc<Notify>>>>,
    /// The tools of the last round, and what the Reviewer read last.
    offered: Arc<Mutex<Vec<String>>>,
    reviewed: Arc<Mutex<String>>,
    /// The Director orders another attempt after the first one.
    retries: Arc<AtomicBool>,
    /// How often the Director's model has seen a Blocked Work.
    saw_a_blocked_work: Arc<AtomicUsize>,
}

impl Models {
    fn new(rounds: impl IntoIterator<Item = Does>) -> Self {
        let models = Self::default();
        models.then(rounds);
        models
    }

    fn then(&self, rounds: impl IntoIterator<Item = Does>) {
        self.implementer.lock().unwrap().extend(rounds);
    }

    /// What the Director says about each path.
    fn answering(self, answers: &[(&str, &str, &str)]) -> Self {
        let answers = answers
            .iter()
            .map(|(path, answer, text)| (path.to_string(), (answer.to_string(), text.to_string())));
        self.answers.lock().unwrap().extend(answers);
        self
    }

    /// From now on the Director answers only after the result of this is notified.
    fn hold(&self) -> Arc<Notify> {
        let release = Arc::new(Notify::new());
        *self.held.lock().unwrap() = Some(Arc::clone(&release));
        release
    }

    async fn is_asked(&self, times: usize) {
        wait_until("the Director is asked", async || {
            self.questions.load(Ordering::Relaxed) == times
        })
        .await;
    }

    /// The reply about the files of the request. Each one serves the only task.
    async fn decide(&self, question: &str) -> String {
        self.questions.fetch_add(1, Ordering::Relaxed);
        let held = self.held.lock().unwrap().clone();
        if let Some(release) = held {
            release.notified().await;
        }
        let request = question.split_once("\n# The request\n").unwrap().1;
        let paths = request
            .lines()
            .filter_map(|line| line.strip_prefix("## `")?.strip_suffix('`'));
        let answers = self.answers.lock().unwrap();
        let file = |path: &str| {
            let (answer, text) = &answers[path];
            json!({
                "path": path, "answer": answer, "text": text, "serves": {"task": 2}, "sentences": [], "against": "",
            })
        };
        json!({ "files": paths.map(file).collect::<Vec<_>>() }).to_string()
    }

    fn direct(&self, state: &str) -> Value {
        let blocked = state
            .lines()
            .find(|l| l.starts_with("- **wk-") && l.contains("** (Blocked"));
        if let Some(line) = blocked {
            self.saw_a_blocked_work.fetch_add(1, Ordering::Relaxed);
            let order = retry_order(state, line["- **".len()..].split("**").next().unwrap());
            if self.retries.load(Ordering::Relaxed) && order["failed_attempt"] == 1 {
                return order;
            }
        }
        // An attempt that was cut short.
        if let Some(line) = state
            .lines()
            .find(|l| l.starts_with("- **wk-") && l.contains("** (Ready"))
        {
            let id = line["- **".len()..].split("**").next().unwrap();
            return json!({ "action": "assign_work", "work_id": id });
        }
        json!({ "action": "done", "summary": "waiting" })
    }
}

impl LlmClient for Models {
    async fn complete_with_tool(
        &self,
        _: &str,
        _: &str,
        _: ToolSchema,
        _: Option<&str>,
    ) -> Result<(ToolCall, Usage), LlmError> {
        unreachable!("the Works are there already")
    }

    async fn complete_free(&self, _: &str, messages: &[Message], _: Option<&str>) -> Result<(String, Usage), LlmError> {
        let MessageContent::Text { text } = &messages.last().unwrap().content[0] else {
            panic!("{messages:?}");
        };
        let context = CallContext::current();
        let reply = match context.role.as_deref() {
            Some("reviewer") => {
                *self.reviewed.lock().unwrap() = text.clone();
                CHANGES.to_string()
            }
            // The question is about one Work, and a pass is not.
            _ if context.work_id.is_some() => self.decide(text).await,
            _ => json!([self.direct(text)]).to_string(),
        };
        Ok((reply, Usage::default()))
    }

    async fn converse(
        &self,
        _: &str,
        _: &[Message],
        tools: &[ToolSchema],
        _: Option<&str>,
    ) -> Result<(Turn, Usage), LlmError> {
        *self.offered.lock().unwrap() = tools.iter().map(|tool| tool.name.clone()).collect();
        let does = self.implementer.lock().unwrap().pop_front();
        match does.expect("an attempt that nobody ordered") {
            Does::Ask(tools) => Ok((asks(tools), Usage::default())),
            Does::Fail => Err(LlmError::Fatal {
                reason: FatalReason::BadRequest("no model for it".to_string()),
            }),
            Does::Panic => panic!("the model fell over"),
        }
    }
}

fn write(path: &str) -> Tool {
    ("write", json!({ "path": path, "content": "new\n" }))
}

fn bash(command: &str) -> Tool {
    ("bash", json!({ "command": command }))
}

fn propose() -> Tool {
    ("propose_bundle", json!({ "claims": ["it is there"] }))
}

/// A request for these files.
fn request(paths: &[&str]) -> Tool {
    let file = |path: &&str| json!({ "path": path, "reason": "the shop needs it", "without_it": "it stays shut" });
    (
        "request_files",
        json!({ "files": paths.iter().map(file).collect::<Vec<_>>() }),
    )
}

/// `src/b.txt` is allowed, and `src/c.txt` is a question.
const ASKS_THE_OPERATOR: [(&str, &str, &str); 2] = [
    ("src/b.txt", "allow", "its test"),
    ("src/c.txt", "ask", "the non-goals name it, may it change?"),
];

fn git(repo: &Path, args: &[&str]) -> String {
    let out = Command::new("git").arg("-C").arg(repo).args(args).output().unwrap();
    assert!(
        out.status.success(),
        "git {args:?}: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8_lossy(&out.stdout).trim().to_string()
}

/// A target with a Plan from [`DOC`], and the Work of its only phase, which may change
/// `src/a.txt`.
struct Case {
    target: Target,
    plan: Plan,
    work: Work,
}

impl Case {
    fn new() -> Self {
        let dir = TempDir::new().unwrap();
        init_git_repo(dir.path());
        std::fs::write(dir.path().join(".git/info/exclude"), ".loopr/\n.taskstore/\n").unwrap();
        // What it asks for is there: a new file needs no request.
        std::fs::create_dir(dir.path().join("src")).unwrap();
        for file in ["src/b.txt", "src/c.txt", "src/d.txt"] {
            std::fs::write(dir.path().join(file), "before\n").unwrap();
        }
        git(dir.path(), &["add", "-A"]);
        git(dir.path(), &["commit", "-q", "-m", "the shop"]);
        let mut plan = Plan::new(DOC.to_string());
        plan.doc = Some(decomposer::read_doc(DOC, "acme/shop").unwrap().source("acme/shop"));
        plan.branch = Some("main".to_string());
        plan.background = Some(Vec::new());
        let mut work = Work::new(plan.id.clone(), "Phase 1: Build it".to_string());
        work.files = vec!["src/a.txt".to_string()];
        // "Write `src/a.txt`", behind the goal.
        work.plan_requirements = vec![2];
        let plan_id = plan.id.clone();
        Self {
            target: Target { dir, plan_id },
            plan,
            work,
        }
    }

    /// The first attempt has saved a question for the operator, and has ended when its
    /// status says so.
    fn asked(status: WorkStatus) -> Self {
        let mut case = Self::new();
        case.work.status = status;
        case.work.attempt_count = 1;
        case.work.blocked_cause = (status == WorkStatus::Blocked).then_some(FailureCause::AskedForHelp);
        case.work.file_requests.push(FileRequest {
            attempt: 1,
            call: Some(1),
            path: "src/c.txt".to_string(),
            reason: Some("the shop does not open without it".to_string()),
            without_it: Some("the door stays shut".to_string()),
            answer: FileAnswer::Ask,
            answer_text: "the non-goals name it, may it change?".to_string(),
            answered_by: AnsweredBy::Director,
            answered_at: 1,
            serves: None,
            sentences: Vec::new(),
            against: None,
        });
        case
    }

    fn id(&self) -> String {
        self.work.id.to_string()
    }

    async fn save(&self) {
        let store = Store::open(self.target.dir.path()).await.unwrap();
        self.save_in(&store).await;
        store.close().await.unwrap();
    }

    async fn save_in(&self, store: &Store) {
        store.plans().create(self.plan.clone()).await.unwrap();
        store.works().create(self.work.clone()).await.unwrap();
    }

    async fn start(&self, models: &Models, customize: impl FnOnce(&mut Config)) -> Daemon<Models> {
        let quick = |config: &mut Config| {
            config.agents.director.poll_interval_secs = 0;
            config.agents.director.idle_interval_secs = 0;
            config.agents.director.max_iterations = u32::MAX;
            config.agents.director.needs_operator_grace_iters = u32::MAX;
            config.audit.enabled = false;
            customize(config);
        };
        self.target.start(models, quick).await
    }

    async fn stored(&self, daemon: &Daemon<Models>) -> Work {
        daemon.ctx.store.works().get(&self.work.id).await.unwrap()
    }

    async fn blocked(&self, daemon: &Daemon<Models>) -> Work {
        wait_until("the Work is blocked", async || {
            self.stored(daemon).await.status == WorkStatus::Blocked
        })
        .await;
        self.stored(daemon).await
    }

    /// The Plan is stalled with the question, and only the first attempt was made.
    async fn stalls_with_the_question(&self, daemon: &Daemon<Models>) {
        wait_until("the Plan is stalled", async || {
            daemon.plan(&self.plan.id).await.status == PlanStatus::Stalled
        })
        .await;
        let reason = daemon.plan(&self.plan.id).await.stalled_reason.unwrap();
        for part in [
            QUESTION,
            &format!("loopr work allow {} src/c.txt --reason \"...\"\n", self.work.id),
            &format!("loopr work override {} --status ready\n", self.work.id),
            &format!("loopr plan override {} --to active", self.plan.id),
        ] {
            assert!(reason.contains(part), "{part}: {reason}");
        }
        let work = self.stored(daemon).await;
        assert_eq!((work.status, work.attempt_count), (WorkStatus::Blocked, 1));
    }

    async fn order(&self, daemon: &Daemon<Models>, method: MethodName, status: &str) {
        let id = match method {
            MethodName::PlanOverride => json!({ "plan_id": self.plan.id.to_string(), "target_status": status }),
            _ => json!({ "work_id": self.id(), "target_status": status }),
        };
        let answer = ask(daemon, method, id).await;
        assert!(answer.error.is_none(), "{:?}", answer.error);
    }

    async fn allow(&self, daemon: &Daemon<Models>, path: &str, reason: &str) -> Result<WorkAllowResult, String> {
        let params = json!({ "work_id": self.id(), "path": path, "reason": reason });
        let answer = ask(daemon, MethodName::WorkAllow, params).await;
        match answer.error {
            Some(e) => Err(e.message().to_string()),
            None => Ok(serde_json::from_value(answer.result.unwrap()).unwrap()),
        }
    }

    async fn bundles(&self, daemon: &Daemon<Models>) -> Vec<Bundle> {
        daemon.ctx.store.bundles().list_by_work_id(&self.work.id).await.unwrap()
    }
}

fn edited(files: &ChangedFiles) -> Vec<&str> {
    let ChangedFiles::Known { files, .. } = files else {
        panic!("not known");
    };
    files.iter().filter(|f| f.own_edit).map(|f| f.path.as_str()).collect()
}

const BOTH: [&str; 2] = ["src/a.txt", "src/b.txt"];

// ---------- A file that is added in the middle of an attempt ----------

/// The first round edits the file, runs a command, and is allowed the file after that.
/// `end` are the rounds after it.
async fn an_attempt_that_gets_a_file(end: Vec<Does>, rounds: u32) -> (Case, Daemon<Models>, Work) {
    let case = Case::new();
    case.save().await;
    let first = vec![
        write("src/a.txt"),
        write("src/b.txt"),
        bash("cat src/a.txt"),
        request(&["src/b.txt"]),
    ];
    let models = Models::new([Does::Ask(first)].into_iter().chain(end)).answering(&ASKS_THE_OPERATOR);
    let daemon = case
        .start(&models, |config| config.agents.implementer.max_iterations = rounds)
        .await;
    let work = case.blocked(&daemon).await;
    assert_eq!(work.files, BOTH);
    let [request] = &work.file_requests[..] else {
        panic!("{:?}", work.file_requests);
    };
    assert_eq!((request.attempt, request.answer), (1, FileAnswer::Allow));
    (case, daemon, work)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_bundle_has_the_added_file_and_no_run_from_before() {
    for forced in [false, true] {
        let end = if forced { vec![] } else { vec![Does::Ask(vec![propose()])] };
        let (case, daemon, work) = an_attempt_that_gets_a_file(end, if forced { 1 } else { 5 }).await;
        assert_eq!(work.blocked_cause, Some(FailureCause::ChangesRequested), "{forced}");
        let bundles = case.bundles(&daemon).await;
        let [bundle] = &bundles[..] else {
            panic!("{bundles:?}");
        };
        assert_eq!(bundle.force_proposed, forced);
        assert_eq!(bundle.paths, BOTH);
        assert_eq!(edited(&bundle.changed_files), BOTH);
        assert!(bundle.recorded_runs.runs.is_empty(), "{:?}", bundle.recorded_runs);
        daemon.stop().await;
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_error_and_a_panic_keep_the_edits_in_the_added_file() {
    for (end, cause) in [
        (Does::Fail, FailureCause::LlmError),
        (Does::Panic, FailureCause::Crashed),
    ] {
        let (case, daemon, work) = an_attempt_that_gets_a_file(vec![end], 5).await;
        assert_eq!(work.blocked_cause, Some(cause.clone()));
        let [entry] = &work.failed_attempts[..] else {
            panic!("{:?}", work.failed_attempts);
        };
        assert_eq!((entry.attempt, &entry.cause), (1, &cause));
        assert_eq!(edited(&entry.changed_files), BOTH, "{cause}");
        let kept = work.unfinished_attempt.unwrap();
        let commit = kept.changes.unwrap().head_commit.unwrap();
        let shown = format!("{commit}:src/b.txt");
        assert_eq!(git(case.target.dir.path(), &["show", &shown]), "new", "{cause}");
        daemon.stop().await;
    }
}

/// The whole way: one attempt, one call of the Director, and everybody who has to know it.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_phase_gets_a_file_and_goes_on_and_everybody_reads_why() {
    let mut case = Case::new();
    case.work.sorted_paths = vec![SortedPath {
        path: "src/b.txt".to_string(),
        purpose: PathUse::Read,
    }];
    case.save().await;
    let models = Models::new([
        Does::Ask(vec![write("src/a.txt"), request(&["src/b.txt", "src/d.txt"])]),
        Does::Ask(vec![write("src/b.txt"), propose()]),
    ])
    .answering(&[
        ("src/b.txt", "allow", "a reads it"),
        ("src/d.txt", "refuse", "leave d to later"),
    ]);
    let release = models.hold();
    let daemon = case.start(&models, |_| {}).await;
    models.is_asked(1).await;
    let mut events = daemon.ctx.events.subscribe();
    release.notify_one();
    let work = case.blocked(&daemon).await;
    assert_eq!((work.attempt_count, models.questions.load(Ordering::Relaxed)), (1, 1));
    assert_eq!(work.files, BOTH);
    assert_eq!(case.bundles(&daemon).await[0].paths, BOTH);

    let reviewed = models.reviewed.lock().unwrap().clone();
    let section = "- src/b.txt\n    The Implementer asked for it because: the shop needs it\n    \
                   Allowed by the Director because: a reads it\n";
    assert!(reviewed.contains(section), "{reviewed}");
    for hidden in ["src/d.txt", "leave d to later"] {
        assert!(!reviewed.contains(hidden), "{hidden}: {reviewed}");
    }

    let event = loop {
        let event = events.try_recv().expect("the answer is on the bus");
        if event.event == "work.file_requests" {
            break event.data;
        }
    };
    assert_eq!(event["work_id"], json!(case.id()));
    let told = |at: usize| {
        let request = &event["requests"][at];
        ["path", "answer", "answered_by", "answer_text"].map(|field| request[field].as_str().unwrap().to_string())
    };
    assert_eq!(told(0), ["src/b.txt", "allow", "director", "a reads it"]);
    assert_eq!(told(1), ["src/d.txt", "refuse", "director", "leave d to later"]);

    let records = case.target.dir.path().join(".loopr/records");
    let of_work = std::fs::read_to_string(records.join(format!("works/{}/summary.md", work.id))).unwrap();
    for part in [
        "- read: `src/b.txt`. Added to its files later, so it may change now\n",
        "- attempt 1, `src/b.txt`: allowed by the Director\n",
        "- attempt 1, `src/d.txt`: refused by the Director\n",
    ] {
        assert!(of_work.contains(part), "{part}: {of_work}");
    }
    let of_plan = std::fs::read_to_string(records.join(format!("plans/{}/summary.md", case.plan.id))).unwrap();
    assert!(
        of_plan.contains("- Phase 1: Build it: `src/b.txt`, allowed by the Director: a reads it\n"),
        "{of_plan}"
    );
    let shown = ask(&daemon, MethodName::RecordGet, json!({ "id": case.id() }))
        .await
        .result
        .unwrap();
    assert_eq!(shown["record"]["added_after_sorted_paths"], json!(["src/b.txt"]));
    daemon.stop().await;
}

/// The Works of a goal can run side by side, and the repair of an audit has its own rules.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn only_a_phase_of_a_planning_doc_is_offered_the_request() {
    let phase: fn(&mut Case) = |_| {};
    let goal: fn(&mut Case) = |case| case.plan.doc = None;
    let repair: fn(&mut Case) = |case| case.work.fixes_audit = Some(AuditId::new());
    for (change, is_offered) in [(phase, true), (goal, false), (repair, false)] {
        let mut case = Case::new();
        let mut done = case.work.clone();
        change(&mut case);
        if case.work.fixes_audit.is_some() {
            // The phase itself is built.
            done.id = WorkId::new();
            done.status = WorkStatus::Done;
            let store = Store::open(case.target.dir.path()).await.unwrap();
            store.works().create(done).await.unwrap();
            store.close().await.unwrap();
        }
        case.save().await;
        let models = Models::new([Does::Ask(vec![("need_help", json!({ "reason": "stop" }))])]);
        let daemon = case.start(&models, |_| {}).await;
        // Not `blocked`: loopr gives up a repair that asks for help at once.
        wait_until("the attempt has ended", async || {
            !case.stored(&daemon).await.failed_attempts.is_empty()
        })
        .await;
        let offered = models.offered.lock().unwrap().clone();
        assert!(offered.contains(&"need_help".to_string()));
        assert_eq!(
            offered.contains(&"request_files".to_string()),
            is_offered,
            "{offered:?}"
        );
        daemon.stop().await;
    }
}

/// The Director is still thinking when something ends the attempt.
async fn a_phase_that_waits_for_the_director(then: Vec<Does>) -> (Case, Models, Daemon<Models>, Arc<Notify>) {
    let case = Case::new();
    case.save().await;
    let first = Does::Ask(vec![write("src/a.txt"), request(&["src/b.txt"])]);
    let models = Models::new([first].into_iter().chain(then)).answering(&ASKS_THE_OPERATOR);
    let release = models.hold();
    let daemon = case.start(&models, |_| {}).await;
    models.is_asked(1).await;
    (case, models, daemon, release)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_answer_after_an_abort_changes_nothing() {
    let (case, _, daemon, release) = a_phase_that_waits_for_the_director(vec![]).await;
    case.order(&daemon, MethodName::WorkOverride, "blocked").await;
    release.notify_one();
    daemon.stop().await;
    let store = Store::open(case.target.dir.path()).await.unwrap();
    let work = store.works().get(&case.work.id).await.unwrap();
    assert_eq!(work.blocked_cause, Some(FailureCause::OperatorAbort));
    assert_eq!(work.files, ["src/a.txt"]);
    assert!(work.file_requests.is_empty(), "{:?}", work.file_requests);
    store.close().await.unwrap();
}

/// The drain waits for the call, as for every other one of an attempt.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_shutdown_waits_for_the_answer() {
    let end = Does::Ask(vec![write("src/b.txt"), propose()]);
    let (case, _, daemon, release) = a_phase_that_waits_for_the_director(vec![end]).await;
    let is_shutting_down = Arc::clone(&daemon.ctx.shutting_down);
    let stopping = tokio::spawn(daemon.stop());
    wait_until("the daemon shuts down", async || {
        is_shutting_down.load(Ordering::Relaxed)
    })
    .await;
    release.notify_one();
    stopping.await.unwrap();
    let store = Store::open(case.target.dir.path()).await.unwrap();
    let work = store.works().get(&case.work.id).await.unwrap();
    assert_eq!((work.status, work.failed_attempts.len()), (WorkStatus::InReview, 0));
    assert_eq!(work.files, BOTH);
    store.close().await.unwrap();
}

/// Its answer is lost with the attempt, and the next one asks again.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_call_that_the_drain_cuts_off_is_an_interruption_and_no_failure() {
    let (case, models, daemon, _never) = a_phase_that_waits_for_the_director(vec![]).await;
    // What the drain does at its time limit.
    daemon.ctx.implementer_tasks.lock().await.abort_all();
    daemon.stop().await;
    let release = models.hold();
    release.notify_one();
    models.then([
        Does::Ask(vec![request(&["src/b.txt"])]),
        Does::Ask(vec![write("src/b.txt"), propose()]),
    ]);
    // The sweep takes up what has no Implementer at once.
    let at_once = |config: &mut Config| config.agents.director.reconcile_grace_secs = 0;
    let daemon = case.start(&models, at_once).await;
    let work = case.blocked(&daemon).await;
    let causes: Vec<_> = work
        .failed_attempts
        .iter()
        .map(|a| (a.attempt, a.cause.clone()))
        .collect();
    assert_eq!(
        causes,
        [(1, FailureCause::Interrupted), (2, FailureCause::ChangesRequested)]
    );
    assert_eq!(models.questions.load(Ordering::Relaxed), 2);
    let requests: Vec<_> = work.file_requests.iter().map(|r| (r.attempt, r.call)).collect();
    assert_eq!(requests, [(2, Some(1))]);
    daemon.stop().await;
}

// ---------- A question for the operator ----------

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_question_stalls_the_plan_until_the_operator_answers_it() {
    let case = Case::new();
    case.save().await;
    let models = Models::new([Does::Ask(vec![
        write("src/b.txt"),
        request(&["src/b.txt", "src/c.txt"]),
        write("src/never.txt"),
    ])])
    .answering(&ASKS_THE_OPERATOR);
    models.retries.store(true, Ordering::Relaxed);
    let daemon = case.start(&models, |_| {}).await;
    case.stalls_with_the_question(&daemon).await;
    let work = case.stored(&daemon).await;
    assert_eq!(work.blocked_cause, Some(FailureCause::AskedForHelp));
    assert_eq!(work.blocked_reason.as_deref(), Some(QUESTION));
    assert_eq!(work.failed_attempts.len(), 1);
    assert_eq!(work.files, BOTH, "what the same answer allowed stays");

    // A revival alone is no answer.
    case.order(&daemon, MethodName::PlanOverride, "active").await;
    case.stalls_with_the_question(&daemon).await;
    assert_eq!(models.saw_a_blocked_work.load(Ordering::Relaxed), 0);

    // Through the command. The second time it says that nothing is left to do.
    let repo = case.target.dir.path().to_path_buf();
    let sentinel = Sentinel::new(&repo);
    let mut added = Vec::new();
    for _ in 0..2 {
        let (repo, id) = (repo.clone(), case.id());
        let args = ["work", "allow", &id, "src/c.txt", "--reason", "go ahead"].map(str::to_string);
        let run = move || loopr(&repo, &args.each_ref().map(String::as_str));
        let output = tokio::task::spawn_blocking(run).await.unwrap();
        let told = String::from_utf8_lossy(&output.stderr);
        assert!(output.status.success(), "{told}");
        let result: WorkAllowResult = serde_json::from_slice(&output.stdout).unwrap();
        added.push(result.added);
        assert!(!result.next.contains("still asks"), "{}", result.next);
    }
    drop(sentinel);
    assert_eq!(added, [true, false]);
    let work = case.stored(&daemon).await;
    assert_eq!(work.file_requests.len(), 3, "one entry: {:?}", work.file_requests);
    let answer = work.file_requests.last().unwrap();
    assert_eq!(
        (answer.answer, answer.answered_by),
        (FileAnswer::Allow, AnsweredBy::Operator)
    );
    assert_eq!((answer.answer_text.as_str(), answer.call), ("go ahead", None));
    assert_eq!(
        answer.reason.as_deref(),
        Some("the shop needs it"),
        "why the Implementer asked"
    );

    models.retries.store(false, Ordering::Relaxed);
    models.then([Does::Ask(vec![write("src/c.txt"), propose()])]);
    case.order(&daemon, MethodName::WorkOverride, "ready").await;
    case.order(&daemon, MethodName::PlanOverride, "active").await;
    wait_until("the second attempt has a Bundle", async || {
        !case.bundles(&daemon).await.is_empty()
    })
    .await;
    assert_eq!(case.bundles(&daemon).await[0].paths, ["src/b.txt", "src/c.txt"]);
    daemon.stop().await;
}

/// `work override` without `work allow`.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn another_attempt_that_i_order_goes_on_without_the_file() {
    let mut case = Case::asked(WorkStatus::Blocked);
    case.plan.stall("it asks".to_string(), Role::Director).unwrap();
    case.save().await;
    let models = Models::new([Does::Ask(vec![write("src/a.txt"), propose()])]);
    let daemon = case.start(&models, |_| {}).await;
    case.order(&daemon, MethodName::WorkOverride, "ready").await;
    case.order(&daemon, MethodName::PlanOverride, "active").await;
    wait_until("the second attempt was reviewed", async || {
        let work = case.stored(&daemon).await;
        (work.status, work.attempt_count) == (WorkStatus::Blocked, 2)
    })
    .await;
    let work = case.stored(&daemon).await;
    assert_eq!(work.files, ["src/a.txt"]);
    assert_eq!(work.open_question(), None);
    assert_eq!(daemon.plan(&case.plan.id).await.status, PlanStatus::Active);
    daemon.stop().await;
}

// ---------- A crash around the question ----------

/// The daemon was gone after the question was saved, after the Work was blocked, or after
/// the Plan was stalled. Without a budget, the Director does not run.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn after_a_crash_at_any_point_the_plan_stalls_and_no_attempt_starts() {
    for (status, is_stalled) in [
        (WorkStatus::InProgress, false),
        (WorkStatus::Blocked, false),
        (WorkStatus::Blocked, true),
    ] {
        for has_budget in [true, false] {
            let mut case = Case::asked(status);
            if is_stalled {
                let reason = agents::waits_for_an_answer(&case.plan.id, std::slice::from_ref(&case.work));
                case.plan.stall(reason.unwrap(), Role::Reactor).unwrap();
            }
            case.save().await;
            let models = Models::default();
            models.retries.store(true, Ordering::Relaxed);
            let budget = |config: &mut Config| {
                // The run has spent a dollar already.
                config.budgets.per_run_cost_usd = (!has_budget).then_some(0.5);
            };
            // The second start finds nothing to do.
            for _ in 0..2 {
                let daemon = case.start(&models, budget).await;
                case.stalls_with_the_question(&daemon).await;
                let work = case.stored(&daemon).await;
                assert_eq!(work.blocked_cause, Some(FailureCause::AskedForHelp));
                let ended = usize::from(status == WorkStatus::InProgress);
                assert_eq!(work.failed_attempts.len(), ended, "{:?}", work.failed_attempts);
                daemon.stop().await;
            }
            assert_eq!(models.saw_a_blocked_work.load(Ordering::Relaxed), 0);
        }
    }
}

/// The task of the attempt is gone and the daemon is not, or the operator stops it.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_question_whose_attempt_is_gone_stalls_the_plan_in_a_running_daemon() {
    for (is_an_abort, cause) in [(false, FailureCause::AskedForHelp), (true, FailureCause::OperatorAbort)] {
        let case = Case::asked(WorkStatus::InProgress);
        let models = Models::default();
        let daemon = case.start(&models, |_| {}).await;
        // The daemon has no runner for it.
        case.save_in(&daemon.ctx.store).await;
        if is_an_abort {
            case.order(&daemon, MethodName::WorkOverride, "blocked").await;
        } else {
            DaemonSpawner(Arc::clone(&daemon.ctx)).recover_in_progress_work(case.work.id.clone(), "gone".to_string());
        }
        case.stalls_with_the_question(&daemon).await;
        assert_eq!(case.stored(&daemon).await.blocked_cause, Some(cause));
        daemon.stop().await;
    }
}

// ---------- What cannot be added ----------

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_file_is_added_only_to_a_blocked_phase() {
    let refused = async |change: fn(&mut Case), reason: &str, told: &str| {
        let mut case = Case::asked(WorkStatus::Blocked);
        case.plan.stall("it asks".to_string(), Role::Director).unwrap();
        change(&mut case);
        case.save().await;
        let daemon = case.start(&Models::default(), |_| {}).await;
        let error = case.allow(&daemon, "src/c.txt", reason).await.unwrap_err();
        assert!(error.contains(told), "{error}");
        assert_eq!(case.stored(&daemon).await.files, ["src/a.txt"]);
        daemon.stop().await;
    };
    refused(|_| {}, " \n", "the reason is empty").await;
    refused(|case| case.work.status = WorkStatus::Done, "go", "is done").await;
    refused(|case| case.plan.doc = None, "go", "builds no phase").await;
    refused(
        |case| case.work.fixes_audit = Some(AuditId::new()),
        "go",
        "builds no phase",
    )
    .await;
}

/// The folder on the list allows every file but the one that another phase has by its name.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_file_of_another_phase_can_be_added_below_an_allowed_folder() {
    let mut case = Case::asked(WorkStatus::Blocked);
    case.plan.stall("it asks".to_string(), Role::Director).unwrap();
    case.work.file_requests[0].path = "src/new.txt".to_string();
    case.work.files = vec!["src/".to_string()];
    let mut other = Work::new(case.plan.id.clone(), "Phase 2: Later".to_string());
    other.files = ["src/new.txt", "src/later.txt"].map(str::to_string).to_vec();
    let store = Store::open(case.target.dir.path()).await.unwrap();
    case.save_in(&store).await;
    store.works().create(other).await.unwrap();
    store.close().await.unwrap();
    let daemon = case.start(&Models::default(), |_| {}).await;
    let mut added = Vec::new();
    for path in ["src/new.txt", "src/new.txt", "src/later.txt", "src/b.txt"] {
        added.push(case.allow(&daemon, path, "go").await.unwrap().added);
    }
    assert_eq!(added, [true, false, true, false]);
    let work = case.stored(&daemon).await;
    assert_eq!(work.files, ["src/", "src/new.txt", "src/later.txt"]);
    assert_eq!(work.open_question(), None);
    daemon.stop().await;
}

/// The target has another branch checked out than the one of the Plan.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_added_file_is_checked_on_the_branch_of_the_plan() {
    let mut case = Case::asked(WorkStatus::Blocked);
    case.plan.stall("it asks".to_string(), Role::Director).unwrap();
    case.plan.branch = Some("the-plan".to_string());
    let repo = case.target.dir.path().to_path_buf();
    git(&repo, &["checkout", "-q", "-b", "the-plan"]);
    std::fs::create_dir_all(repo.join("src/deep")).unwrap();
    std::fs::write(repo.join("src/deep/x.txt"), "").unwrap();
    std::os::unix::fs::symlink("src", repo.join("alias")).unwrap();
    std::os::unix::fs::symlink("x.txt", repo.join("src/deep/link")).unwrap();
    git(&repo, &["add", "-A"]);
    git(&repo, &["commit", "-q", "-m", "a link"]);
    git(&repo, &["checkout", "-q", "main"]);
    // Only the target's own checkout has this one.
    std::fs::remove_file(repo.join("src/c.txt")).unwrap();
    std::os::unix::fs::symlink("nowhere", repo.join("src/c.txt")).unwrap();
    case.save().await;
    let daemon = case.start(&Models::default(), |_| {}).await;
    for (path, why) in [
        ("alias/c.txt", "a folder in it is a symbolic link"),
        ("src/deep/link", "it is a symbolic link"),
        ("src/deep", "it is a folder"),
        ("src/deep/", "it is a folder"),
        ("../c.txt", "traversal"),
        (".loopr/config.yml", "git or to loopr"),
        ("src/.env", "`.env`"),
        ("src/*.txt", "wildcard"),
    ] {
        let error = case.allow(&daemon, path, "go").await.unwrap_err();
        assert!(error.contains(why), "{path}: {error}");
    }
    let mut events = daemon.ctx.events.subscribe();
    let result = case.allow(&daemon, "src/deep/x.txt", "go").await.unwrap();
    assert!(result.added);
    assert!(result.next.contains("still asks for `src/c.txt`"), "{}", result.next);
    let event = loop {
        let event = events.try_recv().expect("the file is on the bus");
        if event.event == "work.file_requests" {
            break event.data;
        }
    };
    assert_eq!(
        event["requests"].as_array().unwrap().len(),
        1,
        "not what it asked before: {event}"
    );
    assert_eq!(event["requests"][0]["path"], "src/deep/x.txt");
    assert_eq!(event["requests"][0]["answered_by"], "operator");
    let result = case.allow(&daemon, "src/c.txt", "go").await.unwrap();
    assert!(result.added);
    assert_eq!(
        case.stored(&daemon).await.files,
        ["src/a.txt", "src/deep/x.txt", "src/c.txt"]
    );
    daemon.stop().await;
}

// ---------- A new file ----------

/// Only the file that is there is a question. The attempt after a failed one starts with it, and still may change
/// it, and everybody sees that it is new.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_new_file_needs_no_request_and_the_next_attempt_has_it() {
    let case = Case::new();
    case.save().await;
    let models = Models::new([
        Does::Ask(vec![write("src/a.txt"), request(&["src/d.txt"])]),
        Does::Ask(vec![write("src/new.txt"), bash("echo x > src/left.txt")]),
        Does::Fail,
        Does::Ask(vec![bash("cat src/new.txt"), propose()]),
    ])
    .answering(&[("src/d.txt", "refuse", "a new file will do")]);
    models.retries.store(true, Ordering::Relaxed);
    let release = models.hold();
    let daemon = case.start(&models, |_| {}).await;
    models.is_asked(1).await;
    let mut events = daemon.ctx.events.subscribe();
    release.notify_one();
    wait_until("the second attempt was reviewed", async || {
        let work = case.stored(&daemon).await;
        (work.status, work.attempt_count) == (WorkStatus::Blocked, 2)
    })
    .await;
    let work = case.stored(&daemon).await;
    assert_eq!(models.questions.load(Ordering::Relaxed), 1);
    assert_eq!(work.files, ["src/a.txt", "src/new.txt"]);
    let [_, entry] = &work.file_requests[..] else {
        panic!("{:?}", work.file_requests);
    };
    assert!(entry.is_new_file() && entry.attempt == 1, "{entry:?}");
    assert_eq!(work.failed_attempts[0].cause, FailureCause::LlmError);
    let bundles = case.bundles(&daemon).await;
    let [bundle] = &bundles[..] else { panic!("{bundles:?}") };
    assert_eq!(bundle.paths, ["src/a.txt", "src/new.txt"]);
    let commit = bundle.head_commit.as_deref().unwrap();
    let shown = git(case.target.dir.path(), &["show", &format!("{commit}:src/new.txt")]);
    assert_eq!(shown, "new");

    let reviewed = models.reviewed.lock().unwrap().clone();
    assert!(
        reviewed.contains("### New files that the Implementer created\n- src/new.txt\n"),
        "{reviewed}"
    );
    let event = loop {
        let event = events.try_recv().expect("the new file is on the bus");
        if event.event == "work.file_requests" && event.data["requests"][0]["path"] == "src/new.txt" {
            break event.data;
        }
    };
    let request = &event["requests"][0];
    assert_eq!(
        (&request["path"], &request["is_new_file"]),
        (&json!("src/new.txt"), &json!(true))
    );
    let records = case.target.dir.path().join(".loopr/records");
    let read = |file: String| std::fs::read_to_string(records.join(file)).unwrap();
    let of_work = read(format!("works/{}/summary.md", work.id));
    let line = "- attempt 1, `src/new.txt`: a new file that the Implementer created\n";
    assert!(of_work.contains(line), "{of_work}");
    let of_plan = read(format!("plans/{}/summary.md", case.plan.id));
    let line = "- Phase 1: Build it: `src/new.txt`, a new file that the Implementer created\n";
    assert!(of_plan.contains(line), "{of_plan}");
    let shown = ask(&daemon, MethodName::RecordGet, json!({ "id": case.id() }))
        .await
        .result
        .unwrap();
    assert_eq!(shown["record"]["added_after_sorted_paths"], json!(["src/new.txt"]));
    let entry = &shown["record"]["work"]["file_requests"][1];
    assert_eq!(entry["answer_text"], "a new file, which needs no permission");
    daemon.stop().await;
}

/// A repair of the final audit and a Work of a goal have the list that they were given.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn only_a_phase_of_a_planning_doc_can_create_a_file_by_itself() {
    let goal: fn(&mut Case) = |case| case.plan.doc = None;
    let repair: fn(&mut Case) = |case| case.work.fixes_audit = Some(AuditId::new());
    for change in [goal, repair] {
        let mut case = Case::new();
        let mut done = case.work.clone();
        change(&mut case);
        if case.work.fixes_audit.is_some() {
            (done.id, done.status) = (WorkId::new(), WorkStatus::Done);
            let store = Store::open(case.target.dir.path()).await.unwrap();
            store.works().create(done).await.unwrap();
            store.close().await.unwrap();
        }
        case.save().await;
        let models = Models::new([Does::Ask(vec![write("src/a.txt"), write("src/new.txt"), propose()])]);
        let daemon = case.start(&models, |_| {}).await;
        let work = case.blocked(&daemon).await;
        assert_eq!(work.files, ["src/a.txt"]);
        assert!(work.file_requests.is_empty());
        let bundle = &case.bundles(&daemon).await[0];
        assert_eq!(
            (&bundle.paths[..], &bundle.dropped_paths[..]),
            (&["src/a.txt".to_string()][..], &["src/new.txt".to_string()][..])
        );
        daemon.stop().await;
    }
}
