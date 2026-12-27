//! The list of files of a phase grows while an attempt runs, and a question for the operator
//! stops the Plan, also after a crash. In a real daemon with a scripted model. The model
//! adds files through `scripted_files`, a request that only tests have.

#![allow(clippy::unwrap_used)]

mod common;

use std::collections::VecDeque;
use std::path::Path;
use std::process::Command;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use agents::WorkSpawner;
use domain::{
    AnsweredBy, AuditId, Bundle, ChangedFiles, FailureCause, FileAnswer, FileRequest, Plan, PlanStatus, Role, Work,
    WorkStatus,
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
        let reply = match CallContext::current().role.as_deref() {
            Some("reviewer") => CHANGES.to_string(),
            _ => match &messages.last().unwrap().content[0] {
                MessageContent::Text { text } => json!([self.direct(text)]).to_string(),
                other => panic!("{other:?}"),
            },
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
        assert!(tools.iter().all(|tool| tool.name != "scripted_files"), "it is offered");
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

/// The answers to a request for these files.
fn files(answers: &[(&str, &str, &str)]) -> Tool {
    let answer = |(path, answer, text)| json!({ "path": path, "answer": answer, "answer_text": text });
    let files: Vec<Value> = answers.iter().copied().map(answer).collect();
    ("scripted_files", json!({ "files": files }))
}

/// `src/b.txt` is allowed, and `src/c.txt` is a question.
fn asks_the_operator() -> Tool {
    files(&[
        ("src/b.txt", "allow", "its test"),
        ("src/c.txt", "ask", "the non-goals name it, may it change?"),
    ])
}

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
        let mut plan = Plan::new(DOC.to_string());
        plan.doc = Some(decomposer::read_doc(DOC, "acme/shop").unwrap().source("acme/shop"));
        plan.branch = Some("main".to_string());
        plan.background = Some(Vec::new());
        let mut work = Work::new(plan.id.clone(), "Phase 1: Build it".to_string());
        work.files = vec!["src/a.txt".to_string()];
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
        files(&[("src/b.txt", "allow", "its test")]),
    ];
    let models = Models::new([Does::Ask(first)].into_iter().chain(end));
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

// ---------- A question for the operator ----------

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_question_stalls_the_plan_until_the_operator_answers_it() {
    let case = Case::new();
    case.save().await;
    let models = Models::new([Does::Ask(vec![
        write("src/b.txt"),
        asks_the_operator(),
        write("src/never.txt"),
    ])]);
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
    assert_eq!(answer.reason.as_deref(), Some("scripted"), "why the Implementer asked");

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
    std::fs::create_dir_all(repo.join("src")).unwrap();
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
    let result = case.allow(&daemon, "src/deep/x.txt", "go").await.unwrap();
    assert!(result.added);
    assert!(result.next.contains("still asks for `src/c.txt`"), "{}", result.next);
    let result = case.allow(&daemon, "src/c.txt", "go").await.unwrap();
    assert!(result.added);
    assert_eq!(
        case.stored(&daemon).await.files,
        ["src/a.txt", "src/deep/x.txt", "src/c.txt"]
    );
    daemon.stop().await;
}
