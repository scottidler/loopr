//! The step after the accept, through `run_reviewer`: weak tests, what the next
//! review does with them, and when nothing runs.

use std::collections::VecDeque;
use std::future::Future;
use std::pin::Pin;
use std::sync::atomic::{AtomicUsize, Ordering};

use domain::{BreakOutcome, BreakResult, WorkStatus, decide_accept};
use serde_json::{Value, json};
use tokio::sync::Notify;

use super::super::breaks;
use super::*;

mod repair;
mod rules;

const CODE: &str = "\
pub fn a() -> u8 { 1 }
pub fn b() -> u8 { 2 }
pub fn c() -> u8 { 3 }
";
const CODE_FILE: &str = "src/abc.rs";
const TEST_FILE: &str = "tests/abc.rs";

/// `cargo test` on the fixture. `a_holds` notices a changed `a` when its body is
/// `strong`.
#[derive(Default)]
struct Suite {
    runs: AtomicUsize,
    /// Says that a break is in place, and never returns.
    hangs_on_a_break: Option<Arc<Notify>>,
    writes: Option<&'static str>,
    /// Every run does the same, as cargo with a lock file that is out of date.
    writes_from_the_start: bool,
}

impl CheckRunner for Suite {
    fn run<'a>(
        &'a self,
        checkout: &'a Path,
        _: &'a [String],
    ) -> Pin<Box<dyn Future<Output = Vec<CheckOutcome>> + Send + 'a>> {
        Box::pin(async move {
            let run = self.runs.fetch_add(1, Ordering::SeqCst);
            let code = std::fs::read_to_string(checkout.join(CODE_FILE)).unwrap();
            let tests = std::fs::read_to_string(checkout.join(TEST_FILE)).unwrap_or_default();
            if let (Some(broken), false) = (&self.hangs_on_a_break, code == CODE) {
                broken.notify_one();
                std::future::pending::<()>().await;
            }
            if let (Some(file), true) = (self.writes, run > 0 || self.writes_from_the_start) {
                std::fs::write(checkout.join(file), "changed by a check\n").unwrap();
            }
            let mut output = String::new();
            for line in tests.lines().filter(|line| line.contains("strong")) {
                let name = line.trim_start_matches("fn ").split('(').next().unwrap();
                let function = &name[..1];
                let number = u32::from(function.chars().next().unwrap()) - u32::from('a') + 1;
                if !code.contains(&format!("pub fn {function}() -> u8 {{ {number} }}")) {
                    output.push_str(&format!("test {name} ... FAILED\n"));
                }
            }
            vec![CheckOutcome {
                command: "cargo test".to_string(),
                exit_code: if output.is_empty() { 0 } else { 101 },
                combined_output: output,
                persisted_output_path: None,
                duration_ms: 1,
                environment_error: None,
                overruled: None,
            }]
        })
    }
}

/// Accepts, or says `verdict`, and plays its lists of breaks.
struct Model {
    verdict: String,
    lists: Mutex<VecDeque<Value>>,
    /// The message and the schema of each request for breaks.
    asked: Arc<Mutex<Vec<(String, String)>>>,
}

impl LlmClient for Model {
    async fn complete_with_tool(
        &self,
        _: &str,
        user: &str,
        tool: LlmToolSchema,
        _: Option<&str>,
    ) -> Result<(ToolCall, Usage), LlmError> {
        self.asked
            .lock()
            .unwrap()
            .push((user.to_string(), tool.input_schema.to_string()));
        let input = self
            .lists
            .lock()
            .unwrap()
            .pop_front()
            .expect("one list too many was asked for");
        let call = ToolCall {
            tool_name: tool.name,
            input,
        };
        Ok((call, Usage::default()))
    }

    async fn complete_free(&self, _: &str, _: &[Message], _: Option<&str>) -> Result<(String, Usage), LlmError> {
        Ok((self.verdict.clone(), Usage::default()))
    }
}

/// The break of the function that `test` is about.
fn brk(test: &str) -> Value {
    let function = &test[..1];
    let number = u32::from(function.chars().next().unwrap()) - u32::from('a') + 1;
    json!({
        "test": test,
        "behaviour": format!("{function} is {number}"),
        "file": CODE_FILE,
        "old": format!("{{ {number} }}"),
        "new": "{ 9 }",
    })
}

fn list(breaks: impl IntoIterator<Item = Value>) -> Value {
    json!({ "breaks": breaks.into_iter().collect::<Vec<_>>() })
}

fn withdrawing(test: &str, reason: &str) -> Value {
    json!({ "breaks": [], "withdrawn": [{ "test": test, "reason": reason }] })
}

/// One Work, over all its attempts.
struct Case {
    dir: TempDir,
    base: String,
    work: Work,
    store: CollectingSink,
    last_attempt: bool,
    verdict: String,
    commands: Vec<String>,
    suite: Arc<Suite>,
}

struct Reviewed {
    result: Result<Verdict, ReviewerError>,
    asked: Vec<(String, String)>,
    /// How often the checks ran, the one before the review included.
    runs: usize,
}

impl Reviewed {
    /// The summary of the accept.
    fn accepted(&self) -> &str {
        match self.result.as_ref().unwrap() {
            Verdict::Accept { summary, .. } => summary,
            other => panic!("not accepted: {other:?}"),
        }
    }

    fn issues(&self) -> &[ReviewIssue] {
        match self.result.as_ref().unwrap() {
            Verdict::ChangeRequested { reasons, .. } => reasons,
            other => panic!("not sent back: {other:?}"),
        }
    }
}

impl Case {
    fn new() -> Self {
        let (dir, repo, _) = init_repo_with_commit();
        std::fs::create_dir_all(repo.join("src")).unwrap();
        std::fs::create_dir_all(repo.join("tests")).unwrap();
        std::fs::write(repo.join(CODE_FILE), CODE).unwrap();
        git(&repo, &["add", "-A"]);
        git(&repo, &["commit", "-q", "-m", "base"]);
        Self {
            base: git_capture(&repo, &["rev-parse", "HEAD"]),
            dir,
            work: sample_work(),
            store: CollectingSink::default(),
            last_attempt: false,
            verdict: accept("fine"),
            commands: vec!["cargo test".to_string()],
            suite: Arc::default(),
        }
    }

    fn repo(&self) -> &Path {
        self.dir.path()
    }

    fn code(&self) -> String {
        std::fs::read_to_string(self.repo().join(CODE_FILE)).unwrap()
    }

    /// Another attempt, whose test file has just these tests: name and body.
    fn attempt(&self, tests: &[(&str, &str)]) -> Bundle {
        let tests: Vec<String> = tests
            .iter()
            .map(|(name, body)| format!("#[test]\nfn {name}() {{ {body} }}\n"))
            .collect();
        std::fs::write(self.repo().join(TEST_FILE), tests.concat()).unwrap();
        self.commit()
    }

    fn commit(&self) -> Bundle {
        git(self.repo(), &["add", "-A"]);
        git(self.repo(), &["commit", "-q", "--allow-empty", "-m", "attempt"]);
        let head = git_capture(self.repo(), &["rev-parse", "HEAD"]);
        let mut bundle = triaged_bundle(self.work.id.clone(), Some(&head), Vec::new());
        bundle.base_commit = Some(self.base.clone());
        bundle
    }

    fn deps(
        &self,
        lists: impl IntoIterator<Item = Value>,
    ) -> ReviewerDeps<Model, &CollectingSink, InlineContextBuilder> {
        let llm = Model {
            verdict: self.verdict.clone(),
            lists: Mutex::new(lists.into_iter().collect()),
            asked: Arc::default(),
        };
        let config = ReviewerConfig {
            check_commands: self.commands.clone(),
            ..ReviewerConfig::default()
        };
        let repo = self.repo().to_path_buf();
        let suite: Arc<dyn CheckRunner> = Arc::<Suite>::clone(&self.suite);
        let mut deps = make_checked_deps(llm, &self.store, repo.clone(), repo, config, suite);
        deps.last_attempt = self.last_attempt;
        deps
    }

    async fn review(&self, bundle: &Bundle, lists: impl IntoIterator<Item = Value>) -> Reviewed {
        let deps = self.deps(lists);
        let before = self.suite.runs.load(Ordering::SeqCst);
        let result = run_reviewer(bundle, &self.work, &deps).await;
        assert!(deps.llm.lists.lock().unwrap().is_empty(), "a list was not asked for");
        assert_eq!(self.code(), CODE, "the code is whole again");
        let asked = deps.llm.asked.lock().unwrap().clone();
        Reviewed {
            result,
            asked,
            runs: self.suite.runs.load(Ordering::SeqCst) - before,
        }
    }

    fn last_review(&self) -> Review {
        self.store.reviews.lock().unwrap().last().unwrap().clone()
    }

    fn breaks(&self) -> Vec<(String, BreakOutcome)> {
        let breaks = self.last_review().breaks;
        breaks.into_iter().map(|b| (b.test, b.outcome)).collect()
    }

    /// A first attempt whose `b_holds` was found to be weak.
    async fn with_a_weak_test() -> Self {
        let case = Self::new();
        let first = case.attempt(&[("a_holds", "strong"), ("b_holds", "weak")]);
        let reviewed = case.review(&first, [list([brk("a_holds"), brk("b_holds")])]).await;
        assert_eq!(reviewed.issues().len(), 1);
        case
    }
}

fn named(test: &str, outcome: BreakOutcome) -> (String, BreakOutcome) {
    (test.to_string(), outcome)
}

// ---------- The first review ----------

#[tokio::test]
async fn a_weak_test_turns_the_accept_into_a_change_request() {
    let case = Case::new();
    let bundle = case.attempt(&[("a_holds", "strong"), ("b_holds", "weak")]);
    let reviewed = case.review(&bundle, [list([brk("a_holds"), brk("b_holds")])]).await;
    let [issue] = reviewed.issues() else {
        panic!("{:?}", reviewed.result)
    };
    assert_eq!(
        (issue.severity, issue.file.as_str(), issue.line),
        (Severity::Error, CODE_FILE, Some(2))
    );
    assert!(
        issue
            .message
            .contains("`b_holds` does not protect what it is about: b is 2\n"),
        "{}",
        issue.message
    );
    let edit = "All checks pass with this edit:\n```\n--- a/src/abc.rs\n+++ b/src/abc.rs\n@@ -2,1 +2,1 @@\n\
                -pub fn b() -> u8 { 2 }\n+pub fn b() -> u8 { 9 }\n```\n";
    assert!(issue.message.contains(edit), "{}", issue.message);

    let review = case.last_review();
    assert_eq!(
        case.breaks(),
        [
            named("a_holds", BreakOutcome::Caught),
            named("b_holds", BreakOutcome::Weak)
        ]
    );
    assert_eq!(Ok(&review.verdict), reviewed.result.as_ref().map_err(|_| ()));
    assert_eq!(case.store.persisted.lock().unwrap()[0].0.status, BundleStatus::Rejected);
    let feedback = render_review_feedback(&review).unwrap();
    assert!(feedback.contains("+pub fn b() -> u8 { 9 }"), "{feedback}");
}

#[tokio::test]
async fn the_runs_of_the_breaks_are_no_check_runs() {
    let case = Case::new();
    let bundle = case.attempt(&[("a_holds", "strong")]);
    let reviewed = case.review(&bundle, [list([brk("a_holds")])]).await;
    assert_eq!(reviewed.accepted(), "fine", "a clean accept keeps its summary");
    assert_eq!(reviewed.runs, 2);
    let runs = case.store.check_runs.lock().unwrap().clone();
    assert_eq!(runs.len(), 1);
    assert!(decide_accept(&[case.last_review()], &runs).is_accept());
    assert_eq!(case.last_review().breaks[0].checks[0].exit_code, Some(101));
}

#[tokio::test]
async fn a_change_request_of_the_reviewer_stays_one_and_runs_no_break() {
    let mut case = Case::new();
    case.verdict = json!({"kind": "change_requested", "summary": "no", "reasons": [
        {"severity": "error", "file": CODE_FILE, "message": "wrong"}
    ]})
    .to_string();
    let bundle = case.attempt(&[("a_holds", "strong")]);
    let reviewed = case.review(&bundle, []).await;
    assert_eq!(reviewed.issues()[0].message, "wrong");
    assert_eq!((reviewed.runs, case.last_review().breaks.len()), (1, 0));
    assert!(case.last_review().breaks_notes.is_empty());
}

#[tokio::test]
async fn an_accept_names_how_many_breaks_are_unclear() {
    let case = Case::new();
    let bundle = case.attempt(&[("a_holds", "strong"), ("b_holds", "strong")]);
    let mut elsewhere = brk("b_holds");
    elsewhere["old"] = json!("no such text");
    let lists = [list([brk("a_holds"), elsewhere.clone()]), list([elsewhere])];
    let reviewed = case.review(&bundle, lists).await;
    assert_eq!(reviewed.accepted(), "fine [accepted, 1 of 2 breaks unclear]");
    assert_eq!(case.last_review().summary, reviewed.accepted());
}

#[tokio::test]
async fn a_bundle_of_tests_only_gets_the_code_of_the_done_works() {
    let case = Case::new();
    let mut done = sample_work();
    done.status = WorkStatus::Done;
    done.files = vec![CODE_FILE.to_string()];
    case.store.works.lock().unwrap().push(done);
    let bundle = case.attempt(&[("a_holds", "strong")]);
    let reviewed = case.review(&bundle, [list([brk("a_holds")])]).await;
    let message = &reviewed.asked[0].0;
    assert!(
        message.contains(&format!("### {CODE_FILE}\n```\n{CODE}```")),
        "{message}"
    );
    assert!(message.contains("tests/abc.rs: a_holds"), "{message}");
    assert!(!message.contains("an entry for it is ignored"), "{message}");
}

/// `propose_bundle` leaves what is outside of the Work's files in the warm
/// checkout, uncommitted. Nobody merges it, so no check may see it.
#[tokio::test]
async fn what_the_bundle_leaves_out_is_put_back_before_the_checks() {
    let case = Case::new();
    for file in ["changed.txt", "deleted.txt"] {
        std::fs::write(case.repo().join(file), "of the bundle").unwrap();
    }
    let bundle = case.attempt(&[("b_holds", "strong")]);
    // It would make `b_holds` too weak to notice anything.
    std::fs::write(case.repo().join(TEST_FILE), "fn b_holds() { weak }").unwrap();
    std::fs::write(case.repo().join("changed.txt"), "left out").unwrap();
    std::fs::remove_file(case.repo().join("deleted.txt")).unwrap();
    std::fs::write(case.repo().join("staged.txt"), "left out").unwrap();
    git(case.repo(), &["add", "changed.txt", "staged.txt"]);

    let reviewed = case.review(&bundle, [list([brk("b_holds")])]).await;
    assert_eq!(reviewed.accepted(), "fine");
    assert_eq!(case.breaks(), [named("b_holds", BreakOutcome::Caught)]);
    assert_eq!(
        git_capture(case.repo(), &["status", "--porcelain"]),
        "?? staged.txt",
        "a new file is no part of the commit, and it stays"
    );
}

/// Its checks would say nothing about the Bundle.
#[tokio::test]
async fn a_checkout_at_another_commit_is_not_judged() {
    let case = Case::new();
    let bundle = case.attempt(&[]);
    case.commit();
    let reviewed = case.review(&bundle, []).await;
    assert!(
        matches!(
            &reviewed.result,
            Err(ReviewerError::Breaks(breaks::BreaksError::WrongHead { .. }))
        ),
        "{:?}",
        reviewed.result
    );
    assert_eq!(reviewed.runs, 0);
}

#[tokio::test]
async fn what_the_checks_themselves_change_is_part_of_the_baseline() {
    let mut case = Case::new();
    let bundle = case.attempt(&[("b_holds", "strong")]);
    case.suite = Arc::new(Suite {
        writes: Some("README.md"),
        writes_from_the_start: true,
        ..Suite::default()
    });
    let reviewed = case.review(&bundle, [list([brk("b_holds")])]).await;
    assert_eq!(reviewed.accepted(), "fine");
    assert_eq!(case.breaks(), [named("b_holds", BreakOutcome::Caught)]);
}

// ---------- When nothing runs ----------

#[tokio::test]
async fn without_something_to_break_the_accept_stands_and_the_review_says_why() {
    for (case_no, why) in [
        "`check-commands` is empty",
        "the Bundle has no commit",
        "the Bundle does not say which commit it started from",
        "the Bundle adds no test",
    ]
    .into_iter()
    .enumerate()
    {
        let mut case = Case::new();
        let mut bundle = case.attempt(&[("b_holds", "weak")]);
        match case_no {
            0 => case.commands.clear(),
            1 => (bundle.head_commit, bundle.base_commit) = (None, None),
            2 => bundle.base_commit = None,
            _ => bundle = case.attempt(&[]),
        }
        let reviewed = case.review(&bundle, []).await;
        assert_eq!(reviewed.accepted(), "fine", "{why}");
        assert_eq!(reviewed.runs, usize::from(case_no != 0), "{why}");
        let review = case.last_review();
        assert!(review.breaks.is_empty(), "{why}");
        let [note] = &review.breaks_notes[..] else {
            panic!("{why}: {:?}", review.breaks_notes)
        };
        assert!(note.contains(why), "{note}");
    }
}

// ---------- When it breaks off ----------

#[tokio::test]
async fn a_checkout_that_cannot_be_trusted_or_a_reply_that_cannot_be_read_saves_no_review() {
    let mut case = Case::new();
    let bundle = case.attempt(&[("a_holds", "strong")]);
    let garbage = || json!({ "breaks": "[" });
    let reviewed = case.review(&bundle, [garbage(), garbage(), garbage(), garbage()]).await;
    assert!(
        matches!(&reviewed.result, Err(ReviewerError::EscalationNeeded(why)) if why.contains("no usable list")),
        "{:?}",
        reviewed.result
    );
    case.suite = Arc::new(Suite {
        writes: Some("README.md"),
        ..Suite::default()
    });
    let reviewed = case.review(&bundle, [list([brk("a_holds")])]).await;
    assert!(
        matches!(&reviewed.result, Err(ReviewerError::Breaks(e)) if e.to_string().contains("README.md")),
        "{:?}",
        reviewed.result
    );
    assert!(case.store.reviews.lock().unwrap().is_empty());
    assert!(case.store.persisted.lock().unwrap().is_empty());
}

/// Run a review until its break is in place, and hand it over there.
async fn stopped_in_a_break(
    case: &mut Case,
    bundle: &Bundle,
    stop: impl FnOnce(Pin<Box<dyn Future<Output = ()> + '_>>),
) {
    let broken = Arc::new(Notify::new());
    case.suite = Arc::new(Suite {
        hangs_on_a_break: Some(Arc::clone(&broken)),
        ..Suite::default()
    });
    let deps = case.deps([list([brk("b_holds")])]);
    let mut review: Pin<Box<dyn Future<Output = ()> + '_>> = Box::pin(async {
        let _ = run_reviewer(bundle, &case.work, &deps).await;
    });
    tokio::select! {
        () = &mut review => panic!("the review ended"),
        () = broken.notified() => {}
        () = tokio::time::sleep(std::time::Duration::from_secs(10)) => panic!("no break was applied"),
    }
    assert_ne!(case.code(), CODE);
    stop(review);
}

#[tokio::test]
async fn a_review_that_is_stopped_or_killed_in_a_break_is_repeated_on_whole_code() {
    for killed in [false, true] {
        let mut case = Case::new();
        let bundle = case.attempt(&[("b_holds", "weak")]);
        stopped_in_a_break(&mut case, &bundle, |review| {
            if killed {
                std::mem::forget(review);
            } else {
                drop(review);
            }
        })
        .await;
        assert_eq!(case.code() == CODE, !killed);
        assert!(case.store.reviews.lock().unwrap().is_empty());

        case.suite = Arc::default();
        let reviewed = case.review(&bundle, [list([brk("b_holds")])]).await;
        assert_eq!(reviewed.issues().len(), 1, "killed: {killed}");
        assert!(!reviewed.asked[0].1.contains("withdrawn"));
    }
}

// ---------- The next attempt ----------

#[tokio::test]
async fn the_next_review_runs_the_stored_breaks_and_asks_nothing() {
    let mut case = Case::with_a_weak_test().await;
    // A review without breaks in between does not end the memory.
    let verdict = std::mem::replace(&mut case.verdict, json!({"kind": "reject", "reason": "no"}).to_string());
    let second = case.attempt(&[("a_holds", "strong"), ("b_holds", "weak")]);
    case.review(&second, []).await.result.unwrap();
    case.verdict = verdict;

    let third = case.attempt(&[("a_holds", "strong"), ("b_holds", "strong")]);
    let reviewed = case.review(&third, []).await;
    assert_eq!(reviewed.accepted(), "fine");
    assert_eq!(reviewed.runs, 3);
    assert_eq!(
        case.breaks(),
        [
            named("a_holds", BreakOutcome::Caught),
            named("b_holds", BreakOutcome::Caught)
        ]
    );
}

#[tokio::test]
async fn only_a_new_test_is_asked_for() {
    let case = Case::with_a_weak_test().await;
    let second = case.attempt(&[("a_holds", "strong"), ("b_holds", "strong"), ("c_holds", "strong")]);
    let reviewed = case.review(&second, [list([brk("a_holds"), brk("c_holds")])]).await;
    assert_eq!(reviewed.accepted(), "fine");
    let message = &reviewed.asked[0].0;
    assert!(
        message.contains("are new:\n```\ntests/abc.rs: c_holds\n```"),
        "{message}"
    );
    assert!(message.contains("an entry for it is ignored"), "{message}");
    assert_eq!(reviewed.runs, 4, "the entry for `a_holds` was not run");
}

#[tokio::test]
async fn a_break_that_does_not_fit_any_more_is_asked_for_again() {
    let case = Case::with_a_weak_test().await;
    {
        let mut reviews = case.store.reviews.lock().unwrap();
        reviews[0].breaks[1].old = "{ 22 }".to_string();
    }
    let second = case.attempt(&[("a_holds", "strong"), ("b_holds", "strong")]);
    let reviewed = case.review(&second, [list([brk("b_holds")])]).await;
    let message = &reviewed.asked[0].0;
    let (_, misfits) = message.split_once("## Breaks that no longer work").unwrap();
    assert!(misfits.contains("tests/abc.rs: b_holds"), "{misfits}");
    assert!(misfits.contains("```\nb is 2\n```"), "{misfits}");
    assert!(misfits.contains("{ 22 }"), "{misfits}");
    assert_eq!(reviewed.accepted(), "fine");
}

#[tokio::test]
async fn a_break_that_is_green_again_can_be_withdrawn_with_a_reason() {
    let case = Case::with_a_weak_test().await;
    let tests = [("a_holds", "strong"), ("b_holds", "weak")];
    let second = case.attempt(&tests);
    let reviewed = case
        .review(&second, [withdrawing("tests/abc.rs: b_holds", "b is never called")])
        .await;
    let (message, schema) = &reviewed.asked[0];
    let (_, green) = message.split_once("## Breaks that are still green").unwrap();
    assert!(
        green.contains("tests/abc.rs: b_holds") && green.contains("{ 9 }"),
        "{green}"
    );
    assert!(schema.contains("withdrawn"));
    assert_eq!(
        reviewed.accepted(),
        "fine [the break of `b_holds` was withdrawn: b is never called]"
    );
    let withdrawn = |review: Review| review.breaks[1].withdrawn.clone();
    assert_eq!(withdrawn(case.last_review()).as_deref(), Some("b is never called"));

    // It stays withdrawn, for example after a failed integration.
    let third = case.attempt(&tests);
    assert!(case.review(&third, []).await.accepted().contains("was withdrawn"));
    assert_eq!(withdrawn(case.last_review()).as_deref(), Some("b is never called"));
}

#[tokio::test]
async fn a_break_that_is_green_again_blocks_without_a_reason() {
    let mut case = Case::with_a_weak_test().await;
    // Also in the last attempt: the author knew of it.
    case.last_attempt = true;
    let second = case.attempt(&[("a_holds", "strong"), ("b_holds", "weak")]);
    let reviewed = case.review(&second, [withdrawing("b_holds", " ")]).await;
    assert_eq!(reviewed.issues().len(), 1);
}

#[tokio::test]
async fn the_first_green_cannot_be_withdrawn() {
    let case = Case::new();
    let bundle = case.attempt(&[("b_holds", "weak")]);
    let mut reply = withdrawing("b_holds", "it does nothing");
    reply["breaks"] = json!([brk("b_holds")]);
    let reviewed = case.review(&bundle, [reply]).await;
    assert_eq!(reviewed.issues().len(), 1);
    assert!(!reviewed.asked[0].1.contains("withdrawn"));
    assert_eq!(case.last_review().breaks[0].withdrawn, None);

    // `a_holds` could fail in the first attempt, so its break is green for the
    // first time in the second.
    let case = Case::with_a_weak_test().await;
    let second = case.attempt(&[("a_holds", "weak"), ("b_holds", "weak")]);
    let withdraw = |test: &str| json!({ "test": test, "reason": "it does nothing" });
    let reply = json!({ "breaks": [], "withdrawn": [withdraw("a_holds"), withdraw("b_holds")] });
    let reviewed = case.review(&second, [reply]).await;
    let [issue] = reviewed.issues() else { panic!() };
    assert!(issue.message.contains("`a_holds`"), "{}", issue.message);
}

/// The Review is saved before the Bundle. After a crash between the two, the
/// same Bundle is reviewed again, and the author had no try at it.
#[tokio::test]
async fn a_repeated_review_of_the_same_bundle_is_no_later_attempt() {
    let mut case = Case::new();
    let bundle = case.attempt(&[("b_holds", "weak")]);
    *case.store.stale_once.lock().unwrap() = true;
    let crashed = case.review(&bundle, [list([brk("b_holds")])]).await;
    assert!(matches!(crashed.result, Err(ReviewerError::Update(_))));
    assert_eq!(case.last_review().breaks.len(), 1);

    let reviewed = case.review(&bundle, []).await;
    assert_eq!(reviewed.issues().len(), 1, "nothing is offered for withdrawal");
    // And in the last attempt it still is the first green one.
    case.last_attempt = true;
    let reviewed = case.review(&bundle, []).await;
    assert!(reviewed.accepted().contains("`b_holds` stays green"));
}

#[tokio::test]
async fn a_first_green_break_in_the_last_attempt_is_named_and_does_not_block() {
    let mut case = Case::new();
    case.last_attempt = true;
    let bundle = case.attempt(&[("a_holds", "strong"), ("b_holds", "weak")]);
    let reviewed = case.review(&bundle, [list([brk("a_holds"), brk("b_holds")])]).await;
    assert_eq!(
        reviewed.accepted(),
        "fine [`b_holds` stays green without its behaviour, which does not block in the last attempt]"
    );
    assert_eq!(case.breaks()[1], named("b_holds", BreakOutcome::Weak));
}

// ---------- A weak test that is gone ----------

#[tokio::test]
async fn deleting_a_weak_test_is_not_accepted() {
    for last_attempt in [false, true] {
        let mut case = Case::with_a_weak_test().await;
        case.last_attempt = last_attempt;
        let second = case.attempt(&[("a_holds", "strong")]);
        let reviewed = case.review(&second, [list([]), list([])]).await;
        let (message, schema) = &reviewed.asked[0];
        let (_, lost) = message.split_once("## Behaviours that lost their test").unwrap();
        assert!(
            lost.contains("tests/abc.rs: b_holds") && lost.contains("b is 2"),
            "{lost}"
        );
        assert!(schema.contains("replaces"));
        assert!(
            reviewed.asked[1]
                .0
                .contains("No entry with an edit has it in `replaces`")
        );
        let [issue] = reviewed.issues() else { panic!() };
        assert!(issue.message.contains("`b_holds` is gone"), "{}", issue.message);
        assert!(issue.message.contains("b is 2"), "{}", issue.message);
        assert_eq!(
            case.breaks()[1],
            named("b_holds", BreakOutcome::Weak),
            "the next review knows of it"
        );
    }
}

fn replacing(test: &str, old: &str) -> Value {
    let mut entry = brk(test);
    entry["replaces"] = json!(old);
    entry
}

#[tokio::test]
async fn a_renamed_test_answers_for_the_old_one_only_when_it_can_fail() {
    for (body, outcome) in [("strong", BreakOutcome::Caught), ("weak", BreakOutcome::Weak)] {
        let case = Case::with_a_weak_test().await;
        let second = case.attempt(&[("a_holds", "strong"), ("b_is_two", body)]);
        let mut lists = vec![list([replacing("b_is_two", "tests/abc.rs: b_holds")])];
        if outcome == BreakOutcome::Weak {
            // It is offered for withdrawal.
            lists.push(list([]));
        }
        let reviewed = case.review(&second, lists).await;
        assert_eq!(
            case.breaks(),
            [named("a_holds", BreakOutcome::Caught), named("b_is_two", outcome)]
        );
        match outcome {
            BreakOutcome::Caught => assert_eq!(reviewed.accepted(), "fine"),
            _ => assert!(reviewed.issues()[0].message.contains("`b_is_two`")),
        }
    }
}

/// The author knows that edit already, so the rules for a second green break
/// hold: also in the last attempt it blocks, and it can be withdrawn.
#[tokio::test]
async fn a_renamed_weak_test_with_the_same_green_edit_can_be_withdrawn() {
    let renamed = || replacing("b_is_two", "tests/abc.rs: b_holds");
    let tests = [("a_holds", "strong"), ("b_is_two", "weak")];
    // The entry comes in the first reply, or only in the second one.
    for first in [vec![list([renamed()])], vec![list([]), list([renamed()])]] {
        for reason in ["b is never called", ""] {
            let mut case = Case::with_a_weak_test().await;
            case.last_attempt = true;
            let second = case.attempt(&tests);
            let lists = first.iter().cloned().chain([withdrawing("b_is_two", reason)]);
            let reviewed = case.review(&second, lists).await;
            let (message, schema) = reviewed.asked.last().unwrap();
            assert!(schema.contains("withdrawn"), "{schema}");
            assert!(message.contains("still green"), "{message}");
            if reason.is_empty() {
                assert_eq!(reviewed.issues().len(), 1);
            } else {
                assert!(
                    reviewed
                        .accepted()
                        .contains("`b_is_two` was withdrawn: b is never called")
                );
            }
        }
    }
}

#[tokio::test]
async fn a_test_that_does_not_exist_takes_over_no_behaviour() {
    let mut misfit = replacing("no_such_test", "b_holds");
    misfit["old"] = json!("no such text");
    // The first would be unclear, and the second green for the first time.
    let mut other = replacing("no_such_test", "b_holds");
    other["new"] = json!("{ 8 }");
    for entry in [misfit, other] {
        let mut case = Case::with_a_weak_test().await;
        case.last_attempt = true;
        let second = case.attempt(&[("a_holds", "strong")]);
        let lists = [list([entry.clone()]), list([entry])];
        let reviewed = case.review(&second, lists).await;
        let [issue] = reviewed.issues() else { panic!() };
        assert!(issue.message.contains("`b_holds` is gone"), "{}", issue.message);
        let again = &reviewed.asked[1].0;
        assert!(again.contains("no test `no_such_test`"), "{again}");
    }
}

/// One that is older than the Bundle, in a file that the Bundle does not touch.
#[tokio::test]
async fn an_older_test_can_take_over_a_behaviour() {
    let mut case = Case::new();
    std::fs::write(case.repo().join("tests/old.rs"), "#[test]\nfn b_old() {}\n").unwrap();
    case.base = case.commit().head_commit.unwrap();
    let first = case.attempt(&[("b_holds", "weak")]);
    case.review(&first, [list([brk("b_holds")])]).await;
    let second = case.attempt(&[]);
    let mut misfit = replacing("b_old", "b_holds");
    misfit["old"] = json!("no such text");
    let reviewed = case.review(&second, [list([misfit.clone()]), list([misfit])]).await;
    assert_eq!(reviewed.accepted(), "fine [accepted, 1 of 1 breaks unclear]");
}

/// The stored breaks of a repeated review keep the lost behaviour, and a test
/// that comes back gets its own break again.
#[tokio::test]
async fn a_deleted_test_that_comes_back_gets_its_break_again() {
    let case = Case::with_a_weak_test().await;
    let second = case.attempt(&[("a_holds", "strong")]);
    case.review(&second, [list([]), list([])]).await;
    let third = case.attempt(&[("a_holds", "strong"), ("b_holds", "strong")]);
    let reviewed = case.review(&third, []).await;
    assert_eq!(reviewed.accepted(), "fine");
    let stored: BreakResult = case.last_review().breaks[1].clone();
    assert_eq!((stored.outcome, stored.reason), (BreakOutcome::Caught, None));
}

#[tokio::test]
async fn the_review_says_which_of_its_breaks_blocked() {
    let mut case = Case::new();
    let tests = [("a_holds", "strong"), ("b_holds", "weak")];
    let lists = || [list([brk("a_holds"), brk("b_holds")])];
    case.review(&case.attempt(&tests), lists()).await;
    let blocking =
        |case: &Case| -> Vec<Option<bool>> { case.last_review().breaks.iter().map(|b| b.blocking).collect() };
    assert_eq!(blocking(&case), [Some(false), Some(true)]);

    case = Case::new();
    case.last_attempt = true;
    case.review(&case.attempt(&tests), lists()).await;
    assert_eq!(case.breaks()[1], named("b_holds", BreakOutcome::Weak));
    let none = [Some(false), Some(false)];
    assert_eq!(blocking(&case), none, "a first green in the last attempt");
}
