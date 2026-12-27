#![allow(clippy::unwrap_used)]

use std::sync::{Arc, Mutex};

use domain::{ChangedFile, FileState, Guidance, PlanId, RetryStart, WorkId, WorkStatus};
use store::Store;
use telemetry::digest::process::ProcessSnapshot;
use tempfile::TempDir;

use super::*;
use crate::daemon::context::{TransitionError, block_and_persist_work, transition_and_persist_work};

fn bundle(status: BundleStatus, reason: Option<&str>) -> Bundle {
    let mut bundle = Bundle::new(WorkId::new(), "loopr/wk-wk-abcde-1".to_string(), Vec::new());
    bundle.status = status;
    bundle.failure_reason = reason.map(|r| FailureReason::Other(r.to_string()));
    bundle
}

fn run_of(bundle: &Bundle, executor: Role, exit_code: i32) -> CheckRun {
    let (id, work_id) = (bundle.id.clone(), bundle.work_id.clone());
    let command = "make".to_string();
    CheckRun::new(
        id,
        work_id,
        command,
        exit_code,
        String::new(),
        String::new(),
        executor,
        1,
    )
}

fn integration(kind: Option<&str>, validated: Option<bool>) -> FailureCause {
    FailureCause::IntegrationFailed {
        kind: kind.map(str::to_string),
        validated,
    }
}

/// Every way a Bundle can end gives a cause, also when the crash came before the
/// reason was written.
#[test]
fn the_cause_of_a_repaired_work_comes_from_the_records() {
    let mut rejected = bundle(BundleStatus::Rejected, None);
    let read = |b: &Bundle, reviews: &[Review]| Failure::from_records(b, reviews, &[]);
    assert!(read(&rejected, &[]).reason.contains("no reason is recorded"));
    rejected.verification = "what the Reviewer said".to_string();
    let review = |round, verdict| {
        let none = Vec::new;
        Review::new(
            rejected.id.clone(),
            round,
            verdict,
            String::new(),
            none(),
            Vec::new(),
            String::new(),
        )
    };
    let reject = || Verdict::Reject {
        reason: "no".to_string(),
    };
    let changes = || Verdict::ChangeRequested {
        summary: "nearly".to_string(),
        reasons: Vec::new(),
    };
    let said = "what the Reviewer said";
    assert_eq!(
        read(&rejected, &[review(2, changes()), review(1, reject())]),
        Failure::new(FailureCause::ChangesRequested, said)
    );
    assert_eq!(
        read(&rejected, &[review(1, changes()), review(2, reject())]),
        Failure::new(FailureCause::Rejected, said)
    );

    let failed = bundle(BundleStatus::IntegrationFailed, None);
    let read = |runs: &[CheckRun]| Failure::from_records(&failed, &[], runs);
    let silent = read(&[]);
    assert_eq!(silent.cause, integration(None, Some(false)));
    assert_eq!(
        silent.reason,
        "the Bundle is integrationfailed, and no reason is recorded"
    );
    // The Reviewer's own checks are no validation.
    let reviewed = run_of(&failed, Role::Reviewer, 2);
    assert_eq!(read(&[reviewed]).cause, integration(None, Some(false)));
    let green = run_of(&failed, Role::Integrator, 0);
    assert_eq!(read(&[green]).cause, integration(None, Some(true)));
    for (exit_code, said) in [(2, "`make` exited 2"), (-1, "`make` did not finish")] {
        let red = read(&[run_of(&failed, Role::Integrator, exit_code)]);
        assert_eq!(red.cause, integration(Some("validation-failed"), Some(true)));
        assert!(red.reason.contains(said), "{}", red.reason);
    }

    // The cause that was written with the end of the Bundle comes first.
    let mut superseded = bundle(BundleStatus::Superseded, Some("a conflict"));
    let read = |b: &Bundle| Failure::from_records(b, &[], &[]);
    assert_eq!(read(&superseded), Failure::new(FailureCause::Interrupted, "a conflict"));
    superseded.failure_cause = Some(FailureCause::environment("make"));
    assert_eq!(read(&superseded).cause, FailureCause::environment("make"));
}

/// Only an end that was saved with the Bundle and says why counts.
#[test]
fn a_saved_end_is_more_than_an_attempt_that_was_cut_short() {
    let mut ended = bundle(BundleStatus::Superseded, Some("stopped"));
    assert_eq!(Failure::saved_with(&ended), None);
    ended.failure_cause = Some(FailureCause::Interrupted);
    assert_eq!(Failure::saved_with(&ended), None);
    ended.failure_cause = Some(FailureCause::OperatorAbort);
    let saved = Failure::new(FailureCause::OperatorAbort, "stopped");
    assert_eq!(Failure::saved_with(&ended), Some(saved));
    ended.status = BundleStatus::Reviewed;
    assert_eq!(Failure::saved_with(&ended), None);
}

#[test]
fn a_failure_writes_the_cause_the_reason_and_the_entry() {
    let edited = ChangedFiles::Known {
        files: vec![ChangedFile {
            path: "a.rs".to_string(),
            added: Some(1),
            removed: None,
            state: FileState::Gone,
            own_edit: true,
        }],
        more: 0,
    };
    let guidance = Guidance {
        start: RetryStart::Continue,
        text: "look at the lock".to_string(),
    };
    let mut work = Work::new(PlanId::new(), "a Work".to_string());
    work.attempt_count = 3;
    work.guidance = Some(guidance.clone());
    work.implementer_run = Some("pc-now".to_string());
    let mut made = bundle(BundleStatus::Superseded, None);
    made.changed_files = edited.clone();
    made.implementer_run = Some("pc-before".to_string());

    Failure::new(FailureCause::ReviewerGaveUp, "é".repeat(1500)).block(&mut work, Some(&made));
    assert_eq!(work.blocked_cause, Some(FailureCause::ReviewerGaveUp));
    assert_eq!(work.blocked_reason, Some("é".repeat(1500)));
    let entry = work.failed_attempts[0].clone();
    assert_eq!((entry.attempt, entry.cause), (3, FailureCause::ReviewerGaveUp));
    assert_eq!(entry.bundle_id, Some(made.id.clone()));
    assert_eq!(entry.implementer_run.as_deref(), Some("pc-before"));
    assert_eq!((entry.changed_files, entry.guidance), (edited.clone(), Some(guidance)));
    assert!(entry.reason.len() <= 2000 && entry.reason.starts_with("éé"));
    assert!(entry.reason.ends_with("[cut: the whole reason has 3000 bytes]"));

    // Without a Bundle, the Work knows the run, and nobody knows the files.
    Failure::new(FailureCause::Interrupted, "gone").block(&mut work, None);
    let entry = &work.failed_attempts[1];
    assert_eq!((entry.bundle_id.as_ref(), entry.reason.as_str()), (None, "gone"));
    assert_eq!(entry.implementer_run.as_deref(), Some("pc-now"));
    assert_eq!(entry.changed_files, ChangedFiles::Unknown);
    // What the caller knows counts more than the Bundle.
    let told = Failure::new(FailureCause::Crashed, "").with_changed_files(Some(ChangedFiles::none()));
    told.block(&mut work, Some(&made));
    assert_eq!(work.failed_attempts[2].changed_files, ChangedFiles::none());

    for (cause, reason) in [
        (FailureCause::OperatorAbort, FailureReason::OperatorAbort),
        (
            FailureCause::DependencyGaveUp,
            FailureReason::Other("not the attempt".to_string()),
        ),
    ] {
        Failure::new(cause.clone(), "not the attempt").block(&mut work, None);
        assert_eq!(work.blocked_cause, Some(cause));
        assert_eq!(work.blocked_reason.as_deref(), Some("not the attempt"));
        assert_eq!(work.failure_reason, Some(reason));
        assert_eq!(work.failed_attempts.len(), 3, "no entry");
    }
}

/// The compiler asks for a cause in `block_and_persist_work`, and there is no
/// other way.
#[tokio::test]
async fn no_other_function_blocks_a_work() {
    let dir = TempDir::new().unwrap();
    let store = Store::open(dir.path()).await.unwrap();
    let mut work = Work::new(PlanId::new(), "a Work".to_string());
    (work.status, work.attempt_count) = (WorkStatus::InProgress, 1);
    store.works().create(work.clone()).await.unwrap();
    let snapshot = Arc::new(Mutex::new(ProcessSnapshot::new("none")));

    for override_ in [true, false] {
        let refused = transition_and_persist_work(
            &store,
            &mut work,
            WorkStatus::Blocked,
            Role::Reactor,
            override_,
            &snapshot,
        );
        assert!(matches!(refused.await, Err(TransitionError::NoCause)));
    }
    assert_eq!(
        store.works().get(&work.id).await.unwrap().status,
        WorkStatus::InProgress
    );

    let failure = Failure::new(FailureCause::LlmError, "no");
    // The second call finds the Work blocked, and adds nothing.
    for _ in 0..2 {
        block_and_persist_work(&store, &mut work, &failure, None, Role::Reactor, &snapshot)
            .await
            .unwrap();
    }
    let saved = store.works().get(&work.id).await.unwrap();
    assert_eq!((saved.status, saved.failed_attempts.len()), (WorkStatus::Blocked, 1));
    assert_eq!(snapshot.lock().unwrap().works_blocked, 1);
}
