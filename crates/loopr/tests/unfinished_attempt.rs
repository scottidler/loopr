//! What the next attempt of a Work starts from when an earlier one ended
//! without a Bundle: through real worktrees, the saved Work, and the Director's
//! override that starts each attempt.

#![allow(clippy::unwrap_used)]

mod common;

use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use agents::WorkSpawner;
use domain::{Bundle, Plan, UnfinishedAttempt, Work, WorkStatus};
use llm::{
    CallContext, FatalReason, LlmClient, LlmError, Message, MessageContent, StopReason, ToolCall, ToolSchema, Turn,
    Usage, asks,
};
use loopr::config::Config;
use loopr::daemon::context::DaemonSpawner;
use loopr::daemon::{DaemonContext, build_context};
use serde_json::{Value, json};
use telemetry::digest::process::ProcessSnapshot;
use telemetry::{ProcessId, SessionId};
use tempfile::TempDir;
use tools::SandboxMode;

use common::{init_git_repo, test_trace, test_trace_path};

const CHANGES: &str = r#"{"kind":"change_requested","summary":"nearly right","reasons":[
  {"severity":"error","file":"src/a.txt","message":"a line is missing"}]}"#;
const REJECT: &str = r#"{"kind":"reject","reason":"wrong approach"}"#;

/// The user prompt of an attempt's first call and the worktree at that moment.
#[derive(Clone, Debug)]
struct Start {
    worktree: PathBuf,
    prompt: String,
    git_status: String,
    commits: String,
    a: Option<String>,
}

/// A tool that the model asks for: its name and input.
type Tool = (&'static str, Value);

/// `Err` is what a call that fails says.
type Reply = Result<Turn, &'static str>;

#[derive(Clone, Default)]
struct Script {
    implementer: Arc<Mutex<VecDeque<Reply>>>,
    reviewer: Arc<Mutex<VecDeque<&'static str>>>,
    starts: Arc<Mutex<Vec<Start>>>,
}

impl LlmClient for Script {
    async fn complete_with_tool(
        &self,
        _: &str,
        _: &str,
        _: ToolSchema,
        _: Option<&str>,
    ) -> Result<(ToolCall, Usage), LlmError> {
        unreachable!("no role here makes such a call")
    }

    async fn complete_free(&self, _: &str, _: &[Message], _: Option<&str>) -> Result<(String, Usage), LlmError> {
        assert_eq!(CallContext::current().role.as_deref(), Some("reviewer"));
        let verdict = self.reviewer.lock().unwrap().pop_front().expect("no verdict is left");
        Ok((verdict.to_string(), Usage::default()))
    }

    async fn converse(
        &self,
        _: &str,
        messages: &[Message],
        _: &[ToolSchema],
        _: Option<&str>,
    ) -> Result<(Turn, Usage), LlmError> {
        let Some(MessageContent::Text { text }) = messages[0].content.first() else {
            panic!("a prompt without text");
        };
        let worktree = PathBuf::from(text.lines().find_map(|l| l.strip_prefix("Worktree: ")).unwrap());
        if !self.starts.lock().unwrap().iter().any(|s| s.worktree == worktree) {
            let start = Start {
                prompt: text.clone(),
                git_status: git(&worktree, &["status", "--porcelain", "--untracked-files=all"]),
                commits: git(&worktree, &["log", "--oneline", "main..HEAD"]),
                a: std::fs::read_to_string(worktree.join("src/a.txt")).ok(),
                worktree,
            };
            self.starts.lock().unwrap().push(start);
        }
        let reply = self
            .implementer
            .lock()
            .unwrap()
            .pop_front()
            .expect("the script is over");
        let usage = Usage {
            output_tokens: 20_000,
            ..Usage::default()
        };
        reply.map(|turn| (turn, usage)).map_err(|e| LlmError::Fatal {
            reason: FatalReason::BadRequest(e.to_string()),
        })
    }
}

fn git(repo: &Path, args: &[&str]) -> String {
    let out = Command::new("git").arg("-C").arg(repo).args(args).output().unwrap();
    assert!(
        out.status.success(),
        "git {args:?}: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8_lossy(&out.stdout).trim_end().to_string()
}

fn ask(tools: &[Tool]) -> Reply {
    Ok(asks(tools.iter().cloned()))
}

/// A reply that ends inside its first request.
fn cut_off() -> Reply {
    Ok(Turn {
        stop_reason: StopReason::MaxTokens,
        ..asks([write("src/a.txt", "half")])
    })
}

fn write(path: &str, content: &str) -> Tool {
    ("write", json!({ "path": path, "content": content }))
}

fn bash(command: &str) -> Tool {
    ("bash", json!({ "command": command }))
}

fn propose() -> Tool {
    ("propose_bundle", json!({ "claims": ["it is there"] }))
}

struct Rig {
    dir: TempDir,
    ctx: Arc<DaemonContext<Script>>,
    script: Script,
    work: Work,
    attempts: u32,
}

impl Rig {
    /// A daemon on a fresh repo, and a saved Work with the scope `src/`.
    async fn new(customize: impl FnOnce(&mut Config)) -> Self {
        let mut work = Work::new(Plan::new("unused".to_string()).id, "w".to_string());
        work.files = vec!["src/".to_string()];
        Self::with_saved(work, |_, _| {}, customize).await
    }

    /// `before` runs on the target when the Work is saved and no daemon has it
    /// open.
    async fn with_saved(
        mut work: Work,
        before: impl FnOnce(&Path, &Work),
        customize: impl FnOnce(&mut Config),
    ) -> Self {
        let dir = TempDir::new().unwrap();
        init_git_repo(dir.path());
        let mut plan = Plan::new("go on".to_string());
        plan.branch = Some("main".to_string());
        work.parent_id = plan.id.clone();
        // The Director's override starts every attempt, the first one too.
        work.status = WorkStatus::Blocked;
        let first = daemon(dir.path(), Script::default(), |_| {}).await;
        first.store.plans().create(plan).await.unwrap();
        first.store.works().create(work.clone()).await.unwrap();
        drop(first);
        before(dir.path(), &work);

        let script = Script::default();
        let ctx = daemon(dir.path(), script.clone(), customize).await;
        Self {
            dir,
            ctx,
            script,
            work,
            attempts: 0,
        }
    }

    /// Run the next attempt to its end and return what it started from. With a
    /// `verdict` it proposes a Bundle, which the reviewer sends back with that.
    async fn attempt(&mut self, replies: Vec<Reply>, verdict: Option<&'static str>) -> Start {
        self.script.implementer.lock().unwrap().extend(replies);
        self.script.reviewer.lock().unwrap().extend(verdict);
        self.attempts += 1;
        DaemonSpawner(Arc::clone(&self.ctx)).override_work(
            self.work.id.clone(),
            WorkStatus::Ready,
            "again".to_string(),
        );
        let deadline = Instant::now() + Duration::from_secs(60);
        loop {
            let work = self.saved().await;
            if work.attempt_count == self.attempts && work.status == WorkStatus::Blocked {
                break;
            }
            assert!(
                Instant::now() < deadline,
                "attempt {} never ended: {work:?}",
                self.attempts
            );
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        assert!(
            self.script.implementer.lock().unwrap().is_empty(),
            "the attempt ended early"
        );
        assert!(self.script.reviewer.lock().unwrap().is_empty(), "nothing was reviewed");
        let starts = self.script.starts.lock().unwrap();
        assert_eq!(starts.len(), self.attempts as usize);
        starts.last().unwrap().clone()
    }

    async fn saved(&self) -> Work {
        self.ctx.store.works().get(&self.work.id).await.unwrap()
    }

    async fn unfinished(&self) -> UnfinishedAttempt {
        self.saved().await.unfinished_attempt.unwrap()
    }

    async fn bundles(&self) -> Vec<Bundle> {
        self.ctx.store.bundles().list_by_work_id(&self.work.id).await.unwrap()
    }

    fn branch(&self, attempt: u32) -> String {
        format!("loopr/wk-{}-{attempt}", self.work.id)
    }
}

impl Drop for Rig {
    /// The run directory is under the real home folder.
    fn drop(&mut self) {
        let run = telemetry::session_run_dir(&self.ctx.session_id, &self.ctx.target_slug, &self.ctx.process_id);
        let _ = std::fs::remove_dir_all(run.unwrap().join("work").join(self.work.id.as_ref()));
    }
}

async fn daemon(target: &Path, script: Script, customize: impl FnOnce(&mut Config)) -> Arc<DaemonContext<Script>> {
    let mut config = Config::default();
    config.audit.enabled = false;
    config.tools.sandbox = SandboxMode::Off;
    config.integrator.require_validation = false;
    customize(&mut config);
    build_context(
        target.to_path_buf(),
        SessionId::parse("20260422-000000").unwrap(),
        "-test-unfinished-attempt".to_string(),
        ProcessId::parse("pc-undone").unwrap(),
        0,
        script,
        config,
        false,
        Arc::new(Mutex::new(ProcessSnapshot::new("test-stub-model"))),
        test_trace(target),
    )
    .await
    .unwrap()
}

/// The section of a prompt that says why the last attempts did not pass.
fn why(start: &Start) -> &str {
    let (_, rest) = start
        .prompt
        .split_once("\n## Why The Last Attempt Did Not Pass\n")
        .unwrap();
    rest.split("\n## ").next().unwrap()
}

fn assert_clean(start: &Start, told: &str) {
    assert_eq!((start.git_status.as_str(), &start.a), ("", &None), "{}", start.prompt);
    assert!(start.prompt.contains(told), "{told}: {}", start.prompt);
}

const NEW_A: &str = "?? src/a.txt";

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn unfinished_attempt_hands_its_edits_to_the_next_one() {
    let mut rig = Rig::new(|_| {}).await;
    let first = rig
        .attempt(
            vec![ask(&[write("src/a.txt", "one\n")]), Err("the line went dead")],
            None,
        )
        .await;
    assert!(!first.prompt.contains("Why The Last Attempt") && !first.prompt.contains("Prior Attempt's Work"));

    let second = rig.attempt(vec![Err("again")], None).await;
    assert_eq!(second.git_status, NEW_A, "there, and not committed");
    assert_eq!(second.commits, "");
    assert_eq!(second.a.as_deref(), Some("one\n"));
    assert!(why(&second).starts_with("    The last attempt ended before it proposed a Bundle:\n        "));
    assert!(why(&second).contains("the line went dead"), "{}", second.prompt);
    let told = "The changes of the last attempt, which ended before it proposed anything, are in this worktree, \
                not committed yet:\n- src/a.txt\n";
    assert!(second.prompt.contains(told), "{}", second.prompt);

    // The input of the second attempt in the trace names the branch.
    let trace = std::fs::read_to_string(test_trace_path(rig.dir.path())).unwrap();
    let mut lines = trace.lines().map(|l| serde_json::from_str::<Value>(l).unwrap());
    let input = lines
        .rfind(|l| l["data"]["stage"] == "implement" && l["data"]["event"] == "input")
        .unwrap();
    assert_eq!(
        input["data"]["input"]["prior_work"],
        json!({ "source": { "last_attempt": rig.branch(1) }, "state": { "carried": { "paths": ["src/a.txt"] } } })
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn unfinished_attempt_after_a_review_adds_its_reason_and_its_edits() {
    let mut rig = Rig::new(|_| {}).await;
    rig.attempt(vec![ask(&[write("src/a.txt", "one\n"), propose()])], Some(CHANGES))
        .await;
    let second = rig
        .attempt(
            vec![ask(&[write("src/a.txt", "two\n")]), Err("the line went dead")],
            None,
        )
        .await;
    assert_eq!(second.a.as_deref(), Some("one\n"));

    let third = rig.attempt(vec![Err("again")], None).await;
    assert_eq!((third.git_status.as_str(), third.a.as_deref()), (NEW_A, Some("two\n")));
    let told = why(&third);
    let review = told.find("a line is missing").unwrap();
    let reason = told.find("the line went dead").unwrap();
    assert!(review < reason, "{told}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn unfinished_attempt_without_edits_does_not_hide_earlier_ones() {
    let mut rig = Rig::new(|_| {}).await;
    rig.attempt(vec![ask(&[write("src/a.txt", "one\n")]), Err("first end")], None)
        .await;
    rig.attempt(vec![ask(&[bash("cat src/a.txt")]), Err("second end")], None)
        .await;
    let record = rig.unfinished().await;
    assert_eq!(record.branch_name, rig.branch(2));
    assert_eq!(record.changes.unwrap().branch_name, rig.branch(1));

    let third = rig.attempt(vec![Err("again")], None).await;
    assert_eq!((third.git_status.as_str(), third.a.as_deref()), (NEW_A, Some("one\n")));
    assert!(why(&third).contains("second end") && !why(&third).contains("first end"));
    assert!(
        third.prompt.contains("The changes of an earlier attempt, which ended"),
        "{}",
        third.prompt
    );
}

/// The number that counts is the one of the attempt that made the changes, not
/// the one of the last failure.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn unfinished_attempt_older_than_a_rejected_bundle_is_not_carried() {
    let mut rig = Rig::new(|_| {}).await;
    rig.attempt(vec![ask(&[write("src/a.txt", "one\n")]), Err("first end")], None)
        .await;
    let second = rig.attempt(vec![ask(&[propose()])], Some(REJECT)).await;
    assert_eq!(second.git_status, NEW_A);
    let third = rig.attempt(vec![Err("third end")], None).await;
    assert_clean(&third, "wrong approach");
    assert!(!why(&third).contains("first end"), "{}", why(&third));

    let fourth = rig.attempt(vec![Err("again")], None).await;
    let source = format!(
        "The changes of Bundle {} are NOT in this worktree.",
        rig.bundles().await[0].id
    );
    assert_clean(&fourth, &source);
    assert!(why(&fourth).contains("wrong approach") && why(&fourth).contains("third end"));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn unfinished_attempt_that_undid_the_carried_edits_leaves_a_clean_start() {
    let mut rig = Rig::new(|_| {}).await;
    rig.attempt(vec![ask(&[write("src/a.txt", "one\n")]), Err("first end")], None)
        .await;
    let second = rig
        .attempt(vec![ask(&[bash("rm src/a.txt")]), Err("second end")], None)
        .await;
    assert_eq!(second.git_status, NEW_A);
    let changes = rig.unfinished().await.changes.unwrap();
    assert_eq!((changes.branch_name, changes.head_commit), (rig.branch(2), None));

    let third = rig.attempt(vec![Err("again")], None).await;
    assert_clean(&third, "That attempt put everything back to the base");
    assert!(why(&third).contains("second end"));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn unfinished_attempt_before_a_done_does_not_come_back() {
    let mut rig = Rig::new(|_| {}).await;
    rig.attempt(vec![ask(&[write("src/a.txt", "one\n")]), Err("first end")], None)
        .await;
    let done = ("done", json!({ "message": "nothing to do" }));
    let second = rig
        .attempt(vec![ask(&[bash("rm src/a.txt"), done])], Some(CHANGES))
        .await;
    assert_eq!(second.git_status, NEW_A);
    assert_eq!(rig.bundles().await[0].head_commit, None);
    assert!(
        rig.unfinished().await.changes.unwrap().head_commit.is_some(),
        "still on record"
    );

    let third = rig.attempt(vec![Err("again")], None).await;
    assert_clean(&third, "That Bundle held no commit");
    assert!(why(&third).contains("a line is missing") && !why(&third).contains("first end"));
}

/// The row is what an older loopr wrote.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn unfinished_attempt_is_missing_in_an_old_row_that_still_loads() {
    let mut work = Work::new(Plan::new("unused".to_string()).id, "w".to_string());
    work.files = vec!["src/".to_string()];
    let as_before = |target: &Path, work: &Work| {
        let mut row = serde_json::to_value(work).unwrap();
        assert!(row.as_object_mut().unwrap().remove("unfinished_attempt").is_some());
        std::fs::write(target.join(".loopr/taskstore/works.jsonl"), format!("{row}\n")).unwrap();
    };
    let mut rig = Rig::with_saved(work, as_before, |_| {}).await;
    assert_eq!(rig.saved().await.unfinished_attempt, None);
    let first = rig
        .attempt(vec![ask(&[write("src/a.txt", "one\n")]), Err("first end")], None)
        .await;
    assert_clean(&first, "# Work: w");
    assert_eq!(rig.unfinished().await.branch_name, rig.branch(1));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn unfinished_attempt_without_any_changes_still_gives_its_reason() {
    let mut rig = Rig::new(|_| {}).await;
    rig.attempt(vec![Err("the line went dead")], None).await;
    assert_eq!(rig.unfinished().await.changes, None);
    let second = rig.attempt(vec![Err("again")], None).await;
    assert_clean(&second, "the line went dead");
    assert!(!second.prompt.contains("## Prior Attempt's Work"));
}

/// What cannot be kept is told, and what was kept before stays.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn unfinished_attempt_tells_what_it_could_not_hand_over() {
    let mut rig = Rig::new(|c| c.agents.implementer.max_force_propose_file_size_bytes = 100).await;
    rig.attempt(
        vec![
            ask(&[write("src/a.txt", "one\n"), write("stray.txt", "stray\n")]),
            Err("first end"),
        ],
        None,
    )
    .await;
    let second = rig
        .attempt(
            vec![ask(&[write("src/a.txt", &"long\n".repeat(50))]), Err("second end")],
            None,
        )
        .await;
    assert_eq!(second.git_status, NEW_A);
    let stray = "It also changed files outside this Work's allowed files. Those changes are not in this worktree: \
                 [\"stray.txt\"]";
    assert!(why(&second).contains(stray), "{}", why(&second));

    let third = rig.attempt(vec![Err("again")], None).await;
    assert_eq!((third.git_status.as_str(), third.a.as_deref()), (NEW_A, Some("one\n")));
    let lost = "could not be kept, so they are not in this worktree:\n        src/a.txt is 250 bytes (max 100)";
    assert!(why(&third).contains(lost), "{}", why(&third));
}

/// A later commit on the target touches the same file.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn unfinished_attempt_in_conflict_with_the_base_is_not_carried() {
    let mut rig = Rig::new(|_| {}).await;
    rig.attempt(vec![ask(&[write("src/a.txt", "one\n")]), Err("first end")], None)
        .await;
    let target = rig.dir.path().to_path_buf();
    std::fs::create_dir_all(target.join("src")).unwrap();
    std::fs::write(target.join("src/a.txt"), "of a sibling\n").unwrap();
    git(&target, &["add", "src/a.txt"]);
    git(&target, &["commit", "-q", "-m", "sibling"]);

    let second = rig.attempt(vec![Err("again")], None).await;
    assert_eq!(
        (second.git_status.as_str(), second.a.as_deref()),
        ("", Some("of a sibling\n"))
    );
    let told = "The changes of the last attempt, which ended before it proposed anything, are NOT in this worktree. \
                They conflict with changes merged since, in [\"src/a.txt\"], so this attempt starts clean.";
    assert!(second.prompt.contains(told), "{}", second.prompt);
}

fn commit() -> Tool {
    ("commit_changes", json!({ "message": "step" }))
}

fn hook(target: &Path, name: &str, body: &str) {
    use std::os::unix::fs::PermissionsExt;
    let path = target.join(".git/hooks").join(name);
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(&path, format!("#!/bin/sh\n{body}\n")).unwrap();
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
}

/// The index lock makes the last commit fail, after the agent committed the
/// carried file and removed it again.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn unfinished_attempt_that_undid_the_carried_edits_wins_over_a_failed_commit() {
    let mut rig = Rig::new(|_| {}).await;
    rig.attempt(vec![ask(&[write("src/a.txt", "one\n")]), Err("first end")], None)
        .await;
    let undo = "rm src/a.txt && touch \"$(sed 's/^gitdir: //' .git)/index.lock\"";
    let second = rig
        .attempt(vec![ask(&[commit(), bash(undo)]), Err("second end")], None)
        .await;
    assert_eq!(second.git_status, NEW_A);
    let head = git(rig.dir.path(), &["ls-tree", "-r", "--name-only", &rig.branch(2)]);
    assert_eq!(head, "src/a.txt", "the last commit did not fail");

    let third = rig.attempt(vec![Err("again")], None).await;
    assert_clean(&third, "That attempt put everything back to the base");
    assert!(!why(&third).contains("could not be kept"), "{}", why(&third));
}

/// What `taskstore sync` leaves in a new worktree, which is what the hook of
/// `loopr init` runs. The binary itself may not be installed here.
const TASKSTORE_HOOK: &str = "mkdir -p .taskstore && cd .taskstore\n\
    [ -e .gitignore ] || echo taskstore.db > .gitignore\n\
    [ -e .version ] || echo 1 > .version\n\
    echo x > taskstore.db";

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn unfinished_attempt_is_not_blamed_for_the_files_of_the_taskstore_hook() {
    let mut rig = Rig::new(|_| {}).await;
    let target = rig.dir.path().to_path_buf();
    hook(&target, "post-checkout", TASKSTORE_HOOK);
    let first = rig
        .attempt(vec![ask(&[write("src/a.txt", "one\n")]), Err("first end")], None)
        .await;
    assert_eq!(first.git_status, "");
    assert!(!rig.unfinished().await.reason.contains(".taskstore"));
    let trace = std::fs::read_to_string(test_trace_path(&target)).unwrap();
    let mut lines = trace.lines().map(|l| serde_json::from_str::<Value>(l).unwrap());
    let attempt = lines.rfind(|l| l["kind"] == "attempt").unwrap();
    assert_eq!(attempt["data"]["created"], json!(["src/a.txt"]));
    assert_eq!(attempt["data"]["left_out"], json!([]));
    let patch = attempt["data"]["patch"].as_str().unwrap();
    assert!(patch.contains("src/a.txt") && !patch.contains(".taskstore"), "{patch}");

    // A carry that ends in a conflict has to leave a clean worktree.
    std::fs::create_dir_all(target.join("src")).unwrap();
    std::fs::write(target.join("src/a.txt"), "of a sibling\n").unwrap();
    git(&target, &["add", "src/a.txt"]);
    git(&target, &["commit", "-q", "-m", "sibling"]);
    let second = rig.attempt(vec![Err("again")], None).await;
    assert_eq!(second.git_status, "");
    assert_eq!(second.a.as_deref(), Some("of a sibling\n"));
}

/// `cargo test` sets `CARGO_MANIFEST_DIR`, so the test has a key without
/// changing its own environment while other tests run.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn unfinished_attempt_does_not_hold_the_key_that_a_git_hook_prints() {
    let key = std::env::var("CARGO_MANIFEST_DIR").unwrap();
    let mut rig = Rig::new(|c| c.llm.api_key_env = "CARGO_MANIFEST_DIR".to_string()).await;
    hook(
        rig.dir.path(),
        "pre-commit",
        "env | grep -E '^(PATH|CARGO_MANIFEST_DIR)=' | cut -c1-200 >&2; exit 1",
    );
    // The commit that failed is a result that the model gets back.
    rig.attempt(
        vec![ask(&[write("src/a.txt", "one\n"), commit()]), Err("first end")],
        None,
    )
    .await;
    let second = rig.attempt(vec![Err("again")], None).await;

    let trace = std::fs::read_to_string(test_trace_path(rig.dir.path())).unwrap();
    let work = std::fs::read_to_string(rig.dir.path().join(".loopr/taskstore/works.jsonl")).unwrap();
    assert!(trace.contains("PATH="), "the hook did not run: {trace}");
    for text in [&trace, &work, &second.prompt] {
        assert!(!text.contains("CARGO_MANIFEST_DIR"), "{text}");
        assert!(!text.contains(&key), "{text}");
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn unfinished_attempt_whose_replies_were_cut_off_tells_the_limit() {
    let mut rig = Rig::new(|_| {}).await;
    rig.attempt(vec![cut_off(), cut_off(), cut_off(), cut_off()], None)
        .await;
    let second = rig.attempt(vec![Err("again")], None).await;
    let told = why(&second);
    assert!(told.contains("cut off at the limit of 20000 output tokens"), "{told}");
    assert!(told.contains("4 replies in a row"), "{told}");
}
