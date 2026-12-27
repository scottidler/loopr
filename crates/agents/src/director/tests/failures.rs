//! What the model reads about a Blocked Work. The real context builder renders
//! the prompt, and the tests read what the model was sent.

use super::*;
use context::InlineContextBuilder;
use domain::{ChangedFiles, FailedAttempt, FailureCause, ReviewIssue, Role, Severity};

const SECTION: &str = "### Why these Works are Blocked";

type Deps = DirectorDeps<FakeLlm, FakeStore, InlineContextBuilder, Arc<RecordingSpawner>>;

fn deps_with(store: FakeStore, config: DirectorConfig) -> Deps {
    DirectorDeps {
        llm: FakeLlm::repeating(json!([{ "action": "done", "summary": "waiting" }]).to_string()),
        store,
        context: InlineContextBuilder::new(),
        spawner: Arc::new(RecordingSpawner::default()),
        config,
        target: std::path::PathBuf::from("/no/target"),
        shutdown: Shutdown::default(),
        operator_notify: Arc::new(Notify::new()),
        director_statuses: Default::default(),
    }
}

/// The message of one pass.
async fn asked(works: Vec<Work>, bundles: Vec<Bundle>, prepare: impl FnOnce(&FakeStore)) -> String {
    let store = FakeStore::with(works, bundles);
    prepare(&store);
    let deps = deps_with(store, fast_config());
    let mut session = DirectorSession::new(PlanId::new(), &deps.config);
    session.run_once(&deps).await.expect("pass");
    deps.llm.last_user_messages().remove(0)
}

fn failed(attempt: u32, bundle: Option<&Bundle>, cause: FailureCause, reason: &str) -> FailedAttempt {
    FailedAttempt {
        attempt,
        bundle_id: bundle.map(|b| b.id.clone()),
        implementer_run: None,
        cause,
        reason: reason.to_string(),
        changed_files: ChangedFiles::none(),
        guidance: None,
    }
}

fn blocked(entries: Vec<FailedAttempt>) -> Work {
    let mut work = make_work(PlanId::new(), "the lock file", WorkStatus::Blocked);
    work.attempt_count = entries.len() as u32;
    work.blocked_cause = entries.last().map(|e| e.cause.clone());
    work.failed_attempts = entries;
    work
}

fn review(bundle: &Bundle, round: u32, verdict: Verdict) -> Review {
    let (summary, reasons) = match &verdict {
        Verdict::Accept { summary, .. } => (summary.clone(), Vec::new()),
        Verdict::ChangeRequested { summary, reasons } => (summary.clone(), reasons.clone()),
        Verdict::Reject { reason } => (reason.clone(), Vec::new()),
    };
    Review::new(
        bundle.id.clone(),
        round,
        verdict,
        summary,
        reasons,
        Vec::new(),
        "m".to_string(),
    )
}

fn changes(summary: &str, issue: &str) -> Verdict {
    Verdict::ChangeRequested {
        summary: summary.to_string(),
        reasons: vec![ReviewIssue {
            severity: Severity::Error,
            file: "src/lock.rs".to_string(),
            line: Some(3),
            message: issue.to_string(),
            suggestion: None,
        }],
    }
}

fn rejected_bundle() -> Bundle {
    make_bundle(WorkId::new(), BundleStatus::Rejected)
}

/// The store caps a reason. The issue at the end of a long one is still shown.
#[tokio::test]
async fn both_rejections_are_shown_with_all_their_issues() {
    let (first, second) = (rejected_bundle(), rejected_bundle());
    let work = blocked(vec![
        failed(1, Some(&first), FailureCause::ChangesRequested, "cut short 1"),
        failed(2, Some(&second), FailureCause::Rejected, "cut short 2"),
    ]);
    let long = format!("{} and the end of the issue", "x".repeat(3000));
    let reviews = vec![
        review(&first, 1, changes("an older round", "an older issue")),
        review(&first, 2, changes("no test for the lock", &long)),
        review(
            &second,
            1,
            Verdict::Reject {
                reason: "a busy loop".to_string(),
            },
        ),
    ];
    let shown = asked(vec![work], vec![first, second], |store| {
        *store.reviews.lock().unwrap() = reviews
    })
    .await;
    let at = |text: &str| shown.find(text).unwrap_or_else(|| panic!("{text} is missing: {shown}"));
    assert!(at("Attempt 1: changes-requested") < at("no test for the lock"));
    assert!(at("no test for the lock") < at("[error] src/lock.rs:3: xxx"));
    assert!(at("and the end of the issue") < at("Attempt 2: rejected"));
    assert!(at("Attempt 2: rejected") < at("a busy loop"));
    assert!(
        !shown.contains("cut short") && !shown.contains("an older round"),
        "{shown}"
    );
}

#[tokio::test]
async fn a_failed_validation_shows_its_command_and_the_end_of_its_output() {
    let bundle = make_bundle(WorkId::new(), BundleStatus::IntegrationFailed);
    let cause = FailureCause::IntegrationFailed {
        kind: Some("validation-failed".to_string()),
        validated: Some(true),
    };
    let reason = "the integration failed: `cargo test` exited 101\nthe start of the output";
    let work = blocked(vec![failed(1, Some(&bundle), cause, reason)]);
    let run = |executor, exit_code, command: &str, output: String| {
        let (bundle, work) = (bundle.id.clone(), WorkId::new());
        CheckRun::new(
            bundle,
            work,
            command.to_string(),
            exit_code,
            String::new(),
            output,
            executor,
            1,
        )
    };
    let output = format!("the start of the output\n{}\ntest lock ... FAILED", "y".repeat(5000));
    let runs = vec![
        run(Role::Integrator, 101, "cargo test", output),
        run(Role::Integrator, 0, "cargo fmt", "all formatted".to_string()),
        run(Role::Reviewer, 1, "cargo clippy", "a lint".to_string()),
    ];
    let shown = asked(vec![work], vec![bundle.clone()], |store| {
        *store.check_runs.lock().unwrap() = runs
    })
    .await;
    let lead = "Attempt 1: integration-failed\nChanged files: none\nHow it ended:\n    \
                the integration failed: `cargo test` exited 101\n    The output of `cargo test` ended with:\n";
    assert!(shown.contains(lead), "{shown}");
    assert!(shown.contains("\n    test lock ... FAILED\n"), "{shown}");
    for other in ["the start of the output", "all formatted", "a lint"] {
        assert!(!shown.contains(other), "{other}: {shown}");
    }
}

/// No Review, a Review that says something else, or records that cannot be read.
#[tokio::test]
async fn without_a_fitting_record_the_stored_reason_is_shown() {
    for (verdict, unreadable) in [
        (None, false),
        (
            Some(Verdict::Accept {
                summary: "fine".to_string(),
                evidence: Vec::new(),
            }),
            false,
        ),
        (Some(changes("another text", "an issue")), true),
    ] {
        let bundle = rejected_bundle();
        let work = blocked(vec![failed(
            1,
            Some(&bundle),
            FailureCause::Rejected,
            "the stored reason",
        )]);
        let reviews = verdict.map(|v| review(&bundle, 1, v)).into_iter().collect();
        let shown = asked(vec![work], vec![bundle], |store| {
            *store.reviews.lock().unwrap() = reviews;
            *store.reviews_unreadable.lock().unwrap() = unreadable;
        })
        .await;
        assert!(shown.contains("How it ended:\n    the stored reason\n"), "{shown}");
    }
}

#[tokio::test]
async fn an_abort_and_a_dependency_that_gave_up_are_shown() {
    let mut aborted = blocked(vec![failed(1, None, FailureCause::AskedForHelp, "which lock?")]);
    aborted.attempt_count = 2;
    aborted.blocked_cause = Some(FailureCause::OperatorAbort);
    aborted.blocked_reason = Some("operator abort: wrong file".to_string());
    let mut dependent = blocked(Vec::new());
    dependent.blocked_cause = Some(FailureCause::DependencyGaveUp);
    dependent.blocked_reason = Some("dep wk-gone reached Abandoned".to_string());

    let shown = asked(vec![aborted, dependent], Vec::new(), |_| {}).await;
    for text in [
        "Attempt 1: asked-for-help\nChanged files: none\nHow it ended:\n    which lock?\n",
        "Attempt 2: operator-abort\nHow it ended:\n    operator abort: wrong file\n",
        "Blocked without an attempt: dependency-gave-up\nHow it ended:\n    dep wk-gone reached Abandoned\n",
    ] {
        assert!(shown.contains(text), "{text}: {shown}");
    }
}

#[tokio::test]
async fn the_evidence_of_a_reviewed_bundle_is_shown() {
    let work = make_work(PlanId::new(), "w", WorkStatus::InReview);
    let bundle = make_bundle(work.id.clone(), BundleStatus::Reviewed);
    let shown = asked(vec![work], vec![bundle.clone()], |_| {}).await;
    let line = format!(
        "- **{}** for work {}: Reviewed -- NO REVIEW EVIDENCE",
        bundle.id, bundle.work_id
    );
    assert!(shown.contains(&line), "{shown}");
}

/// Its earlier failures say nothing about what has to be decided now.
#[tokio::test]
async fn a_work_that_is_not_blocked_adds_nothing() {
    use WorkStatus::*;
    for status in [Pending, Ready, InProgress, InReview, Integrated] {
        let mut work = blocked(vec![failed(1, None, FailureCause::AskedForHelp, "which lock?")]);
        work.status = status;
        work.brief = Some("the brief".to_string());
        let shown = asked(vec![work], Vec::new(), |_| {}).await;
        for text in [SECTION, "which lock?", "the brief", "Attempt 1"] {
            assert!(!shown.contains(text), "{status:?}: {text}: {shown}");
        }
    }
}

#[tokio::test]
async fn the_limit_is_the_configured_one() {
    let mut work = blocked(vec![failed(1, None, FailureCause::AskedForHelp, "which lock?")]);
    work.brief = Some("b".repeat(6000));
    for (max_failure_chars, is_cut) in [(4000, true), (8000, false)] {
        let config = DirectorConfig {
            max_failure_chars,
            ..fast_config()
        };
        let deps = deps_with(FakeStore::with(vec![work.clone()], Vec::new()), config);
        let mut session = DirectorSession::new(PlanId::new(), &deps.config);
        session.run_once(&deps).await.expect("pass");
        let shown = deps.llm.last_user_messages().remove(0);
        assert_eq!(shown.contains("characters are missing here"), is_cut, "{shown}");
        assert!(shown.contains("which lock?"), "{shown}");
    }
}

fn texts(messages: &[Message]) -> Vec<&str> {
    messages
        .iter()
        .filter_map(|m| match m.content.first() {
            Some(llm::MessageContent::Text { text }) => Some(text.as_str()),
            _ => None,
        })
        .collect()
}

#[tokio::test]
async fn the_history_keeps_the_state_without_the_section() {
    let work = blocked(vec![failed(1, None, FailureCause::AskedForHelp, "which lock?")]);
    let id = work.id.clone();
    let deps = deps_with(FakeStore::with(vec![work], Vec::new()), fast_config());
    let mut session = DirectorSession::new(PlanId::new(), &deps.config);
    session.run_once(&deps).await.expect("pass");
    session.run_once(&deps).await.expect("pass");

    let shown = deps.llm.last_user_messages();
    assert!(
        shown.iter().all(|m| m.contains(SECTION) && m.contains("which lock?")),
        "{shown:?}"
    );
    let kept = texts(&session.history);
    assert_eq!(kept.len(), 4);
    for state in [kept[0], kept[2]] {
        assert!(!state.contains(SECTION) && !state.contains("which lock?"), "{state}");
        assert!(state.contains(&format!("- **{id}** (Blocked, attempt 1)")), "{state}");
    }
    assert!(kept[1].contains("waiting"));
}
