use super::*;
use crate::audit::AuditFinding;

fn audit(round: u32) -> Audit {
    Audit::new("pl-one".parse().unwrap(), round, None, "c1".to_string())
}

fn repair(audit: &Audit, direction: Option<usize>) -> Work {
    let mut work = Work::new(audit.plan_id.clone(), "Repair".to_string());
    work.fixes_audit = Some(audit.id.clone());
    work.direction = direction;
    work
}

#[test]
fn repairs_stand_in_the_order_of_their_rounds_and_answers() {
    let (first, second) = (audit(1), audit(2));
    let phase = Work::new(first.plan_id.clone(), "Phase".to_string());
    // As the store can list them: the one that changed last comes first.
    let works = [
        repair(&second, Some(1)),
        repair(&second, Some(0)),
        phase,
        repair(&first, None),
    ];
    let ordered: Vec<_> = repairs(&[first, second], &works).iter().map(|w| &w.id).collect();
    assert_eq!(ordered, [&works[3].id, &works[1].id, &works[0].id]);
}

#[test]
fn an_answer_is_about_the_findings_that_were_open_then() {
    let mut audit = audit(1);
    audit.findings = vec![AuditFinding {
        blocking: true,
        ..AuditFinding::default()
    }];
    let direction = Direction {
        findings: vec![1],
        red_checks: Vec::new(),
        cause: "why".to_string(),
        answer: DirectionAnswer::GiveUp,
    };
    assert!(direction.is_about_what_is_open(&audit));
    audit.findings[0].dismissed = Some("the plan allows it".to_string());
    assert!(!direction.is_about_what_is_open(&audit));
}

/// The recorded answer about the third audit of `riki`, from before an answer had changes.
#[test]
fn a_question_from_before_the_changes_is_read_and_stays_as_it_was() {
    let stored = include_str!("../../tests/fixtures/riki-design-direction.json");
    let direction: Direction = serde_json::from_str(stored).unwrap();
    assert_eq!(direction.findings, [7, 8, 9]);
    let DirectionAnswer::Design {
        question,
        changes,
        proof,
    } = &direction.answer
    else {
        panic!("{direction:?}")
    };
    assert!(question.ends_with("Do you choose A, B or C?"), "{question}");
    assert_eq!((changes.as_slice(), proof.as_str()), (&[][..], ""));
    let row: serde_json::Value = serde_json::from_str(stored).unwrap();
    assert_eq!(serde_json::to_value(&direction).unwrap(), row);
}

#[test]
fn an_answer_keeps_its_changes_and_its_proof() {
    let answer = DirectionAnswer::Design {
        question: "which one?".to_string(),
        changes: vec![ProposedChange {
            item: 22,
            text: "Show one line".to_string(),
        }],
        proof: "finding 7".to_string(),
    };
    let row = serde_json::to_value(&answer).unwrap();
    let expected = serde_json::json!({ "design": {
        "question": "which one?", "changes": [{ "item": 22, "text": "Show one line" }], "proof": "finding 7",
    } });
    assert_eq!(row, expected);
    assert_eq!(serde_json::from_value::<DirectionAnswer>(row).unwrap(), answer);
}
