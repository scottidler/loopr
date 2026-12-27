//! Can the tests of a Bundle fail? A weak one goes back to the Implementer, and
//! the next review applies the same edit again, through the real daemon.

#![allow(clippy::unwrap_used)]

mod common;

use std::collections::VecDeque;
use std::path::Path;
use std::process::Command;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use domain::{
    AcceptanceCriteria, BreakOutcome, Bundle, BundleStatus, Plan, PlanRule, Review, RuleStatus, Work, WorkId,
    WorkStatus,
};
use ipc::MethodName;
use llm::{
    CallContext, FatalReason, LlmClient, LlmError, Message, MessageContent, ToolCall, ToolSchema, Turn, Usage, asks,
};
use loopr::config::Config;
use loopr::daemon::{DaemonContext, DaemonHandle, build_context, serve_core};
use loopr::transport::{ClientTimeouts, IpcClient};
use serde_json::{Value, json};
use store::{Store, WorkHistory};
use telemetry::digest::process::ProcessSnapshot;
use telemetry::{ProcessId, SessionId};
use tempfile::TempDir;
use tokio::task::JoinHandle;
use tools::SandboxMode;

use common::{init_git_repo, test_trace};

const LONG_ENOUGH: Duration = Duration::from_secs(20);
const ACCEPT: &str = r#"{"kind":"accept","summary":"fine","evidence":[{"criterion":1,"sources":[{"run":1}]}]}"#;

const CODE: &str = "pub fn two() -> u8 { 2 }\n";
/// The test notices the behaviour only when its body is `strong`.
const CHECK: &str = "\
if grep -qs strong tests/two.rs && ! grep -q '{ 2 }' src/two.rs; then
  echo 'test two_is_two ... FAILED'
  exit 1
fi
";
const WEAK: &str = "#[test]\nfn two_is_two() { weak }\n";
const STRONG: &str = "#[test]\nfn two_is_two() { strong }\n";

/// One test that the checks notice, one that they do not, and one whose break
/// cannot be applied.
const THREE: &str = "#[test]\nfn two_is_two() { strong }\n#[test]\nfn never_fails() {}\n#[test]\nfn lost_edit() {}\n";

// ---------- The model ----------

/// What each attempt leaves in `tests/two.rs`, and what the Reviewer answers to
/// each request for breaks. The Reviewer accepts everything.
#[derive(Clone, Default)]
struct Model {
    attempts: Arc<Mutex<VecDeque<Option<&'static str>>>>,
    lists: Arc<Mutex<VecDeque<Value>>>,
    /// The first message of each attempt.
    prompts: Arc<Mutex<Vec<String>>>,
    asked: Arc<Mutex<Vec<String>>>,
}

fn first_text(messages: &[Message]) -> String {
    match messages.first().and_then(|m| m.content.first()) {
        Some(MessageContent::Text { text }) => text.clone(),
        _ => panic!("a message without text"),
    }
}

impl LlmClient for Model {
    async fn complete_with_tool(
        &self,
        _: &str,
        user: &str,
        tool: ToolSchema,
        _: Option<&str>,
    ) -> Result<(ToolCall, Usage), LlmError> {
        self.asked.lock().unwrap().push(user.to_string());
        let input = self.lists.lock().unwrap().pop_front().ok_or_else(|| LlmError::Fatal {
            reason: FatalReason::BadRequest("one list too many was asked for".to_string()),
        })?;
        let call = ToolCall {
            tool_name: tool.name,
            input,
        };
        Ok((call, Usage::default()))
    }

    async fn complete_free(&self, _: &str, _: &[Message], _: Option<&str>) -> Result<(String, Usage), LlmError> {
        let reply = match CallContext::current().role.as_deref() {
            Some("reviewer") => ACCEPT.to_string(),
            _ => json!([{"action": "done", "summary": "waiting"}]).to_string(),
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
        self.prompts.lock().unwrap().push(first_text(messages));
        let Some(test) = self.attempts.lock().unwrap().pop_front() else {
            return Err(LlmError::Fatal {
                reason: FatalReason::BadRequest("no more attempts".to_string()),
            });
        };
        let change = match test {
            Some(text) => ("write", json!({"path": "tests/two.rs", "content": text})),
            None => ("bash", json!({"command": "rm tests/two.rs"})),
        };
        let turn = asks([
            ("write", json!({"path": "notes.txt", "content": "notes"})),
            change,
            ("bash", json!({"command": "sh check.sh"})),
            ("propose_bundle", json!({"claims": ["two is two"]})),
        ]);
        Ok((turn, Usage::default()))
    }

    fn model(&self) -> &str {
        "does-as-told"
    }
}

fn the_break() -> Value {
    json!({ "breaks": [{
        "test": "two_is_two",
        "behaviour": "two returns 2",
        "file": "src/two.rs",
        "old": "{ 2 }",
        "new": "{ 3 }",
    }] })
}

// ---------- The daemon ----------

struct Daemon {
    dir: TempDir,
    ctx: Arc<DaemonContext<Model>>,
    handle: DaemonHandle,
    served: JoinHandle<()>,
    work_id: WorkId,
    model: Model,
}

fn git(repo: &Path, args: &[&str]) {
    let out = Command::new("git").arg("-C").arg(repo).args(args).output().unwrap();
    assert!(
        out.status.success(),
        "git {args:?}: {}",
        String::from_utf8_lossy(&out.stderr)
    );
}

impl Daemon {
    /// On a Plan with one Work, which waits for its next attempt.
    async fn start(attempts: u32, customize: impl FnOnce(&mut Config)) -> Self {
        Self::start_with_rules(attempts, Vec::new(), customize).await
    }

    async fn start_with_rules(attempts: u32, rules: Vec<PlanRule>, customize: impl FnOnce(&mut Config)) -> Self {
        let dir = TempDir::new().unwrap();
        let repo = dir.path();
        init_git_repo(repo);
        std::fs::write(repo.join(".git/info/exclude"), ".loopr/\n.taskstore/\n").unwrap();
        std::fs::create_dir_all(repo.join("src")).unwrap();
        std::fs::write(repo.join("src/two.rs"), CODE).unwrap();
        std::fs::write(repo.join("check.sh"), CHECK).unwrap();
        git(repo, &["add", "-A"]);
        git(repo, &["commit", "-q", "-m", "base"]);
        let mut plan = Plan::new("- two is two".to_string());
        let branch = domain::own_plan_branch(&plan.id);
        git(repo, &["branch", &branch]);
        plan.branch = Some(branch);
        let mut work = Work::new(plan.id.clone(), "Test two".to_string());
        work.rules = rules;
        work.acceptance_criteria = AcceptanceCriteria::from_texts(vec!["two is tested".to_string()]);
        work.files = vec!["tests/two.rs".to_string(), "notes.txt".to_string()];
        (work.status, work.attempt_count) = (WorkStatus::Blocked, attempts);
        let store = Store::open(repo).await.unwrap();
        store.plans().create(plan).await.unwrap();
        store.works().create(work.clone()).await.unwrap();
        store.close().await.unwrap();

        let model = Model::default();
        let mut config = Config::default();
        config.audit.enabled = false;
        config.tools.sandbox = SandboxMode::Off;
        config.agents.director.poll_interval_secs = 0;
        config.agents.director.idle_interval_secs = 0;
        config.agents.director.needs_operator_grace_iters = u32::MAX;
        config.agents.reviewer.check_commands = vec!["sh check.sh".to_string()];
        config.integrator.require_validation = false;
        customize(&mut config);
        let ctx = build_context(
            repo.to_path_buf(),
            SessionId::parse("20260422-000000").unwrap(),
            "-test-weak-tests".to_string(),
            ProcessId::parse("pc-weak01").unwrap(),
            0,
            model.clone(),
            config,
            false,
            Arc::new(Mutex::new(ProcessSnapshot::new("test-stub-model"))),
            test_trace(repo),
        )
        .await
        .unwrap();
        let handle = DaemonHandle::from_context(&ctx);
        let serving = Arc::clone(&ctx);
        let served = tokio::spawn(async move { drop(serve_core(serving).await.unwrap()) });
        let start = Instant::now();
        while tokio::net::UnixStream::connect(handle.socket_path()).await.is_err() {
            assert!(start.elapsed() < LONG_ENOUGH, "the daemon does not answer");
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        Self {
            dir,
            ctx,
            handle,
            served,
            work_id: work.id,
            model,
        }
    }

    async fn work(&self) -> Work {
        self.ctx.store.works().get(&self.work_id).await.unwrap()
    }

    /// Order the next attempt and wait for its review. Returns its Bundle.
    async fn attempt(&self, test: Option<&'static str>, lists: impl IntoIterator<Item = Value>) -> Bundle {
        let before = self.reviews().await.len();
        self.model.attempts.lock().unwrap().push_back(test);
        self.model.lists.lock().unwrap().extend(lists);
        let mut client = IpcClient::connect(self.handle.socket_path(), ClientTimeouts::default())
            .await
            .unwrap();
        client.handshake(None).await.unwrap();
        let params = json!({"work_id": self.work_id.to_string(), "target_status": "ready"});
        let answer = client.request(MethodName::WorkOverride, params).await.unwrap().0;
        assert!(answer.error.is_none(), "{:?}", answer.error);

        let start = Instant::now();
        loop {
            let work = self.work().await;
            let bundles = self.ctx.store.bundles().list_by_work_id(&self.work_id).await.unwrap();
            let newest = worktree::newest_bundle(bundles);
            let judged = |b: &Bundle| matches!(b.status, BundleStatus::Reviewed | BundleStatus::Rejected);
            if self.reviews().await.len() > before
                && matches!(work.status, WorkStatus::Blocked | WorkStatus::InReview)
                && let Some(bundle) = newest.filter(judged)
                && (bundle.status == BundleStatus::Rejected) == (work.status == WorkStatus::Blocked)
            {
                assert!(self.model.lists.lock().unwrap().is_empty(), "a list was not asked for");
                return bundle;
            }
            assert!(start.elapsed() < LONG_ENOUGH, "no verdict; the Work is {work:?}");
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    }

    async fn reviews(&self) -> Vec<Review> {
        self.ctx.store.list_reviews_by_work(&self.work_id).await.unwrap()
    }

    async fn last_review(&self) -> Review {
        self.reviews().await.pop().unwrap()
    }

    async fn stop(self) {
        self.handle.shutdown();
        tokio::time::timeout(LONG_ENOUGH, self.served)
            .await
            .expect("the daemon ends")
            .unwrap();
        drop(self.dir);
    }
}

// ---------- The tests ----------

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_weak_test_goes_back_with_the_edit_and_the_fixed_one_is_accepted() {
    let daemon = Daemon::start(0, |_| {}).await;
    let first = daemon.attempt(Some(WEAK), [the_break()]).await;
    assert_eq!(first.status, BundleStatus::Rejected);
    assert_eq!(daemon.last_review().await.breaks[0].outcome, BreakOutcome::Weak);

    let second = daemon.attempt(Some(STRONG), []).await;
    let prompt = daemon.model.prompts.lock().unwrap()[1].clone();
    assert!(prompt.contains("two returns 2"), "{prompt}");
    let edit = "All checks pass with this edit:\n```\n--- a/src/two.rs\n+++ b/src/two.rs\n@@ -1,1 +1,1 @@\n\
                -pub fn two() -> u8 { 2 }\n+pub fn two() -> u8 { 3 }\n```\n";
    assert!(prompt.contains(&edit.replace('\n', "\n    ")), "{prompt}");
    assert_eq!(second.status, BundleStatus::Reviewed);
    let review = daemon.last_review().await;
    assert_eq!(
        (review.summary.as_str(), review.breaks[0].outcome),
        ("fine", BreakOutcome::Caught)
    );
    assert_eq!(
        daemon.model.asked.lock().unwrap().len(),
        1,
        "the edit is not chosen again"
    );
    let runs = daemon.ctx.store.check_runs().list_by_bundle(&second.id).await.unwrap();
    assert_eq!(runs.len(), 1, "the run of the break is no check run");
    assert!(domain::decide_accept(&[review], &runs).is_accept());
    daemon.stop().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_untested_goal_is_a_warning_beside_a_weak_test_and_does_not_block_alone() {
    let rule = PlanRule {
        number: 1,
        text: "two is never three".to_string(),
        heading: "Goals".to_string(),
    };
    let daemon = Daemon::start_with_rules(0, vec![rule], |_| {}).await;
    let untested = || json!([{ "rule": "[1]", "status": "untested", "why": "nobody passes a three" }]);
    let mut reply = the_break();
    reply["rules"] = untested();
    let first = daemon.attempt(Some(WEAK), [reply]).await;
    assert_eq!(first.status, BundleStatus::Rejected);

    let only_rules = json!({ "breaks": [], "rules": untested() });
    let second = daemon.attempt(Some(STRONG), [only_rules]).await;
    let prompt = daemon.model.prompts.lock().unwrap()[1].clone();
    let warning = "[warning] no test protects [1] (Goals) two is never three\n";
    assert!(prompt.contains(warning), "{prompt}");
    assert!(prompt.contains("nobody passes a three"), "{prompt}");
    assert_eq!(second.status, BundleStatus::Reviewed);
    let review = daemon.last_review().await;
    assert_eq!(review.rules[0].status, Some(RuleStatus::Untested));
    assert_eq!(review.summary, "fine");
    daemon.stop().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_deleted_weak_test_is_not_accepted_and_a_withdrawn_break_is_kept_with_its_reason() {
    let daemon = Daemon::start(0, |_| {}).await;
    daemon.attempt(Some(WEAK), [the_break()]).await;
    let none = || json!({ "breaks": [] });
    let deleted = daemon.attempt(None, [none(), none()]).await;
    assert_eq!(deleted.status, BundleStatus::Rejected);
    let reason = daemon.work().await.blocked_reason.unwrap();
    assert!(reason.contains("`two_is_two` is gone"), "{reason}");

    let withdraw = json!({ "breaks": [], "withdrawn": [{ "test": "two_is_two", "reason": "nobody reads it" }] });
    let third = daemon.attempt(Some(WEAK), [withdraw]).await;
    assert_eq!(third.status, BundleStatus::Reviewed);
    let review = daemon.last_review().await;
    assert_eq!(review.breaks[0].withdrawn.as_deref(), Some("nobody reads it"));
    assert_eq!(
        review.summary,
        "fine [the break of `two_is_two` was withdrawn: nobody reads it]"
    );
    daemon.stop().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn only_the_attempt_that_max_work_attempts_ends_with_may_have_a_new_green_break() {
    let daemon = Daemon::start(1, |config| config.agents.director.max_work_attempts = 2).await;
    let last = daemon.attempt(Some(WEAK), [the_break()]).await;
    assert_eq!(
        (last.status, daemon.work().await.attempt_count),
        (BundleStatus::Reviewed, 2)
    );
    let review = daemon.last_review().await;
    assert_eq!(review.breaks[0].outcome, BreakOutcome::Weak);
    assert!(
        review.summary.contains("`two_is_two` stays green"),
        "{}",
        review.summary
    );
    daemon.stop().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn without_check_commands_the_accept_stands_and_the_review_says_why() {
    let daemon = Daemon::start(0, |config| config.agents.reviewer.check_commands.clear()).await;
    let bundle = daemon.attempt(Some(WEAK), []).await;
    assert_eq!(bundle.status, BundleStatus::Reviewed);
    let review = daemon.last_review().await;
    assert_eq!((review.summary.as_str(), review.breaks.len()), ("fine", 0));
    assert_eq!(
        review.breaks_notes,
        ["no break was applied, because `check-commands` is empty"]
    );
    assert!(daemon.model.asked.lock().unwrap().is_empty());
    daemon.stop().await;
}

fn three_breaks() -> Value {
    let brk = |test: &str, old: &str, new: &str| json!({ "test": test, "behaviour": format!("what {test} is about"), "file": "src/two.rs", "old": old, "new": new });
    json!({ "breaks": [
        brk("two_is_two", "{ 2 }", "{ 3 }"),
        brk("never_fails", "pub fn two", "pub fn too"),
        brk("lost_edit", "not in the file", "x"),
    ] })
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_review_shows_every_outcome_in_the_summary_the_trace_and_loopr_show() {
    let daemon = Daemon::start(0, |_| {}).await;
    let again = json!({ "breaks": [] });
    let bundle = daemon.attempt(Some(THREE), [three_breaks(), again]).await;
    assert_eq!(bundle.status, BundleStatus::Rejected);

    let path = daemon
        .dir
        .path()
        .join(format!(".loopr/records/bundles/{}/summary.md", bundle.id));
    let summary = std::fs::read_to_string(path).unwrap();
    let weak = "### Blocked\n- `never_fails` in `tests/two.rs`: what never_fails is about\n  \
                All checks pass with this edit of `src/two.rs`:\n  ```\n  -pub fn two\n  +pub fn too\n  ```\n";
    assert!(summary.contains("1 blocked the accept, 2 did not.\n"), "{summary}");
    assert!(summary.contains(weak), "{summary}");
    let unclear = "### Did not block: unclear\n- `lost_edit` in `tests/two.rs`: the edit was not applied";
    assert!(summary.contains(unclear), "{summary}");
    assert!(
        summary.contains("### Did not block: caught\n- `two_is_two` in `tests/two.rs`\n"),
        "{summary}"
    );

    let kinds: Vec<String> = std::fs::read_to_string(common::test_trace_path(daemon.dir.path()))
        .unwrap()
        .lines()
        .map(|line| serde_json::from_str::<Value>(line).unwrap())
        .filter(|line| line["kind"] == "check" || line["kind"] == "break")
        .map(|line| {
            format!(
                "{} {}",
                line["kind"].as_str().unwrap(),
                line["data"]["outcome"].as_str().unwrap_or("")
            )
        })
        .collect();
    assert_eq!(kinds, ["check ", "break caught", "break weak"]);

    let mut client = IpcClient::connect(daemon.handle.socket_path(), ClientTimeouts::default())
        .await
        .unwrap();
    client.handshake(None).await.unwrap();
    let answer = client
        .request(MethodName::RecordGet, json!({"id": bundle.id.to_string()}))
        .await
        .unwrap()
        .0;
    let record = answer.result.unwrap();
    assert_eq!(record["record"]["bundle"]["id"], bundle.id.to_string());
    let breaks = record["record"]["last_review"]["breaks"].as_array().unwrap();
    assert_eq!(breaks.len(), 3, "{record}");
    daemon.stop().await;
}

/// The check waits in its first run on broken code, until `go` is there.
struct Gate(TempDir);

impl Gate {
    fn new() -> Self {
        let dir = TempDir::new().unwrap();
        let at = dir.path().display();
        let script = format!(
            "if ! grep -q '{{ 2 }}' src/two.rs && mkdir {at}/began 2>/dev/null; then\n  i=0\n  \
             while [ ! -e {at}/go ] && [ $i -lt 1000 ]; do sleep 0.01; i=$((i+1)); done\nfi\nsh check.sh\n"
        );
        std::fs::write(dir.path().join("check.sh"), script).unwrap();
        Self(dir)
    }

    fn command(&self) -> String {
        format!("sh {}/check.sh", self.0.path().display())
    }

    async fn began(&self) {
        let start = Instant::now();
        while !self.0.path().join("began").exists() {
            assert!(start.elapsed() < LONG_ENOUGH, "no break was applied");
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    }

    fn open(&self) {
        std::fs::write(self.0.path().join("go"), "").unwrap();
    }
}

impl Daemon {
    /// One more review of the only Bundle, as the Director's sweep starts it.
    async fn review_again(&self) -> (Bundle, JoinHandle<()>) {
        let mut bundles = self.ctx.store.bundles().list_by_work_id(&self.work_id).await.unwrap();
        let bundle = bundles.pop().unwrap();
        let review = Arc::clone(&self.ctx).spawn_reviewer_for_bundle(bundle.clone());
        (bundle, tokio::spawn(review))
    }

    async fn no_reviewer_is_left(&self) {
        let start = Instant::now();
        while !self.ctx.reviewer_bundle_ids.read().unwrap().is_empty() {
            assert!(start.elapsed() < LONG_ENOUGH, "a reviewer is still there");
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    }
}

async fn ended(task: JoinHandle<()>) {
    let _ = tokio::time::timeout(LONG_ENOUGH, task).await.expect("the review ends");
}

/// The first one has its break in place when the second one begins. Without an
/// owner, the second one takes that break for the leftover of a killed review.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn two_reviews_of_one_bundle_never_share_its_checkout() {
    #[derive(Debug, Clone, Copy, PartialEq)]
    enum Cancelled {
        None,
        First,
        Second,
    }
    for cancelled in [Cancelled::None, Cancelled::First, Cancelled::Second] {
        let gate = Gate::new();
        let daemon = Daemon::start(0, |c| c.agents.reviewer.check_commands = vec![gate.command()]).await;
        let lists = match cancelled {
            // The review that takes over asks for its own list.
            Cancelled::First => vec![the_break(), the_break()],
            _ => vec![the_break()],
        };
        let reviews = daemon.attempt(Some(STRONG), lists);
        let orders = async {
            gate.began().await;
            let (stale, second) = daemon.review_again().await;
            assert_eq!(stale.status, BundleStatus::Triaged);
            if cancelled == Cancelled::Second {
                second.abort();
            }
            ended(second).await;
            assert!(
                daemon.reviews().await.is_empty(),
                "{cancelled:?}: the second one waits for nothing"
            );
            if cancelled == Cancelled::First {
                daemon.ctx.reviewer_tasks.lock().await.abort_all();
                daemon.no_reviewer_is_left().await;
                let checkout = daemon.dir.path().join(format!(".loopr/worktrees/{}-1", daemon.work_id));
                assert_eq!(std::fs::read_to_string(checkout.join("src/two.rs")).unwrap(), CODE);
                ended(daemon.review_again().await.1).await;
            }
            gate.open();
            stale
        };
        let (bundle, stale) = tokio::join!(reviews, orders);
        assert_eq!(bundle.status, BundleStatus::Reviewed, "{cancelled:?}");
        daemon.no_reviewer_is_left().await;

        // An order from before the end of the review, which starts only now.
        ended(tokio::spawn(Arc::clone(&daemon.ctx).spawn_reviewer_for_bundle(stale))).await;
        let reviews = daemon.reviews().await;
        assert_eq!(reviews.len(), 1, "{cancelled:?}");
        assert_eq!(reviews[0].breaks[0].outcome, BreakOutcome::Caught, "{cancelled:?}");
        daemon.stop().await;
    }
}
