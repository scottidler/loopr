use domain::{AuditFinding, AuditOutcome, PlanId, Proof};

use super::*;

const PLAN: &str = "## Goals\n\n- a list\n- a table\n\n## Steps\n\n- a step\n\n## Decisions\n\n- in Rust\n";

fn finding(sentence: usize, blocking: bool) -> AuditFinding {
    AuditFinding {
        blocking,
        sentence: Some(sentence),
        proof: Some(Proof {
            start_command: String::new(),
            script: String::new(),
            old: Default::default(),
            new: Default::default(),
        }),
        ..AuditFinding::default()
    }
}

fn rounds(findings: Vec<AuditFinding>) -> (Audit, Audit) {
    let plan = PlanId::new();
    let mut last = Audit::new(plan.clone(), 1, None, "c1".to_string());
    last.outcome = Some(AuditOutcome::Reviewed);
    last.findings = findings;
    let mut next = Audit::new(plan, 2, None, "c2".to_string());
    next.follows = Some("c1".to_string());
    (last, next)
}

fn shown(audit: &Audit, last: &Audit) -> Vec<(usize, bool)> {
    let sentences = sentences(audit, &Plan::new(PLAN.to_string()), &[], Some(last));
    sentences.iter().map(|s| (s.number, s.was_broken)).collect()
}

#[test]
fn a_later_round_has_the_goals_and_what_was_broken() {
    let mut dismissed = finding(2, true);
    dismissed.dismissed = Some("no".to_string());
    let (last, mut next) = rounds(vec![finding(1, true), dismissed, finding(4, false), finding(3, true)]);
    assert_eq!(shown(&next, &last), [(1, true), (2, false), (3, true)]);
    // After an audit that was skipped, there is nothing to build on.
    next.follows = None;
    assert_eq!(shown(&next, &last), [(1, false), (2, false), (4, false)]);
}

#[test]
fn the_findings_are_taken_over_once() {
    let (last, mut next) = rounds(vec![finding(1, true)]);
    assert!(is_due(&next, Some(&last)));
    next.findings = vec![finding(1, true)];
    assert!(is_due(&next, Some(&last)), "that one is new");
    next.findings[0].repeats = Some(last.id.clone());
    assert!(!is_due(&next, Some(&last)));

    let (mut last, next) = rounds(vec![finding(1, true)]);
    last.findings[0].proof = None;
    assert!(!is_due(&next, Some(&last)) && !is_due(&next, None));
}
