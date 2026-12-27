#![allow(clippy::unwrap_used)]

use super::*;

fn finished(findings: Vec<AuditFinding>) -> Audit {
    let mut audit = Audit::new(PlanId::new(), 1, None, "c1".to_string());
    audit.outcome = Some(AuditOutcome::Reviewed);
    audit.findings = findings;
    audit
}

fn finding(blocking: bool, dismissed: Option<&str>) -> AuditFinding {
    AuditFinding {
        defect: "it writes outside of its folder".to_string(),
        blocking,
        dismissed: dismissed.map(str::to_string),
        proof: None,
    }
}

#[test]
fn a_finished_audit_allows_the_commit_that_it_looked_at() {
    let audit = finished(vec![finding(false, None), finding(true, Some("not demanded"))]);
    assert!(audit.allows_completion_at("c1"));
    assert!(!audit.allows_completion_at("c2"), "the branch has moved");
}

#[test]
fn an_open_finding_or_a_missing_end_allows_nothing() {
    let open = finished(vec![finding(true, Some("not demanded")), finding(true, None)]);
    assert_eq!(open.open_findings().count(), 1);
    assert!(!open.allows_completion_at("c1"));

    let mut unfinished = finished(Vec::new());
    unfinished.outcome = None;
    assert!(!unfinished.allows_completion_at("c1"));
}

#[test]
fn a_row_with_the_required_fields_alone_loads() {
    let row = r#"{"id": "ad-abc12", "plan_id": "pl-abc12", "updated_at": 1, "created_at": 1,
        "round": 1, "head_commit": "c1"}"#;
    let audit: Audit = serde_json::from_str(row).unwrap();
    assert_eq!((audit.base_commit, audit.outcome), (None, None));
    assert!(audit.interruptions.is_empty() && audit.findings.is_empty());
}

#[test]
fn an_old_finding_has_no_proof() {
    let row = r#"{"defect": "it writes outside of its folder", "blocking": true}"#;
    let finding: AuditFinding = serde_json::from_str(row).unwrap();
    assert_eq!((finding.dismissed, finding.proof), (None, None));
}

#[test]
fn two_equal_runs_are_a_verdict_and_nothing_else_is() {
    let verdict = |exits: &[i32]| {
        let run = |&exit_code: &i32| ProofRun {
            exit_code,
            output: String::new(),
        };
        let runs = exits.iter().map(run).collect();
        ProofRuns { not_run: None, runs }.verdict()
    };
    assert_eq!(verdict(&[0, 0]), ProofVerdict::Holds);
    assert_eq!(verdict(&[10, 10]), ProofVerdict::Broken);
    for exits in [&[0, 10][..], &[10, 0], &[1, 1], &[101, 101], &[0], &[10], &[]] {
        assert_eq!(verdict(exits), ProofVerdict::CouldNotTell, "{exits:?}");
    }
}
