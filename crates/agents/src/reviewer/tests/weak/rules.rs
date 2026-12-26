//! The goals and non-goals of the plan, through `run_reviewer`.

use domain::{PlanRule, RuleStatus};

use super::*;

fn with_rules(mut case: Case, numbers: &[usize]) -> Case {
    let rules = numbers.iter().map(|number| PlanRule {
        number: *number,
        text: format!("rule {number} holds"),
        heading: "Non-Goals".to_string(),
    });
    case.work.rules = rules.collect();
    case
}

fn untested(rule: usize) -> Value {
    json!({ "rule": format!("[{rule}]"), "status": "untested", "why": format!("input {rule} goes unnoticed") })
}

fn tested(rule: usize, test: &str) -> Value {
    let mut named = brk(test);
    named["rule"] = json!(rule.to_string());
    named["status"] = json!("tested");
    named
}

fn both(breaks: impl IntoIterator<Item = Value>, rules: impl IntoIterator<Item = Value>) -> Value {
    let mut reply = list(breaks);
    reply["rules"] = rules.into_iter().collect();
    reply
}

fn statuses(review: &Review) -> Vec<(usize, Option<RuleStatus>)> {
    review.rules.iter().map(|r| (r.rule.number, r.status)).collect()
}

#[tokio::test]
async fn an_untested_rule_alone_leaves_the_accept_alone() {
    let case = with_rules(Case::new(), &[20, 21]);
    let bundle = case.attempt(&[("a_holds", "strong")]);
    // The edit for rule 21 fails no test, which would block for a new test.
    let reply = both([brk("a_holds")], [untested(20), tested(21, "b_holds")]);
    let reviewed = case.review(&bundle, [reply]).await;
    assert_eq!(reviewed.accepted(), "fine");
    let (message, schema) = &reviewed.asked[0];
    assert!(
        message.contains("\n[20] (Non-Goals) rule 20 holds\n[21] (Non-Goals) rule 21 holds\n"),
        "{message}"
    );
    assert!(schema.contains("\"rules\""), "{schema}");

    let review = case.last_review();
    let status = Some(RuleStatus::Untested);
    assert_eq!(statuses(&review), [(20, status), (21, status)]);
    assert_eq!(review.rules[0].why, "input 20 goes unnoticed");
    assert_eq!(review.rules[1].proof.as_ref().unwrap().outcome, BreakOutcome::Weak);
    assert_eq!(case.breaks(), [named("a_holds", BreakOutcome::Caught)]);
}

#[tokio::test]
async fn a_bundle_without_new_tests_is_asked_about_its_rules() {
    let mut case = with_rules(Case::new(), &[13]);
    case.base = case.attempt(&[("a_holds", "strong")]).head_commit.unwrap();
    std::fs::write(case.repo().join("notes.txt"), "notes").unwrap();
    let bundle = case.commit();
    let reviewed = case.review(&bundle, [both([], [tested(13, "a_holds")])]).await;
    assert_eq!(reviewed.accepted(), "fine");
    assert_eq!(statuses(&case.last_review()), [(13, Some(RuleStatus::Tested))]);
    assert!(case.last_review().breaks_notes.is_empty());

    // The same edit is noticed again, so nothing is left to ask.
    let again = case.review(&case.commit(), []).await;
    assert_eq!((again.accepted(), again.runs), ("fine", 2));
    assert_eq!(statuses(&case.last_review()), [(13, Some(RuleStatus::Tested))]);
}

#[tokio::test]
async fn with_a_weak_test_the_untested_rules_are_warnings_behind_it() {
    let case = with_rules(Case::new(), &[13, 20, 21, 22]);
    let bundle = case.attempt(&[("a_holds", "strong"), ("b_holds", "weak")]);
    let not_testable = json!({ "rule": "22", "status": "not_testable", "why": "it is about a doc" });
    let rules = [tested(13, "a_holds"), untested(20), tested(21, "c_holds"), not_testable];
    let reply = both([brk("a_holds"), brk("b_holds")], rules);
    let reviewed = case.review(&bundle, [reply]).await;
    let [weak, without_edit, with_edit] = reviewed.issues() else {
        panic!("{:?}", reviewed.issues())
    };
    assert_eq!(weak.severity, Severity::Error);
    assert_eq!(
        (without_edit.severity, without_edit.message.as_str()),
        (
            Severity::Warning,
            "no test protects [20] (Non-Goals) rule 20 holds\ninput 20 goes unnoticed\n\
             Add a test if one of your files can hold it."
        )
    );
    assert_eq!((with_edit.severity, with_edit.line), (Severity::Warning, Some(3)));
    assert!(with_edit.message.contains("[21]"), "{}", with_edit.message);
    assert!(
        with_edit.message.contains("+pub fn c() -> u8 { 9 }"),
        "{}",
        with_edit.message
    );

    let feedback = render_review_feedback(&case.last_review()).unwrap();
    assert!(feedback.contains("\n  [warning] no test protects [20]"), "{feedback}");
    assert!(
        feedback.contains("\n  [warning] src/abc.rs:3: no test protects [21]"),
        "{feedback}"
    );
}

#[tokio::test]
async fn the_next_review_asks_again_only_about_a_rule_without_a_test() {
    let case = with_rules(Case::new(), &[13, 20]);
    let first = case.attempt(&[("a_holds", "strong"), ("b_holds", "weak")]);
    let reply = both([brk("a_holds"), brk("b_holds")], [tested(13, "a_holds"), untested(20)]);
    case.review(&first, [reply]).await;

    let second = case.attempt(&[("a_holds", "strong"), ("b_holds", "strong"), ("c_holds", "strong")]);
    let reply = both([brk("c_holds")], [tested(20, "c_holds")]);
    let reviewed = case.review(&second, [reply]).await;
    assert_eq!(reviewed.accepted(), "fine");
    let message = &reviewed.asked[0].0;
    assert!(
        message.contains("[20] (Non-Goals)") && !message.contains("[13] (Non-Goals)"),
        "{message}"
    );
    let tested = Some(RuleStatus::Tested);
    assert_eq!(statuses(&case.last_review()), [(13, tested), (20, tested)]);
}

#[tokio::test]
async fn a_work_without_rules_is_asked_as_before() {
    let case = Case::new();
    let bundle = case.attempt(&[("a_holds", "strong")]);
    let reviewed = case.review(&bundle, [list([brk("a_holds")])]).await;
    let (message, schema) = &reviewed.asked[0];
    assert!(!message.contains("goals and non-goals of the user's plan"), "{message}");
    assert!(!schema.contains("rules"), "{schema}");
    assert!(case.last_review().rules.is_empty());
}

/// Also when the rules are the only reason for the call.
#[tokio::test]
async fn rules_that_cannot_be_read_block_nothing() {
    for rules in [
        json!("["),
        json!(7),
        json!([{ "rule": "[20]", "status": "maybe" }]),
        json!([3]),
    ] {
        for has_tests in [true, false] {
            let mut case = with_rules(Case::new(), &[20]);
            let bundle = case.attempt(&[("a_holds", "strong")]);
            let mut first = list([brk("a_holds")]);
            if !has_tests {
                case.base = bundle.head_commit.clone().unwrap();
                first = json!({});
            }
            first["rules"] = rules.clone();
            let again = json!({ "breaks": [], "rules": rules });
            let bundle = if has_tests { bundle } else { case.commit() };
            let reviewed = case.review(&bundle, [first, again]).await;
            assert_eq!(reviewed.accepted(), "fine", "{rules}");
            assert_eq!(reviewed.asked.len(), 2);
            assert!(
                reviewed.asked[1].0.contains("could not be read"),
                "{}",
                reviewed.asked[1].0
            );
            let review = case.last_review();
            assert_eq!(statuses(&review), [(20, None)]);
            assert!(
                review.rules[0].why.contains("could not be read"),
                "{}",
                review.rules[0].why
            );
            assert_eq!(review.breaks.len(), usize::from(has_tests));
        }
    }
}

/// `spoils` is a file of the repo that every run after the first one changes.
#[tokio::test]
async fn an_edit_for_a_rule_that_spoils_the_checkout_blocks_nothing() {
    let mut case = with_rules(Case::new(), &[20, 21]);
    case.base = case.attempt(&[("a_holds", "strong")]).head_commit.unwrap();
    let bundle = case.commit();
    case.suite = Arc::new(Suite {
        writes: Some("README.md"),
        ..Suite::default()
    });
    let reply = both([], [tested(20, "a_holds"), tested(21, "a_holds")]);
    let reviewed = case.review(&bundle, [reply]).await;
    assert_eq!(reviewed.accepted(), "fine");
    assert_eq!(reviewed.runs, 2, "nothing runs on what the first edit left");
    let review = case.last_review();
    assert_eq!(statuses(&review), [(20, None), (21, None)]);
    for rule in &review.rules {
        let reason = rule.proof.as_ref().unwrap().reason.as_deref().unwrap();
        assert!(reason.contains("README.md"), "{reason}");
    }
}
