use domain::{AmendedBy, AppliedBy, Change, PlanId, Proof};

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
    let sentences = sentences(audit, &Plan::new(PLAN.to_string()), &[], Some(last), &[]);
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
    assert!(is_due(&next, Some(&last), &[]));
    next.findings = vec![finding(1, true)];
    assert!(is_due(&next, Some(&last), &[]), "that one is new");
    next.findings[0].repeats = Some(last.id.clone());
    assert!(!is_due(&next, Some(&last), &[]));

    let (mut last, next) = rounds(vec![finding(1, true)]);
    last.findings[0].proof = None;
    assert!(!is_due(&next, Some(&last), &[]) && !is_due(&next, None, &[]));
}

// ---------- After a change to the plan ----------

/// The Plan with one applied amendment per entry, each with new words for these items.
fn amended(amendments: &[&[usize]]) -> Plan {
    let mut plan = Plan::new(PLAN.to_string());
    let all = amendments.iter().map(|items| Amendment {
        changes: items
            .iter()
            .map(|item| Change {
                item: *item,
                was: "old".to_string(),
                now: "new".to_string(),
            })
            .collect(),
        proof: String::new(),
        by: AmendedBy::Director,
        audit: None,
        direction: None,
        tip: None,
        after: 0,
        protected: Vec::new(),
        checks: Vec::new(),
        applied_at: Some(1),
        applied_by: Some(AppliedBy::Loopr),
    });
    plan.amendments = all.collect();
    plan
}

/// Finding 1 is about a goal, finding 2 about the step that changed, finding 3 about it too
/// and dismissed.
fn after_a_change() -> (Plan, Audit, Audit) {
    let mut dismissed = finding(3, true);
    dismissed.dismissed = Some("the old words allow it".to_string());
    let (last, mut next) = rounds(vec![finding(1, true), finding(3, true), dismissed]);
    next.due = Some(AuditDue::All);
    next.amendments = 1;
    (amended(&[&[3]]), last, next)
}

#[test]
fn only_what_changed_since_the_last_look_is_a_changed_item() {
    let plan = amended(&[&[4, 1], &[3], &[2]]);
    let (mut last, mut next) = rounds(Vec::new());
    last.amendments = 1;
    next.amendments = 2;
    let of = |next: &Audit, earlier: &[Audit]| changed_items(next, &plan, earlier);
    assert_eq!(of(&next, std::slice::from_ref(&last)), [3], "the third one came later");
    assert_eq!(of(&next, &[]), [1, 3, 4]);
    // A round that looked at nothing has not seen the change before it.
    let mut skipped = last.clone();
    skipped.outcome = Some(AuditOutcome::Skipped);
    skipped.amendments = 2;
    assert_eq!(of(&next, &[last.clone(), skipped]), [3]);
    next.amendments = 1;
    assert!(of(&next, &[last]).is_empty());
}

#[test]
fn after_a_change_everything_that_binds_is_due_and_the_changed_item_too() {
    use SentenceKind::{Amended, Decision, Rule};
    let (plan, last, next) = after_a_change();
    let all = sentences(&next, &plan, &[], Some(&last), &[3]);
    let found: Vec<_> = all.iter().map(|s| (s.number, s.kind, s.was_broken)).collect();
    let expected = [
        (1, Rule, true),
        (2, Rule, false),
        (3, Amended, true),
        (4, Decision, false),
    ];
    assert_eq!(found, expected);
    assert!(all.iter().all(|s| next.needs_own_look(s)));
}

/// The finding about the changed item is closed, and so is its dismissal.
#[test]
fn the_proof_of_a_finding_about_a_changed_item_is_not_taken_over() {
    let (_, last, next) = after_a_change();
    let taken: Vec<bool> = last.findings.iter().map(|f| is_taken_over(f, &[3])).collect();
    assert_eq!(taken, [true, false, false]);
    assert!(is_due(&next, Some(&last), &[3]));
    assert!(!is_due(&next, Some(&last), &[1, 3]), "nothing is left to run");
    let mut of_nothing = finding(3, true);
    of_nothing.sentence = None;
    assert!(
        is_taken_over(&of_nothing, &[3]),
        "an old row does not say what it is about"
    );
}

/// To the audit, "Goals for riki" is a heading like any other. The guard reads it as goals, and
/// whoever let the change through has looked at it last.
#[test]
fn after_a_change_every_goal_that_the_guard_knows_is_due() {
    let doc = "# A tool\n\n## Goals\n\n- It prints a list\n\n## Goals for riki\n\n- It is fast\n- Observed on main: it is \
               slow\n\n## Out of scope here\n\n- A network\n\n## Design\n\n- One file\n\n## Implementation Plan\n\n### Phase 1: \
               Build it\n\n- Write the file\n- **Success criteria:**\n  - It builds\n";
    let mut plan = amended(&[&[5]]);
    plan.goal = doc.to_string();
    plan.doc = Some(decomposer::read_doc(doc, "acme/tool").unwrap().source("acme/tool"));
    let (last, mut next) = rounds(Vec::new());
    next.due = Some(AuditDue::All);
    next.amendments = 1;
    let of = |next: &Audit, changed: &[usize]| {
        let all = sentences(next, &plan, &[], Some(&last), changed);
        all.iter().map(|s| (s.number, s.kind)).collect::<Vec<_>>()
    };
    use SentenceKind::{Amended, Rule};
    let all = of(&next, &[5]);
    assert_eq!(
        all[..3],
        [(1, Rule), (2, Rule), (4, Rule)],
        "a goal of its own each: {all:?}"
    );
    assert!(
        all.contains(&(5, Amended)) && all.iter().all(|(number, _)| *number != 3),
        "{all:?}"
    );
    // Without a change, the audit has the goals that it knows, as before.
    next.amendments = 0;
    next.follows = None;
    assert!(of(&next, &[]).iter().all(|(number, _)| ![2, 4].contains(number)));
}
