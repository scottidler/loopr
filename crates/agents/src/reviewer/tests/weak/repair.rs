//! The review of a Work that repairs what the final audit found: no test may be gone.

use super::*;

impl Case {
    /// The base has two tests, and the Work repairs an audit.
    fn repairing() -> Self {
        let mut case = Self::new();
        let base = case.attempt(&[("a_holds", "strong"), ("c_holds", "strong")]);
        case.base = base.head_commit.unwrap();
        case.work.fixes_audit = Some(domain::AuditId::new());
        case
    }
}

const NEW: (&str, &str) = ("b_holds", "strong");

#[tokio::test]
async fn a_repair_that_removes_a_test_is_sent_back() {
    let case = Case::repairing();
    let bundle = case.attempt(&[("a_holds", "strong"), NEW]);
    let reviewed = case.review(&bundle, []).await;
    let [issue] = reviewed.issues() else {
        panic!("{:?}", reviewed.issues())
    };
    assert_eq!(
        (issue.severity, issue.file.as_str()),
        (Severity::Error, "tests/abc.rs: c_holds")
    );
    assert!(
        issue.message.contains("may not remove, rename or weaken a test"),
        "{}",
        issue.message
    );
    let review = case.last_review();
    assert!(
        review.summary.contains("1 test(s) that were there before are gone"),
        "{}",
        review.summary
    );
    assert!(!decide_accept(&[review], &[]).is_accept());
}

#[tokio::test]
async fn a_repair_that_keeps_every_test_is_accepted() {
    let case = Case::repairing();
    let bundle = case.attempt(&[("a_holds", "strong"), NEW, ("c_holds", "strong")]);
    let reviewed = case.review(&bundle, [list([brk("b_holds")])]).await;
    assert_eq!(reviewed.accepted(), "fine");
}

/// What the reviewer says itself stays, and the missing test comes with it.
#[tokio::test]
async fn a_change_request_names_the_missing_test_too() {
    let mut case = Case::repairing();
    case.verdict =
        json!({ "kind": "change_requested", "summary": "no", "reasons": [{ "severity": "error", "file": CODE_FILE, "message": "slow" }] })
            .to_string();
    let bundle = case.attempt(&[("c_holds", "strong")]);
    let reviewed = case.review(&bundle, []).await;
    let files: Vec<&str> = reviewed.issues().iter().map(|i| i.file.as_str()).collect();
    assert_eq!(files, [CODE_FILE, "tests/abc.rs: a_holds"]);
}

/// For every other Work, the reviewer judges it: its plan can demand other behaviour.
#[tokio::test]
async fn another_work_may_remove_a_test() {
    let mut case = Case::repairing();
    case.work.fixes_audit = None;
    let bundle = case.attempt(&[("a_holds", "strong"), NEW]);
    let reviewed = case.review(&bundle, [list([brk("b_holds")])]).await;
    assert_eq!(reviewed.accepted(), "fine");
}

/// Its proofs are there without a configured check too.
#[tokio::test]
async fn the_checks_of_a_repair_run_without_a_configured_one() {
    let mut case = Case::repairing();
    case.commands.clear();
    let bundle = case.attempt(&[("a_holds", "strong"), ("c_holds", "strong"), NEW]);
    assert_eq!(case.review(&bundle, []).await.runs, 1);
    assert_eq!(case.last_review().check_run_ids.len(), 1);
    case.work.fixes_audit = None;
    assert_eq!(case.review(&bundle, []).await.runs, 0);
}
