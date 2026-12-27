#![allow(clippy::unwrap_used)]

use serde_json::json;

use super::*;
use crate::{Bundle, PlanId, Work, WorkId};

fn file(path: &str, content: &str, own_edit: bool) -> ChangedFile {
    ChangedFile {
        path: path.to_string(),
        added: Some(1),
        removed: Some(0),
        state: FileState::Content(content.to_string()),
        own_edit,
    }
}

fn attempt(changed_files: ChangedFiles) -> FailedAttempt {
    FailedAttempt {
        attempt: 2,
        bundle_id: Some(BundleId::new()),
        implementer_run: Some("pc-abcde".to_string()),
        cause: FailureCause::Rejected,
        reason: "no".to_string(),
        changed_files,
        guidance: Some(Guidance {
            start: RetryStart::Clean,
            text: "another way".to_string(),
        }),
    }
}

fn known(files: Vec<ChangedFile>) -> ChangedFiles {
    ChangedFiles::Known { files, more: 0 }
}

#[test]
fn unknown_is_not_the_same_as_no_edit() {
    assert_eq!(ChangedFiles::default(), ChangedFiles::Unknown);
    assert_eq!(ChangedFiles::Unknown.own_edit(), None);
    assert_eq!(ChangedFiles::none().own_edit(), Some(false));
    assert_eq!(known(vec![file("a", "1", false)]).own_edit(), Some(false));
    assert_eq!(
        known(vec![file("a", "1", false), file("b", "1", true)]).own_edit(),
        Some(true)
    );
}

#[test]
fn an_attempt_names_the_files_that_differ_from_the_attempt_before() {
    let gone = ChangedFile {
        state: FileState::Gone,
        ..file("gone", "", true)
    };
    let put_back = ChangedFile {
        state: FileState::AsInBase,
        ..file("never-touched-before", "", true)
    };
    let before = attempt(known(vec![file("same", "1", true), file("other", "1", true)]));
    let after = attempt(known(vec![
        file("same", "1", false),
        file("other", "2", true),
        file("new", "1", true),
        gone,
        put_back,
    ]));
    assert_eq!(after.differs_from(&before).unwrap(), ["other", "new", "gone"]);

    let unknown = attempt(ChangedFiles::Unknown);
    assert_eq!(after.differs_from(&unknown), None);
    assert_eq!(unknown.differs_from(&before), None);
    let cut = attempt(ChangedFiles::Known {
        files: vec![file("same", "1", true)],
        more: 1,
    });
    assert_eq!(after.differs_from(&cut), None, "`other` can be among the rest");
}

#[test]
fn a_work_with_failed_attempts_survives_the_store() {
    let mut work = Work::new(PlanId::new(), "a Work".to_string());
    work.failed_attempts = vec![
        attempt(known(vec![file("a", "1", true)])),
        attempt(ChangedFiles::Unknown),
    ];
    work.guidance = work.failed_attempts[0].guidance.clone();
    work.carry_after = 2;
    work.blocked_cause = Some(FailureCause::OperatorAbort);
    work.implementer_run = Some("pc-abcde".to_string());
    let back: Work = serde_json::from_str(&serde_json::to_string(&work).unwrap()).unwrap();
    assert_eq!(back.failed_attempts, work.failed_attempts);
    assert_eq!(back.guidance, work.guidance);
    assert_eq!((back.carry_after, back.blocked_cause), (2, work.blocked_cause));
    assert_eq!(back.implementer_run, work.implementer_run);
}

/// Rows as the loopr before the fields wrote them.
#[test]
fn an_old_work_and_an_old_bundle_load_without_the_fields() {
    let mut work = serde_json::to_value(Work::new(PlanId::new(), "old".to_string())).unwrap();
    let fields = work.as_object_mut().unwrap();
    for new in [
        "blocked_cause",
        "failed_attempts",
        "guidance",
        "carry_after",
        "implementer_run",
    ] {
        assert!(fields.remove(new).is_some(), "{new}");
    }
    fields.insert("attempt_count".to_string(), json!(2));
    let work: Work = serde_json::from_value(work).unwrap();
    assert_eq!((work.attempt_count, work.failed_attempts.len()), (2, 0));
    assert_eq!((work.blocked_cause, work.guidance), (None, None));
    assert_eq!((work.carry_after, work.implementer_run), (0, None));

    let bundle = Bundle::new(WorkId::new(), "loopr/wk-1".to_string(), Vec::new());
    let mut bundle = serde_json::to_value(bundle).unwrap();
    for new in ["failure_cause", "implementer_run", "changed_files"] {
        assert!(bundle.as_object_mut().unwrap().remove(new).is_some(), "{new}");
    }
    let bundle: Bundle = serde_json::from_value(bundle).unwrap();
    assert_eq!((bundle.failure_cause, bundle.implementer_run), (None, None));
    assert_eq!(bundle.changed_files, ChangedFiles::Unknown);
}
