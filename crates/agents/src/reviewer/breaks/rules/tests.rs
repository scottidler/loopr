#![allow(clippy::unwrap_used)]

use std::path::Path;
use std::sync::atomic::Ordering;
use std::time::Duration;

use super::super::Limits;
use super::super::tests::{GREEN, LIMITS, OLD, RED, Repo, check, runner};
use super::*;
use crate::check::CheckOutcome;

fn rule(number: usize) -> PlanRule {
    PlanRule {
        number,
        text: "hidden files are skipped".to_string(),
        heading: "Goals".to_string(),
    }
}

fn known(number: usize, status: RuleStatus, outcome: Option<BreakOutcome>) -> RuleResult {
    let proof = outcome.map(|outcome| BreakResult {
        test: "hidden_is_skipped".to_string(),
        test_file: None,
        behaviour: String::new(),
        file: "src/walk.rs".to_string(),
        old: OLD.to_string(),
        new: "        return true;".to_string(),
        outcome,
        reason: None,
        withdrawn: None,
        blocking: false,
        checks: Vec::new(),
        output_tail: String::new(),
    });
    RuleResult {
        rule: rule(number),
        status: Some(status),
        why: format!("why {number}"),
        proof,
    }
}

fn notices(_: &Path) -> Vec<CheckOutcome> {
    vec![check(101, RED)]
}

fn misses(_: &Path) -> Vec<CheckOutcome> {
    vec![check(0, GREEN)]
}

/// Which rules are open after a start, and how often the checks ran.
async fn started(
    earlier: &[RuleResult],
    answer: fn(&Path) -> Vec<CheckOutcome>,
    open_tests: usize,
    limits: Limits,
) -> (Vec<RuleResult>, Vec<bool>, usize) {
    let rules = [rule(1), rule(2), rule(3)];
    let repo = Repo::new();
    let runner = runner(answer);
    let mut breaks = repo.begin(&runner, limits).await.unwrap();
    let entries = start(&rules, earlier, open_tests, &mut breaks).await.unwrap();
    let open = entries.iter().map(|entry| entry.open.is_some()).collect();
    let results = entries.into_iter().map(RuleEntry::into_result).collect();
    (results, open, runner.runs.load(Ordering::SeqCst))
}

#[tokio::test]
async fn an_earlier_answer_that_still_holds_is_not_asked_for_again() {
    let earlier = [
        known(1, RuleStatus::NotTestable, None),
        known(2, RuleStatus::Tested, Some(BreakOutcome::Caught)),
        known(3, RuleStatus::Untested, None),
    ];
    let (results, open, runs) = started(&earlier, notices, 0, LIMITS).await;
    assert_eq!((open, runs), (vec![false, false, true], 1));
    assert_eq!(results[0], earlier[0]);
    assert_eq!(
        (results[1].status, results[1].why.as_str()),
        (Some(RuleStatus::Tested), "why 2")
    );
    assert_eq!(results[1].proof.as_ref().unwrap().outcome, BreakOutcome::Caught);
    assert_eq!(results[2].status, None);
}

#[tokio::test]
async fn an_edit_that_a_test_notices_since_the_last_review_settles_its_rule() {
    let earlier = [known(1, RuleStatus::Untested, Some(BreakOutcome::Weak))];
    let (results, open, _) = started(&earlier, notices, 0, LIMITS).await;
    assert_eq!((results[0].status, open[0]), (Some(RuleStatus::Tested), false));

    let (results, open, _) = started(&earlier, misses, 0, LIMITS).await;
    assert_eq!(
        (results[0].status, open[0]),
        (None, true),
        "another test can protect it now"
    );
}

#[tokio::test]
async fn an_earlier_edit_runs_only_beside_the_open_tests() {
    let earlier = [known(1, RuleStatus::Tested, Some(BreakOutcome::Caught))];
    let limits = Limits { max: 2, ..LIMITS };
    assert_eq!(started(&earlier, notices, 1, limits).await.2, 1);
    assert_eq!(started(&earlier, notices, 2, limits).await.2, 0);
}

#[tokio::test]
async fn slow_checks_leave_their_time_to_the_open_tests() {
    let slow = |_: &Path| {
        std::thread::sleep(Duration::from_millis(50));
        vec![check(0, GREEN)]
    };
    let repo = Repo::new();
    let runner = runner(slow);
    let timeout = Duration::from_secs(60);
    let mut breaks = repo.begin(&runner, Limits { max: 5000, timeout }).await.unwrap();
    assert!(breaks.has_room_beside(4000), "nothing is known about the time yet");
    let edit = known(1, RuleStatus::Tested, Some(BreakOutcome::Caught)).proof.unwrap();
    let brk = Break {
        test: edit.test,
        file: edit.file,
        old: edit.old,
        new: edit.new,
    };
    breaks.run(&brk).await.unwrap();
    assert!(breaks.has_room_beside(1));
    assert!(!breaks.has_room_beside(4000), "4000 runs of 50 ms are over a minute");
}

#[test]
fn a_rule_is_known_by_its_number() {
    for (text, expected) in [
        ("[13] (Goals) walk 5 files", Some(13)),
        (" 13", Some(13)),
        ("13.", Some(13)),
        ("walk 5 files", None),
        ("", None),
    ] {
        assert_eq!(number(text), expected, "{text}");
    }
}
