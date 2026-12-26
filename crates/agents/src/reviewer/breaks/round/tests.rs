#![allow(clippy::unwrap_used)]

use std::path::Path;

use domain::Verdict;

use super::super::Limits;
use super::super::tests::{GREEN, LIMITS, Repo, check, runner};
use super::*;
use crate::check::CheckOutcome;

fn green(_: &Path) -> Vec<CheckOutcome> {
    vec![check(0, GREEN)]
}

fn stored(test: &str, old: &str, outcome: BreakOutcome) -> BreakResult {
    BreakResult {
        test: test.to_string(),
        test_file: Some("tests/walk.rs".to_string()),
        behaviour: "it skips".to_string(),
        file: "src/walk.rs".to_string(),
        old: old.to_string(),
        new: "true ".to_string(),
        outcome,
        reason: None,
        withdrawn: None,
        blocking: Some(false),
        checks: Vec::new(),
        output_tail: String::new(),
    }
}

fn review(bundle: &BundleId, breaks: Vec<BreakResult>) -> Review {
    let verdict = Verdict::Reject { reason: String::new() };
    let mut review = Review::new(
        bundle.clone(),
        1,
        verdict,
        String::new(),
        Vec::new(),
        Vec::new(),
        String::new(),
    );
    review.breaks = breaks;
    review
}

fn new_tests(tests: &[(&str, &str)]) -> NewTests {
    let tests = tests.iter().map(|(file, name)| NewTest {
        file: file.to_string(),
        name: name.to_string(),
    });
    NewTests {
        tests: tests.collect(),
        unlisted: Vec::new(),
    }
}

async fn finished(tests: &NewTests, earlier: &Earlier, limits: Limits) -> Vec<(String, BreakOutcome, Ruling)> {
    let repo = Repo::new();
    let runner = runner(green);
    let mut breaks = repo.begin(&runner, limits).await.unwrap();
    let round = Round::start(tests, earlier, &mut breaks).await.unwrap();
    let ruled = round.finish().into_iter();
    ruled.map(|(r, ruling)| (r.test, r.outcome, ruling)).collect()
}

#[tokio::test]
async fn the_weak_breaks_run_before_a_limit_stops_the_rest() {
    let breaks = vec![
        stored("one", "return false;", BreakOutcome::Caught),
        stored("two", "return false;", BreakOutcome::Weak),
    ];
    let earlier = Earlier::new(&[review(&BundleId::new(), breaks)], &BundleId::new());
    let tests = new_tests(&[("tests/walk.rs", "one"), ("tests/walk.rs", "two")]);
    let found = finished(&tests, &earlier, Limits { max: 1, ..LIMITS }).await;
    assert_eq!(
        found,
        [
            ("one".to_string(), BreakOutcome::Unclear, Ruling::Stands),
            ("two".to_string(), BreakOutcome::Weak, Ruling::StillWeak),
        ]
    );
}

#[tokio::test]
async fn a_test_that_moved_keeps_its_break_and_one_of_an_unread_language_does_too() {
    let mut unread = stored("skips hidden", "return false;", BreakOutcome::Weak);
    unread.test_file = None;
    let breaks = vec![stored("one", "return false;", BreakOutcome::Weak), unread];
    let bundle = BundleId::new();
    let earlier = Earlier::new(&[review(&bundle, breaks)], &bundle);
    let mut tests = new_tests(&[("tests/moved.rs", "one")]);
    let weak = |test: &str, ruling| (test.to_string(), BreakOutcome::Weak, ruling);
    let found = finished(&tests, &earlier, LIMITS).await;
    assert_eq!(found, [weak("one", Ruling::Weak), weak("skips hidden", Ruling::Lost)]);

    tests.unlisted.push("tests/walk.sh".to_string());
    let found = finished(&tests, &earlier, LIMITS).await;
    assert_eq!(found, [weak("one", Ruling::Weak), weak("skips hidden", Ruling::Weak)]);
}
