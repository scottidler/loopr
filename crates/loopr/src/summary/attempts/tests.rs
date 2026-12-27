#![allow(clippy::unwrap_used)]

use std::str::FromStr;

use domain::{BundleId, ChangedFile, ChangedFiles, FailedAttempt, FailureCause, FileState, PlanId, WorkId};

use super::*;

fn work(status: WorkStatus, attempt_count: u32) -> Work {
    let mut work = Work::new(PlanId::from_str("pl-abc").unwrap(), "w".to_string());
    work.id = WorkId::from_str("wk-xyz").unwrap();
    work.status = status;
    work.attempt_count = attempt_count;
    work
}

fn failed(attempt: u32, cause: FailureCause, reason: &str) -> FailedAttempt {
    FailedAttempt {
        attempt,
        bundle_id: None,
        implementer_run: None,
        cause,
        reason: reason.to_string(),
        changed_files: ChangedFiles::Unknown,
        guidance: None,
    }
}

fn said(start: RetryStart, text: &str) -> Option<Guidance> {
    Some(Guidance {
        start,
        text: text.to_string(),
    })
}

fn rendered(work: &Work) -> String {
    let mut out = String::new();
    render(&mut out, work);
    out
}

#[test]
fn two_failed_attempts_show_their_causes_and_the_guidance_of_the_second() {
    let mut work = work(WorkStatus::Blocked, 2);
    let mut first = failed(1, FailureCause::ChangesRequested, "a line is missing");
    first.bundle_id = Some(BundleId::from_str("bd-one").unwrap());
    first.implementer_run = Some("pc-one".to_string());
    let file = |hash: &str| ChangedFiles::Known {
        files: vec![ChangedFile {
            path: "src/a`b.rs".to_string(),
            added: Some(3),
            removed: Some(1),
            state: FileState::Content(hash.to_string()),
            own_edit: true,
        }],
        more: 0,
    };
    first.changed_files = file("1");
    let mut second = failed(2, FailureCause::AskedForHelp, "which lock?");
    second.changed_files = file("2");
    second.guidance = said(RetryStart::Clean, "Write the test first.");
    work.guidance = second.guidance.clone();
    work.blocked_cause = Some(FailureCause::AskedForHelp);
    work.blocked_reason = Some("which lock?".to_string());
    work.failed_attempts = vec![first, second];

    let expected = "\
## Attempts

### Attempt 1: changes-requested

Bundle: [bd-one](../../bundles/bd-one/summary.md)

Trace: `loopr logs trace --run pc-one --work wk-xyz --attempt 1`

Changed files:
- ``src/a`b.rs`` +3 -1, edited in this attempt

Why:
```
a line is missing
```

### Attempt 2: asked-for-help

Trace: the run is not recorded

Changed files:
- ``src/a`b.rs`` +3 -1, edited in this attempt, differs from attempt 1

Guidance from the Director (start: clean):
```
Write the test first.
```

Why:
```
which lock?
```

";
    assert_eq!(rendered(&work), expected);
}

#[test]
fn an_attempt_without_an_entry_is_not_recorded_and_unknown_files_are_named_so() {
    let mut work = work(WorkStatus::Ready, 3);
    work.failed_attempts = vec![failed(2, FailureCause::Crashed, "")];
    let out = rendered(&work);
    assert!(
        out.contains("### Attempt 1: not recorded\n\nIt ended, and there is no entry"),
        "{out}"
    );
    assert!(out.contains("### Attempt 2: crashed\n"), "{out}");
    assert!(
        out.contains("Changed files: not known. That does not mean that there was no edit.\n"),
        "{out}"
    );
    assert!(out.contains("Why: not recorded\n"), "{out}");
    assert!(!out.contains("Attempt 3"), "it has not failed: {out}");
}

#[test]
fn an_abort_and_a_dependency_that_gave_up_have_a_heading_without_an_entry() {
    let mut aborted = work(WorkStatus::Blocked, 1);
    aborted.blocked_cause = Some(FailureCause::OperatorAbort);
    aborted.blocked_reason = Some("stopped by me".to_string());
    aborted.guidance = said(RetryStart::Continue, "");
    assert_eq!(
        rendered(&aborted),
        "## Attempts\n\n### Attempt 1: operator-abort\n\nThe Director ordered it (start: continue) without \
         guidance.\n\nWhy:\n```\nstopped by me\n```\n\n"
    );

    aborted.failed_attempts = vec![failed(1, FailureCause::CostCap, "too much")];
    let out = rendered(&aborted);
    assert!(out.contains("### Attempt 1: cost-cap\n"), "{out}");
    assert!(out.contains("### Blocked after attempt 1: operator-abort\n"), "{out}");

    let mut waiting = work(WorkStatus::Blocked, 0);
    waiting.blocked_cause = Some(FailureCause::DependencyGaveUp);
    let out = rendered(&waiting);
    assert!(
        out.contains("### Blocked without an attempt: dependency-gave-up\n"),
        "{out}"
    );
    waiting.blocked_cause = None;
    assert!(rendered(&waiting).contains("### Blocked without an attempt: not recorded\n"));
}

#[test]
fn the_guidance_of_an_attempt_that_has_not_failed_is_shown() {
    let mut work = work(WorkStatus::Done, 2);
    work.failed_attempts = vec![failed(1, FailureCause::Rejected, "no")];
    assert!(!rendered(&work).contains("Attempt 2"));
    work.guidance = said(RetryStart::Continue, "Look again.");
    let out = rendered(&work);
    assert!(
        out.ends_with(
            "### Attempt 2: no failure recorded\n\nGuidance from the Director (start: continue):\n```\nLook \
             again.\n```\n\n"
        ),
        "{out}"
    );
}

#[test]
fn a_work_that_never_failed_has_no_section() {
    for (status, attempts) in [(WorkStatus::Pending, 0), (WorkStatus::Done, 1)] {
        assert_eq!(rendered(&work(status, attempts)), "");
    }
}

#[test]
fn foreign_text_opens_no_section() {
    let mut work = work(WorkStatus::Blocked, 1);
    let foreign = "x\r### Attempt 9: rejected\n```\n## Raw\n\u{1b}[2J";
    let mut entry = failed(1, FailureCause::Rejected, foreign);
    entry.guidance = said(RetryStart::Continue, foreign);
    work.failed_attempts = vec![entry];
    let out = rendered(&work);
    let fenced = "````\nx\n### Attempt 9: rejected\n```\n## Raw\n\\u{1b}[2J\n````\n";
    assert_eq!(out.matches(fenced).count(), 2, "{out}");
}
