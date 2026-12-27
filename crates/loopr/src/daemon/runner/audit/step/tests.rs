#![allow(clippy::unwrap_used)]

use domain::{AuditFinding, AuditOutcome, PlanId, WorkStatus};

use super::*;

const TIP: &str = "c9";
const ROUNDS: u32 = 2;

fn unfinished(round: u32) -> Audit {
    Audit::new(PlanId::new(), round, None, TIP.to_string())
}

fn found(round: u32, defects: &[&str]) -> Audit {
    let mut audit = unfinished(round);
    audit.outcome = Some(AuditOutcome::Reviewed);
    audit.findings = defects
        .iter()
        .map(|defect| AuditFinding {
            defect: defect.to_string(),
            blocking: true,
            dismissed: None,
            proof: None,
            sentence: None,
            found_by: None,
        })
        .collect();
    audit
}

fn work(status: WorkStatus, fixes: Option<&Audit>) -> Work {
    let mut work = Work::new(PlanId::new(), "w".to_string());
    work.status = status;
    work.fixes_audit = fixes.map(|a| a.id.clone());
    work
}

fn next(audits: &[Audit], works: &[Work], tip: &str) -> Step {
    let mut all = vec![work(WorkStatus::Done, None)];
    all.extend_from_slice(works);
    next_step(audits, &all, tip, ROUNDS)
}

#[test]
fn it_begins_and_begins_again() {
    assert_eq!(next(&[], &[], TIP), Step::Begin { round: 1 });
    let cut_short = unfinished(1);
    assert_eq!(
        next(std::slice::from_ref(&cut_short), &[], TIP),
        Step::BeginAgain(cut_short)
    );
}

#[test]
fn an_audit_without_an_open_finding_completes_only_its_own_commit() {
    assert_eq!(next(&[found(1, &[])], &[], TIP), Step::Complete);
    assert_eq!(next(&[found(1, &[])], &[], "c10"), Step::Begin { round: 2 });
    assert_eq!(next(&[found(2, &[])], &[], "c10"), Step::Begin { round: 3 });
}

#[test]
fn a_finding_gets_one_fix_and_then_another_round() {
    let first = found(1, &["it writes outside"]);
    let audits = [first.clone()];
    assert_eq!(next(&audits, &[], TIP), Step::Fix(first.clone()));
    let open = work(WorkStatus::Pending, Some(&first));
    assert_eq!(next(&audits, &[open], TIP), Step::Build);
    // Also a fix that was given up: the next audit says what is left.
    for ended in [WorkStatus::Done, WorkStatus::Abandoned] {
        let fix = work(ended, Some(&first));
        assert_eq!(next(&audits, &[fix], TIP), Step::Begin { round: 2 }, "{ended}");
    }
}

/// Also one that does not fix an audit: the operator can bring a Work back.
#[test]
fn an_open_work_comes_first() {
    let open = work(WorkStatus::Blocked, None);
    assert_eq!(next(&[found(2, &["x"])], &[open], TIP), Step::Build);
}

#[test]
fn an_open_finding_after_the_last_round_stalls_and_names_the_commits() {
    let mut first = found(1, &["it writes outside"]);
    first.head_commit = "c5".to_string();
    let last = found(2, &["it still writes outside", "it deletes"]);
    let fix = work(WorkStatus::Done, Some(&first));
    let audits = [first, last.clone()];
    let Step::Stall(reason) = next(&audits, std::slice::from_ref(&fix), TIP) else {
        panic!("no stall");
    };
    assert_eq!(
        reason,
        format!(
            "the last audit ({}, round 2) of commit c9 has blocking findings that are still open:\n\
             - it still writes outside\n- it deletes\nThe commit before the last fix is c5",
            last.id
        )
    );
    // Somebody changed the branch, so the finding may be gone.
    assert_eq!(next(&audits, &[fix], "c10"), Step::Begin { round: 3 });
}

#[test]
fn a_dismissed_finding_is_not_open() {
    let mut last = found(2, &["it writes outside"]);
    last.findings[0].dismissed = Some("not demanded".to_string());
    assert_eq!(next(&[last.clone()], &[], TIP), Step::Complete);
    assert_eq!(next(&[last], &[], "c10"), Step::Begin { round: 3 });
}
