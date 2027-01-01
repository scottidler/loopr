#![allow(clippy::unwrap_used)]

use domain::{AuditId, BackgroundItem, Direction, DirectionAnswer};

use super::*;

fn amendment(items: &[usize]) -> Amendment {
    let changes = items.iter().map(|item| Change {
        item: *item,
        was: format!("old {item}"),
        now: format!("new {item}\n# no heading"),
    });
    Amendment {
        changes: changes.collect(),
        proof: "finding 1".to_string(),
        by: AmendedBy::Director,
        audit: Some(AuditId::new()),
        direction: Some(0),
        tip: None,
        after: 0,
        protected: Vec::new(),
        checks: Vec::new(),
        applied_at: None,
        applied_by: None,
    }
}

fn applied(items: &[usize], by: AppliedBy) -> Amendment {
    Amendment {
        applied_at: Some(1),
        applied_by: Some(by),
        ..amendment(items)
    }
}

fn plan(amendments: Vec<Amendment>) -> Plan {
    let mut plan = Plan::new("- a list".to_string());
    plan.amendments = amendments;
    plan
}

fn check(check: AmendmentCheck) -> ReviewerCheck {
    ReviewerCheck {
        model: "sonnet".to_string(),
        check,
    }
}

#[test]
fn the_newest_change_comes_first_and_each_says_what_became_of_it() {
    let mut waits = amendment(&[3]);
    waits.after = 2;
    waits.protected = vec![3, 5];
    let mut plan = plan(vec![
        applied(&[1], AppliedBy::Loopr),
        amendment(&[2]),
        applied(&[2], AppliedBy::Author),
        waits.clone(),
    ]);
    plan.amendments[2].by = AmendedBy::Author;
    let mut audit = Audit::new(plan.id.clone(), 1, None, "c1".to_string());
    audit.id = waits.audit.clone().unwrap();
    audit.directions = vec![Direction {
        findings: Vec::new(),
        red_checks: Vec::new(),
        cause: String::new(),
        answer: DirectionAnswer::GiveUp,
    }];
    let all = shown(&plan, Some(&[audit]), None);
    let states: Vec<_> = all
        .iter()
        .map(|a| (a.number, a.by.as_str(), a.state.as_str()))
        .collect();
    assert_eq!(
        states,
        [
            (
                4,
                "the Director",
                "waits for you: only you can change [3], [5], because the plan promises or records something there"
            ),
            (3, "the author", "applied by the author"),
            (
                2,
                "the Director",
                "void: the text of the plan was changed after it was written"
            ),
            (
                1,
                "the Director",
                "applied by loopr: everybody who checks a change said that the plan keeps its promises"
            ),
        ]
    );
}

/// Neither "waits" nor "void" would be known.
#[test]
fn without_the_audits_only_an_applied_change_has_a_state() {
    let plan = plan(vec![applied(&[1], AppliedBy::Author), amendment(&[2])]);
    let all = shown(&plan, None, None);
    assert!(
        all[0].state.starts_with("not applied. The audits cannot be read"),
        "{}",
        all[0].state
    );
    assert_eq!(all[1].state, "applied by the author");
}

#[test]
fn why_it_waits_follows_from_what_was_said() {
    let mut waits = amendment(&[3]);
    assert!(why_it_waits(&waits).contains("`audit.max-amendments`"));
    waits.checks = vec![check(AmendmentCheck::Keeps)];
    assert!(why_it_waits(&waits).contains("less than `audit.next-round-cost-usd` is left"));
    waits.checks = vec![check(AmendmentCheck::NoAnswer {
        why: "no\nkey".to_string(),
    })];
    assert!(why_it_waits(&waits).contains("A revival of the Plan asks again"));
    assert_eq!(checked(&waits.checks[0]), "sonnet: no answer that counts: no\\nkey");
    let objects = AmendmentCheck::Changes {
        items: vec![1, 2],
        why: "less".to_string(),
    };
    waits.checks.push(check(objects));
    assert!(why_it_waits(&waits).contains("does not keep its promises"));
    assert_eq!(
        checked(&waits.checks[1]),
        "sonnet: the plan does not keep [1], [2]: less"
    );
    assert_eq!(
        checked(&check(AmendmentCheck::Keeps)),
        "sonnet: the plan keeps its promises"
    );
}

/// The words of a model open no heading.
#[test]
fn the_summary_has_the_old_and_the_new_words() {
    let mut done = applied(&[2], AppliedBy::Loopr);
    done.checks = vec![check(AmendmentCheck::Keeps)];
    let mut out = String::new();
    render(&mut out, &shown(&plan(vec![done]), Some(&[]), None));
    let words = "### Change 1, by the Director\n\n**State:** applied by loopr: everybody who checks a change said that \
                 the plan keeps its promises\n\n- Item 2:\n\n  ```\n  -old 2\n  +new 2\n  +# no heading\n  ```\n\n\
                 What shows that the plan could not stay:\n\n```\nfinding 1\n```\n\n\
                 - sonnet: the plan keeps its promises\n";
    assert!(out.contains(words), "{out}");
    let mut nothing = String::new();
    render(&mut nothing, &[]);
    assert!(nothing.is_empty());
}

/// The copies in the records stay as they were.
#[test]
fn a_copy_of_the_plan_is_shown_with_the_words_of_today() {
    let item = |number: usize, context: &str| BackgroundItem {
        number,
        text: format!("old {number}"),
        headings: Vec::new(),
        context: vec![context.to_string()],
        reason: "design".to_string(),
        checked_by_no_work: false,
    };
    let mut plan = plan(vec![applied(&[2], AppliedBy::Loopr), amendment(&[3])]);
    plan.background = Some(vec![item(2, "above"), item(3, "old 2")]);
    let shown = with_current_background(plan).background.unwrap_or_default();
    assert_eq!(shown[0].text, "new 2\n# no heading (changed since the build)");
    assert_eq!(shown[1].text, "old 3", "that change only waits");
    assert_eq!(shown[1].context, ["new 2\n# no heading"]);
}
