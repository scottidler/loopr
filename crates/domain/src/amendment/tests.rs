#![allow(clippy::unwrap_used)]

use serde_json::json;

use super::*;
use crate::PlanStatus;

fn waiting() -> Amendment {
    Amendment {
        changes: vec![Change {
            item: 22,
            was: "2. Show all".to_string(),
            now: "2. Show one line".to_string(),
        }],
        proof: "`cargo test` fails".to_string(),
        by: AmendedBy::Director,
        audit: Some("au-one".parse().unwrap()),
        direction: Some(0),
        tip: Some("c1".to_string()),
        after: 1,
        protected: vec![22],
        checks: vec![
            ReviewerCheck {
                model: "a".to_string(),
                check: AmendmentCheck::Keeps,
            },
            ReviewerCheck {
                model: "b".to_string(),
                check: AmendmentCheck::Changes {
                    items: vec![13],
                    why: "less is shown".to_string(),
                },
            },
            ReviewerCheck {
                model: "c".to_string(),
                check: AmendmentCheck::NoAnswer {
                    why: "no login".to_string(),
                },
            },
            ReviewerCheck {
                model: "codex".to_string(),
                check: AmendmentCheck::NotAsked {
                    why: "the first said no".to_string(),
                },
            },
        ],
        applied_at: None,
        applied_by: None,
    }
}

#[test]
fn an_amendment_survives_the_way_through_json() {
    let waiting = waiting();
    let applied = Amendment {
        by: AmendedBy::Author,
        audit: None,
        direction: None,
        tip: None,
        applied_at: Some(7),
        applied_by: Some(AppliedBy::Author),
        ..waiting.clone()
    };
    for amendment in [waiting, applied] {
        let text = serde_json::to_string(&amendment).unwrap();
        assert_eq!(serde_json::from_str::<Amendment>(&text).unwrap(), amendment);
    }
}

#[test]
fn the_json_has_the_names_of_the_planning_doc() {
    let row = serde_json::to_value(waiting()).unwrap();
    assert_eq!(row["by"], "director");
    assert_eq!(
        row["changes"][0],
        json!({"item": 22, "was": "2. Show all", "now": "2. Show one line"})
    );
    assert_eq!(row["checks"][0], json!({"model": "a", "check": "keeps"}));
    assert_eq!(
        row["checks"][1]["check"],
        json!({"changes": {"items": [13], "why": "less is shown"}})
    );
    assert_eq!(row["checks"][2]["check"], json!({"no-answer": {"why": "no login"}}));
    assert_eq!(
        row["checks"][3]["check"],
        json!({"not-asked": {"why": "the first said no"}})
    );
    assert_eq!(serde_json::to_value(AppliedBy::Loopr).unwrap(), "loopr");
}

#[test]
fn a_field_that_nobody_knows_is_refused() {
    let row = json!({"item": 1, "text": "x", "number": 2});
    assert!(serde_json::from_value::<ProposedChange>(row).is_err());
    let mut row = serde_json::to_value(waiting()).unwrap();
    row["undone"] = json!(true);
    assert!(serde_json::from_value::<Amendment>(row).is_err());
}

#[test]
fn only_a_mark_with_a_blank_behind_it_begins_an_entry() {
    for (line, mark) in [
        ("- it", Some("-")),
        ("*\tit", Some("*")),
        ("+", Some("+")),
        ("2. it", Some("2.")),
        ("13) it", Some("13)")),
        ("**Bold** words", None),
        ("-c color.remote=false", None),
        ("2.5 is a number", None),
        ("502 is a code", None),
        ("1234567890. it", None),
        ("", None),
    ] {
        assert_eq!(entry_mark(line), mark, "{line}");
    }
}

/// A Plan with a waiting amendment from the only answer about its last audit.
fn plan_that_waits() -> (crate::Plan, crate::Audit) {
    let mut plan = crate::Plan::new("a plan".to_string());
    let mut audit = crate::Audit::new(plan.id.clone(), 1, None, "c1".to_string());
    audit.findings = vec![crate::AuditFinding {
        blocking: true,
        ..Default::default()
    }];
    audit.directions = vec![crate::Direction {
        findings: vec![1],
        red_checks: Vec::new(),
        cause: "it".to_string(),
        answer: crate::DirectionAnswer::GiveUp,
    }];
    plan.amendments = vec![Amendment {
        audit: Some(audit.id.clone()),
        direction: Some(0),
        tip: Some("c1".to_string()),
        after: 0,
        ..waiting()
    }];
    (plan, audit)
}

/// Each of these ends the time in which it can be applied.
#[test]
fn a_change_waits_only_while_everything_is_as_it_was() {
    use AmendmentStanding::{Applied, Void, Waiting};
    let (plan, audit) = plan_that_waits();
    let standing = |plan: &crate::Plan, audits: &[crate::Audit], tip: Option<&str>| {
        plan.standing_of(&plan.amendments[0], audits, tip)
    };
    let one = std::slice::from_ref(&audit);
    assert_eq!(standing(&plan, one, Some("c1")), Waiting);
    assert_eq!(standing(&plan, one, None), Waiting);
    let mut over = plan.clone();
    for status in [PlanStatus::Abandoned, PlanStatus::Superseded, PlanStatus::Complete] {
        over.status = status;
        assert_eq!(standing(&over, one, Some("c1")), Void("the Plan has ended"), "{status}");
    }
    over.status = PlanStatus::Stalled;
    assert_eq!(standing(&over, one, None), Waiting);
    assert_eq!(standing(&plan, one, Some("c2")), Void("the branch has changed"));
    assert_eq!(standing(&plan, &[], None), Void("another round of the audit has begun"));

    let newer = crate::Audit::new(plan.id.clone(), 2, None, "c1".to_string());
    let both = [audit.clone(), newer];
    assert_eq!(
        standing(&plan, &both, None),
        Void("another round of the audit has begun")
    );
    let mut dismissed = audit.clone();
    dismissed.findings[0].dismissed = Some("no".to_string());
    assert_eq!(
        standing(&plan, &[dismissed], None),
        Void("what it is about is not open any more")
    );
    let mut again = audit.clone();
    again.directions.push(audit.directions[0].clone());
    assert_eq!(standing(&plan, &[again], None), Void("the Director has answered again"));

    let mut changed = plan.clone();
    changed.amendments.push(Amendment {
        applied_at: Some(1),
        ..plan.amendments[0].clone()
    });
    assert_eq!(
        standing(&changed, one, None),
        Void("the text of the plan was changed after it was written")
    );
    assert_eq!(changed.standing_of(&changed.amendments[1], &both, Some("c9")), Applied);
    assert_eq!(changed.applied_amendments().count(), 1);
}

#[test]
fn a_plan_from_before_the_changes_reads_as_one_without() {
    let mut row = serde_json::to_value(plan_that_waits().0).unwrap();
    row.as_object_mut().unwrap().remove("amendments").unwrap();
    let plan: crate::Plan = serde_json::from_value(row).unwrap();
    assert!(plan.amendments.is_empty());
}
