use domain::AuditLook;

use super::*;

/// One sentence per kind, and whether somebody looked at it.
fn audit(sentences: &[(SentenceKind, bool)], outcome: ReviewerOutcome) -> Audit {
    let mut audit = Audit::new(PlanId::new(), 1, None, "c1".to_string());
    audit.reviewer("opus").outcome = Some(outcome);
    audit.reviewer("opus").spent_micros = 1_230_000;
    let numbered = sentences.iter().enumerate();
    audit.sentences = numbered
        .map(|(at, (kind, is_seen))| AuditSentence {
            number: at + 1,
            kind: *kind,
            heading: "Goals".to_string(),
            text: format!("sentence\n{}", at + 1),
            looks: is_seen
                .then(|| AuditLook {
                    model: "opus".to_string(),
                    cut_off: None,
                })
                .into_iter()
                .collect(),
            unseen: None,
        })
        .collect();
    audit
}

use ReviewerOutcome::{Failed, Finished, OutOfMoney};
use SentenceKind::{Criterion, Decision, Requirement, Rule};

#[test]
fn an_audit_that_looked_at_everything_has_no_gap() {
    let mut full = audit(&[(Rule, true), (Decision, true)], Finished);
    full.degraded = vec!["from before".to_string()];
    assert_eq!(conclude(&mut full), Ok(()));
    assert!(full.degraded.is_empty());
}

#[test]
fn a_gap_outside_of_the_goals_is_named() {
    let mut gap = audit(&[(Rule, true), (Decision, false), (Criterion, false)], OutOfMoney);
    gap.sentences[1].unseen = Some("the model refused\nto look".to_string());
    assert_eq!(conclude(&mut gap), Ok(()));
    assert_eq!(
        gap.degraded,
        [
            "nobody looked at [2] sentence\\n2 (the model refused\\nto look)",
            "nobody looked at [3] sentence\\n3 (the money of the audit ran out before)"
        ]
    );
}

#[test]
fn a_goal_that_nobody_looked_at_keeps_the_plan() {
    let mut gap = audit(&[(Rule, true), (Rule, false), (Decision, false)], OutOfMoney);
    let why = conclude(&mut gap).unwrap_err();
    assert_eq!(
        why,
        "the final audit has cost $1.23, and nobody has looked at this part of the plan:\n\
         - [2] sentence\\n2 (the money of the audit ran out before)"
    );
    assert!(gap.degraded.is_empty());
}

/// Also in a plan without goals, and in one without any sentence.
#[test]
fn an_audit_without_a_look_is_never_clean() {
    let mut nothing = audit(&[(Requirement, false), (Decision, false)], OutOfMoney);
    let why = conclude(&mut nothing).unwrap_err();
    assert!(why.contains("- [1] ") && why.contains("- [2] "), "{why}");
    assert!(conclude(&mut audit(&[], Finished)).is_err());
    assert_eq!(
        conclude(&mut audit(&[(Requirement, true), (Requirement, false)], OutOfMoney)),
        Ok(())
    );
}

#[test]
fn a_reviewer_that_failed_keeps_the_plan() {
    let mut failed = audit(&[(Rule, true), (Decision, false)], Failed("no key".to_string()));
    assert_eq!(
        conclude(&mut failed).unwrap_err(),
        "no reviewer finished the final audit: no key"
    );
    let unseen = failed.sentences[1].unseen.as_deref();
    assert_eq!(unseen, Some("no reviewer finished the final audit: no key"));
}

#[test]
fn a_work_is_given_up_when_it_was_abandoned_or_replaced() {
    let work = |title: &str, status: WorkStatus| {
        let mut work = Work::new(PlanId::new(), title.to_string());
        work.status = status;
        work
    };
    let works = [
        work("built", WorkStatus::Done),
        work("abandoned", WorkStatus::Abandoned),
        work("replaced", WorkStatus::Superseded),
    ];
    assert_eq!(given_up(&works), ["abandoned", "replaced"]);
}
