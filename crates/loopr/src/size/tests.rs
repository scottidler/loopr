use domain::PlanId;
use ipc::ShownAudit;
use serde_json::json;

use super::*;

/// A small text whose items make a big record: each one has the long lead-in as context.
fn with_a_long_lead_in(entries: usize) -> String {
    let lead_in = "l".repeat(1_100);
    format!("## References\n\n{lead_in}:\n\n{}", "- a\n".repeat(entries))
}

fn record(background: Vec<BackgroundItem>, audits: Vec<ShownAudit>) -> Value {
    let mut plan = Plan::new("- build it".to_string());
    plan.background = Some(background);
    json!(RecordResult::Plan(ShownPlan {
        audits,
        amendments: Vec::new(),
        intent: Vec::new(),
        plan,
        left_out: None
    }))
}

fn item(number: usize, context: &str) -> BackgroundItem {
    BackgroundItem {
        number,
        text: "a".to_string(),
        headings: Vec::new(),
        context: vec![context.to_string()],
        reason: "é".repeat(150),
        checked_by_no_work: false,
    }
}

fn read(record: Value) -> ShownPlan {
    match serde_json::from_value(record).unwrap() {
        RecordResult::Plan(shown) => shown,
        other => panic!("{other:?}"),
    }
}

#[test]
fn a_small_plan_with_a_too_big_record_is_refused() {
    let small = with_a_long_lead_in(1_000);
    assert!(small.len() < 6_000, "{}", small.len());
    let why = why_too_big(&Plan::new(small)).unwrap();
    assert!(why.contains("Shorten a long text above a long list"), "{why}");
    assert!(why.contains(&format!("at most {MAX_RECORD_BYTES}.")), "{why}");
    assert_eq!(why_too_big(&Plan::new(with_a_long_lead_in(100))), None);
}

#[test]
fn what_json_adds_to_a_text_counts() {
    let escaped = "\u{1}".repeat(MAX_RECORD_BYTES / 6);
    assert!(why_too_big(&Plan::new(escaped)).is_some());
    let plain = "x".repeat(MAX_RECORD_BYTES / 6);
    assert_eq!(why_too_big(&Plan::new(plain)), None);
}

#[test]
fn a_record_that_fits_stays_as_it_is() {
    let whole = record(vec![item(1, &"c".repeat(MAX_RECORD_BYTES / 2))], Vec::new());
    let mut shown = whole.clone();
    assert!(fit(&mut shown));
    assert_eq!(shown, whole);
}

#[test]
fn the_long_texts_of_a_too_long_record_are_cut_and_say_so() {
    let context = "é".repeat(2_000);
    let items = (1..=500).map(|number| item(number, &context)).collect();
    let mut shown = record(items, Vec::new());
    assert!(fit(&mut shown));
    assert!(bytes_of(&shown) <= MAX_RECORD_BYTES);
    let shown = read(shown);
    let background = shown.plan.background.unwrap();
    assert_eq!(background.len(), 500, "every item is there");
    assert!(background[499].context[0].len() <= 1_000);
    assert!(background[499].context[0].ends_with(CUT));
    assert_eq!(background[499].reason, "é".repeat(150), "a short text stays");
    assert_eq!(shown.left_out, None);
}

#[test]
fn what_is_too_many_is_left_out_and_the_plan_says_so() {
    let items = (1..=10_000).map(|number| item(number, "c")).collect();
    let audit = ShownAudit {
        verdict: "v".repeat(100),
        audit_id: domain::AuditId::new(),
        round: 1,
        commit: "abc".to_string(),
        degraded: Vec::new(),
        blocking: Vec::new(),
        red_checks: Vec::new(),
        unanswered: Vec::new(),
        repaired_by: Vec::new(),
        directions: Vec::new(),
        repaired: Vec::new(),
        dismissed: Vec::new(),
        only_recorded: Vec::new(),
        not_looked_at: Vec::new(),
        reviewers: Vec::new(),
        green_checks: Vec::new(),
        earlier_checks: Vec::new(),
        interruptions: Vec::new(),
    };
    let mut shown = record(items, vec![audit; 3]);
    assert!(fit(&mut shown));
    assert!(bytes_of(&shown) <= MAX_RECORD_BYTES);
    let shown = read(shown);
    assert!(shown.audits.is_empty());
    let kept = shown.plan.background.unwrap().len();
    assert_eq!(kept, 2_500);
    assert_eq!(
        shown.left_out.unwrap(),
        "only the first 0 of 3 audits are shown, only the first 2500 of 10000 background items are shown"
    );
}

#[test]
fn a_record_of_many_short_texts_does_not_fit() {
    let mut work = domain::Work::new(PlanId::new(), "w".to_string());
    work.files = vec!["src/a.rs".to_string(); MAX_RECORD_BYTES / 8];
    assert!(!fit(&mut json!(RecordResult::Work(Box::new(work.into())))));
}

/// `loopr show` sends the Intent once more, beside the Plan.
#[test]
fn the_intent_counts_twice() {
    let half = "x".repeat(MAX_RECORD_BYTES / 5);
    assert_eq!(why_too_big(&Plan::new(format!("## Notes\n- {half}\n- {half}\n"))), None);
    assert!(why_too_big(&Plan::new(format!("## Intent\n- {half}\n- {half}\n"))).is_some());
}

/// Before any text is cut. The newest one is the one that somebody decides about.
#[test]
fn old_changes_to_the_plan_are_left_out_first() {
    let change = |name: &str| domain::Amendment {
        changes: vec![domain::Change {
            item: 1,
            was: name.to_string(),
            now: "x".repeat(MAX_RECORD_BYTES / 5),
        }],
        proof: String::new(),
        by: domain::AmendedBy::Author,
        audit: None,
        direction: None,
        tip: None,
        after: 0,
        protected: Vec::new(),
        checks: Vec::new(),
        applied_at: Some(1),
        applied_by: Some(domain::AppliedBy::Author),
    };
    let of = |amendments: Vec<domain::Amendment>| {
        let mut plan = Plan::new("- build it".to_string());
        plan.amendments = amendments;
        let amendments = crate::summary::amendment::shown(&plan, None, None);
        json!(RecordResult::Plan(ShownPlan {
            audits: Vec::new(),
            intent: Vec::new(),
            amendments,
            plan,
            left_out: None,
        }))
    };
    let mut one = of(vec![change("first")]);
    let whole = one.clone();
    assert!(fit(&mut one) && one == whole);

    let mut all = of(vec![change("first"), change("second"), change("third")]);
    assert!(fit(&mut all));
    let shown = read(all);
    assert_eq!(
        shown.left_out.unwrap(),
        "only the newest of 3 changes to the plan is shown"
    );
    assert_eq!((shown.amendments.len(), shown.plan.amendments.len()), (1, 1));
    assert_eq!(
        (shown.amendments[0].number, shown.amendments[0].changes[0].was.as_str()),
        (3, "third")
    );
    assert_eq!(shown.plan.amendments[0].changes[0].was, "third");
    assert_eq!(
        shown.plan.amendments[0].changes[0].now.len(),
        MAX_RECORD_BYTES / 5,
        "nothing is cut"
    );
}

/// The record has them twice, and `plan amend` must not make it too big.
#[test]
fn the_changes_of_a_plan_count_for_its_size() {
    let mut plan = Plan::new("- build it".to_string());
    assert_eq!(why_too_big(&plan), None);
    plan.amendments = vec![domain::Amendment {
        changes: Vec::new(),
        proof: "x".repeat(MAX_RECORD_BYTES / 2),
        by: domain::AmendedBy::Author,
        audit: None,
        direction: None,
        tip: None,
        after: 0,
        protected: Vec::new(),
        checks: Vec::new(),
        applied_at: None,
        applied_by: None,
    }];
    assert!(why_too_big(&plan).is_some());
}
