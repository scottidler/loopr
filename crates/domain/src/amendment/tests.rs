#![allow(clippy::unwrap_used)]

use serde_json::json;

use super::*;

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
