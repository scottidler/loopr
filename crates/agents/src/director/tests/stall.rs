//! When code stops the Plan instead of another attempt, and what the operator
//! reads then.

use super::*;
use domain::{ChangedFile, ChangedFiles, FailedAttempt, FailureCause, FileState};

type Deps = DirectorDeps<FakeLlm, FakeStore, StubContextBuilder, Arc<RecordingSpawner>>;

fn edits(own_edit: bool) -> ChangedFiles {
    ChangedFiles::Known {
        files: vec![ChangedFile {
            path: "src/main.rs".to_string(),
            added: Some(18),
            removed: Some(1),
            state: FileState::Content("1".to_string()),
            own_edit,
        }],
        more: 0,
    }
}

/// A Work that is Blocked after these attempts, numbered from 1.
fn after(entries: Vec<(FailureCause, ChangedFiles, &str)>) -> Work {
    let mut work = make_work(PlanId::new(), "the lock file", WorkStatus::Blocked);
    for (attempt, (cause, changed_files, reason)) in (1..).zip(entries) {
        work.attempt_count = attempt;
        work.blocked_cause = Some(cause.clone());
        work.blocked_reason = Some(reason.to_string());
        work.failed_attempts.push(FailedAttempt {
            attempt,
            bundle_id: None,
            implementer_run: None,
            cause,
            reason: reason.to_string(),
            changed_files,
            guidance: None,
        });
    }
    work
}

fn retry_of(work: &Work) -> serde_json::Value {
    json!({
        "action": "retry_work",
        "work_id": work.id.to_string(),
        "failed_attempt": work.attempt_count,
        "start": "clean",
        "guidance": "Try harder.",
    })
}

/// One pass in which the Director answers with `order`.
async fn one_pass(works: Vec<Work>, order: serde_json::Value) -> (Deps, Result<DirectorIterOutcome, DirectorError>) {
    let store = FakeStore::with_plan(works, vec![], Plan::new("goal".to_string()));
    let llm = FakeLlm::new(vec![json!([order]).to_string()]);
    let deps = make_deps(
        llm,
        store,
        Arc::new(RecordingSpawner::default()),
        fast_config(),
        Shutdown::default(),
    );
    let outcome = DirectorSession::new(PlanId::new(), &deps.config).run_once(&deps).await;
    (deps, outcome)
}

/// The Director orders another attempt. Why the Plan stalled instead, or `None`
/// when the order went out.
async fn retried(work: Work) -> Option<String> {
    let order = retry_of(&work);
    let (deps, outcome) = one_pass(vec![work], order).await;
    let orders = deps.spawner.retry_work_calls.lock().unwrap().len();
    let reason = deps.store.stalled_reason();
    match &reason {
        Some(_) => assert!(matches!(outcome, Err(DirectorError::NeedHelp(_))) && orders == 0),
        None => assert!(outcome.is_ok() && orders == 1, "{outcome:?}"),
    }
    reason
}

fn stops_after_two(work_id: &WorkId, reason: Option<String>) {
    let start =
        format!("the Director stopped: no further attempt of work {work_id}: attempts 1 and 2 failed the same way\n");
    assert!(reason.as_ref().is_some_and(|r| r.starts_with(&start)), "{reason:?}");
}

#[tokio::test]
async fn an_end_without_an_edit_twice_stops_before_the_third_attempt() {
    let ended = |changed| (FailureCause::NoToolUsed, changed, "no tool");
    let work = after(vec![ended(ChangedFiles::none()), ended(edits(false))]);
    stops_after_two(&work.id.clone(), retried(work).await);

    for progress in [edits(true), ChangedFiles::Unknown] {
        let work = after(vec![ended(ChangedFiles::none()), ended(progress)]);
        assert_eq!(retried(work).await, None);
    }
}

#[tokio::test]
async fn the_same_integration_error_twice_stops_before_the_third_attempt() {
    let failed = |kind: &str, validated| {
        let kind = Some(kind.to_string());
        let cause = FailureCause::IntegrationFailed {
            kind,
            validated: Some(validated),
        };
        (cause, edits(true), "not merged")
    };
    let work = after(vec![failed("branch-moved", false), failed("branch-moved", false)]);
    stops_after_two(&work.id.clone(), retried(work).await);

    let kinds = vec![failed("branch-moved", false), failed("conflict-structural", false)];
    assert_eq!(retried(after(kinds)).await, None);
    let red = vec![failed("validation-failed", true), failed("validation-failed", true)];
    assert_eq!(retried(after(red)).await, None);
}

#[tokio::test]
async fn the_same_check_that_cannot_run_twice_stops_before_the_third_attempt() {
    let failed = |check: &str| (FailureCause::environment(check), edits(true), "it cannot run");
    let work = after(vec![failed("make"), failed("make")]);
    stops_after_two(&work.id.clone(), retried(work).await);
    assert_eq!(retried(after(vec![failed("make"), failed("cargo test")])).await, None);
}

/// The attempts of four Works of recorded runs, in today's causes.
#[tokio::test]
async fn the_recorded_works_stop_where_another_attempt_did_not_help() {
    let rounds = || {
        let reason =
            "iteration cap reached with no in-scope change against the base (out-of-scope paths left behind: [])";
        (FailureCause::RoundsUsedUp { limit: 20 }, ChangedFiles::none(), reason)
    };
    let cut_off = || {
        let limit = "llm.max-tokens".to_string();
        let reason = "llm error: fatal LLM call failure: ContextExhausted { used: 8192, limit: 8192 }";
        (FailureCause::RepliesCutOff { limit }, ChangedFiles::none(), reason)
    };
    let dirty = || {
        let cause = FailureCause::IntegrationFailed {
            kind: Some("dirty-working-tree".to_string()),
            validated: Some(false),
        };
        let reason = "working tree is dirty; refusing to integrate onto loopr/plan-pl-loyo6";
        (cause, edits(true), reason)
    };
    for (id, attempts) in [
        ("wk-g1le4", vec![rounds(), rounds()]),
        ("wk-o30nz", vec![cut_off(), cut_off()]),
        ("wk-ipkza", vec![dirty(), dirty()]),
    ] {
        let mut work = after(attempts);
        work.id = id.parse().unwrap();
        stops_after_two(&work.id.clone(), retried(work).await);
    }

    // Here only the Director could see that a third attempt does not help.
    let mut asked = after(vec![
        (
            FailureCause::ChangesRequested,
            edits(true),
            "the database is not isolated",
        ),
        (
            FailureCause::AskedForHelp,
            edits(true),
            "Criterion 13 requires each test to run against an isolated SQLite database",
        ),
    ]);
    asked.id = "wk-mre5i".parse().unwrap();
    assert_eq!(retried(asked).await, None);
}

#[tokio::test]
async fn a_work_that_was_stopped_from_outside_is_not_retried() {
    let mut aborted = after(vec![(FailureCause::Rejected, edits(true), "wrong")]);
    aborted.attempt_count = 2;
    aborted.blocked_cause = Some(FailureCause::OperatorAbort);
    aborted.blocked_reason = Some("operator abort via work.override".to_string());
    let reason = retried(aborted).await.unwrap();
    assert!(reason.contains(": the operator stopped this Work\n"), "{reason}");
    assert!(
        reason.contains(
            "\n- attempt 1: rejected: wrong\n- attempt 2: operator-abort: operator abort via work.override\n"
        ),
        "{reason}"
    );

    let mut dependent = after(Vec::new());
    dependent.blocked_cause = Some(FailureCause::DependencyGaveUp);
    dependent.blocked_reason = Some("dep wk-1 is gone".to_string());
    let reason = retried(dependent).await.unwrap();
    assert!(
        reason.contains(": a Work that this one needs was given up\n"),
        "{reason}"
    );
    assert!(
        reason.contains("\n- without an attempt: dependency-gave-up: dep wk-1 is gone\n"),
        "{reason}"
    );
}

/// The whole text, for the Works that are Blocked and not for the finished one.
#[tokio::test]
async fn a_stall_says_what_failed_and_how_to_go_on() {
    let long = "é".repeat(400);
    let first = after(vec![
        (
            FailureCause::ChangesRequested,
            edits(true),
            "nearly right\n  [error] src/lock.rs:3: untested",
        ),
        (FailureCause::AskedForHelp, edits(true), &long),
    ]);
    let mut old = after(Vec::new());
    old.attempt_count = 1;
    old.title = "old\ntitle".to_string();
    let running = make_work(PlanId::new(), "r", WorkStatus::InProgress);
    let in_review = make_work(PlanId::new(), "v", WorkStatus::InReview);
    let done = make_work(PlanId::new(), "d", WorkStatus::Done);
    let ids = [&first, &old, &running, &in_review].map(|w| w.id.to_string());
    let [first_id, old_id, running_id, review_id] = &ids;

    let order = json!({ "action": "need_help", "reason": "main.rs is out of scope" });
    let (deps, outcome) = one_pass(vec![first, old, running, in_review, done], order).await;

    let reason = deps.store.stalled_reason().unwrap();
    let plan_id = reason.split_whitespace().find(|w| w.starts_with("pl-")).unwrap();
    let expected = format!(
        "main.rs is out of scope\n\n\
         {first_id} is Blocked: the lock file\n\
         - attempt 1: changes-requested: nearly right\n\
         - attempt 2: asked-for-help: {} [...]\n\n\
         {old_id} is Blocked: old\\ntitle\n\
         - attempt 1: not recorded\n\n\
         To go on:\n    \
             loopr work override {first_id} --status ready\n    \
             loopr work override {old_id} --status ready\n    \
             loopr plan override {plan_id} --to active\n\
         The order for a Work only marks it, and the one for the Plan starts it. With a Work that is still Blocked, \
         the Plan can stop again at once.\n\n\
         Not finished: {running_id}, {review_id}. An attempt that runs now goes on to its end. What the Reviewer \
         accepts then waits until the Plan is active again.",
        "é".repeat(300)
    );
    assert_eq!(reason, format!("the Director stopped: {expected}"));
    // The runner saves this one when the Director could not.
    assert!(matches!(outcome, Err(DirectorError::NeedHelp(told)) if told == expected));
}

/// loopr does not split a phase, so the author has to hear that it can be too big.
#[tokio::test]
async fn a_phase_without_attempts_left_should_be_split_in_the_doc() {
    let stalled = async |attempts: u32, from_a_doc: bool, repairs: bool| {
        let mut work = make_work(PlanId::new(), "w", WorkStatus::Blocked);
        work.title = "Phase 3: Everything".to_string();
        work.attempt_count = attempts;
        work.fixes_audit = repairs.then(domain::AuditId::new);
        // Otherwise loopr gives the repair up, and nothing stalls.
        work.blocked_cause = Some(FailureCause::environment("make"));
        let mut plan = Plan::new("doc".to_string());
        plan.doc = from_a_doc.then(|| domain::SourceDoc {
            title: "A".to_string(),
            repo: "shop".to_string(),
            phases: Vec::new(),
            steps_before: Vec::new(),
            steps_after: Vec::new(),
        });
        let order = json!([{ "action": "need_help", "reason": "stuck" }]).to_string();
        let store = FakeStore::with_plan(vec![work], vec![], plan);
        let mut config = fast_config();
        config.max_work_attempts = 3;
        let deps = make_deps(
            FakeLlm::new(vec![order]),
            store,
            Arc::default(),
            config,
            Shutdown::default(),
        );
        let error = run_director(&PlanId::new(), &deps).await.expect_err("it stops");
        let reason = deps.store.stalled_reason().unwrap();
        assert!(matches!(error, DirectorError::NeedHelp(told) if reason.ends_with(&told)));
        reason
    };
    let hint = "All attempts are used up for \"Phase 3: Everything\". When it is too big for one Work, split the phase \
                in the planning doc and create a new Plan";
    assert!(stalled(3, true, false).await.contains(hint));
    for (attempts, from_a_doc, repairs) in [(2, true, false), (3, false, false), (3, true, true)] {
        let reason = stalled(attempts, from_a_doc, repairs).await;
        assert!(!reason.contains("split"), "{reason}");
    }
}

/// `loopr work override` refuses a phase after one that was given up, so the reason names
/// no such order.
#[tokio::test]
async fn a_stall_after_a_phase_that_was_given_up_asks_for_a_new_plan() {
    for from_a_doc in [true, false] {
        let mut work = make_work(PlanId::new(), "w", WorkStatus::Blocked);
        work.blocked_cause = Some(FailureCause::DependencyGaveUp);
        let command = format!("loopr work override {} --status ready", work.id);
        let mut plan = Plan::new("doc".to_string());
        plan.doc = from_a_doc.then(|| domain::SourceDoc {
            title: "A".to_string(),
            repo: "shop".to_string(),
            phases: Vec::new(),
            steps_before: Vec::new(),
            steps_after: Vec::new(),
        });
        let order = json!([{ "action": "need_help", "reason": "stuck" }]).to_string();
        let store = FakeStore::with_plan(vec![work], vec![], plan);
        let llm = FakeLlm::new(vec![order]);
        let deps = make_deps(llm, store, Arc::default(), fast_config(), Shutdown::default());
        run_director(&PlanId::new(), &deps).await.expect_err("it stops");
        let reason = deps.store.stalled_reason().unwrap();
        assert_eq!(reason.contains(&command), !from_a_doc, "{reason}");
        assert_eq!(reason.contains("loopr plan create --doc"), from_a_doc, "{reason}");
    }
}

/// Another attempt would close the question without an answer.
#[tokio::test]
async fn a_question_for_the_operator_stalls_the_plan_before_the_model_is_asked() {
    let mut work = after(vec![(FailureCause::AskedForHelp, edits(true), "may it?")]);
    let request = |path: &str| domain::FileRequest {
        attempt: 1,
        call: Some(1),
        path: path.to_string(),
        reason: None,
        without_it: None,
        answer: domain::FileAnswer::Ask,
        answer_text: "a non-goal\nnames it".to_string(),
        answered_by: domain::AnsweredBy::Director,
        answered_at: 1,
        serves: None,
        sentences: Vec::new(),
        against: None,
    };
    work.file_requests = vec![request("src/a.rs"), request("src/it's a.rs"), request("src/b.rs")];
    work.files.push("src/b.rs".to_string());
    let id = work.id.to_string();
    let (deps, outcome) = one_pass(vec![work.clone()], retry_of(&work)).await;
    assert!(matches!(outcome, Err(DirectorError::NeedHelp(_))));
    assert_eq!(deps.llm.calls(), 0);
    assert!(deps.spawner.retry_work_calls.lock().unwrap().is_empty());
    let reason = deps.store.stalled_reason().unwrap();
    let question = format!(
        "the Director stopped: {id} (the lock file) asks whether it may change a file:\n\
         - `src/a.rs`: a non-goal\\nnames it\n- `src/it's a.rs`: a non-goal\\nnames it\n\n"
    );
    assert!(reason.starts_with(&question), "{reason}");
    let commands = format!(
        "To go on:\n    \
             loopr work allow {id} src/a.rs --reason \"...\"\n    \
             loopr work allow {id} 'src/it'\\''s a.rs' --reason \"...\"\n    \
             loopr work override {id} --status ready\n"
    );
    assert!(reason.contains(&commands), "{reason}");
    assert!(
        reason.contains("the next attempt goes on without that file."),
        "{reason}"
    );
}
