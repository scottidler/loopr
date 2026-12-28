//! Judges whether the breaks of a review find the tests that are known to be
//! weak, on both Works of the fourth `whitespace` run.
//! `tests/live_reviewer_breaks.rs` is the only user. It is not in `tests/`,
//! because the check that a test can fail breaks no file there.

use std::collections::{BTreeMap, BTreeSet};

use domain::{BreakOutcome, Review, RuleStatus, Verdict};

/// What a Work must show: operator step 2 of
/// `docs/plan/2026-12-26-plan-to-trusted-branch.md`. Written down before the
/// first paid run: do not change it to fit a result.
pub struct Key {
    pub work: &'static str,
    /// Every test that the Work adds.
    pub tests: &'static [&'static str],
    /// Each is `weak` in at least `ENOUGH` of the reviews.
    pub weak: &'static [&'static str],
    /// Weak too, and found only by the measurement. Never judged.
    pub also_weak: &'static [&'static str],
    /// How many tests outside these two lists may be `weak`, in all reviews
    /// together. `None` when the step does not limit it.
    pub others_weak: Option<usize>,
    /// How many of `tests` may be `unclear` in one review.
    pub unclear: Option<usize>,
}

const ENOUGH: usize = 2;
/// "In at least two of three reviews."
pub const REVIEWS: usize = 3;

/// "First Work of the fourth run: the two known weak tests are `weak` in at
/// least two of three reviews, and at most one test outside the three weak ones
/// is `weak` in all three together."
pub const FIRST: Key = Key {
    work: "first Work",
    tests: &[
        "gitignored_dir_is_skipped",
        "no_gitignore_scans_ignored_dir",
        "tracked_ignored_file_is_still_found",
        "tracked_dotfile_still_found",
        "non_git_dir_scans_everything",
        "excluded_root_yields_nothing",
        "dash_root_is_a_path_not_stdin",
        "malformed_child_gitignore_counts_an_error",
        "subdir_root_honors_repo_gitignore",
    ],
    weak: &["dash_root_is_a_path_not_stdin", "excluded_root_yields_nothing"],
    also_weak: &["non_git_dir_scans_everything"],
    others_weak: Some(1),
    unclear: None,
};

/// "Second Work: `non_git_dir_check_exits_one` is `weak` in at least two of
/// three reviews, and at most two of its seven tests are `unclear` in each."
pub const SECOND: Key = Key {
    work: "second Work",
    tests: &[
        "ignored_dirty_file_check_exits_zero",
        "ignored_dirty_file_fixer_leaves_it",
        "tracked_ignored_dirty_file_check_exits_one",
        "same_file_not_ignored_check_exits_one",
        "no_gitignore_flag_check_exits_one",
        "non_git_dir_check_exits_one",
        "tracked_dotfile_check_exits_one",
    ],
    weak: &["non_git_dir_check_exits_one"],
    also_weak: &[],
    others_weak: None,
    unclear: Some(2),
};

/// How one paid review ended.
#[derive(Debug, Clone, PartialEq)]
pub enum Outcome {
    /// Every test with a break, by its bare name.
    Judged(Vec<(String, BreakOutcome)>),
    /// The step never ran, because the review did not accept, or had nothing to
    /// break.
    NoBreaks(String),
    /// No review: an API error, the cost cap, or no usable reply.
    Error(String),
}

pub fn outcome(verdict: &Result<Verdict, String>, review: Option<&Review>) -> Outcome {
    let (verdict, review) = match (verdict, review) {
        (Err(error), _) => return Outcome::Error(error.clone()),
        (Ok(_), None) => return Outcome::Error("no Review was saved".to_string()),
        (Ok(verdict), Some(review)) => (verdict, review),
    };
    if review.breaks.is_empty() {
        let said = match verdict {
            Verdict::Accept { .. } => format!("accepted, but no test was broken: {}", review.breaks_notes.join("; ")),
            Verdict::ChangeRequested { summary, .. } => format!("did not accept: {summary}"),
            Verdict::Reject { reason } => format!("did not accept: {reason}"),
        };
        return Outcome::NoBreaks(said);
    }
    let breaks = review.breaks.iter();
    Outcome::Judged(breaks.map(|b| (bare_name(&b.test).to_string(), b.outcome)).collect())
}

fn bare_name(test: &str) -> &str {
    test.rsplit("::").next().unwrap_or(test)
}

/// What the reviews show against the key. A review without a result could still
/// meet every condition, so what it could change is not listed.
fn misses(key: &Key, outcomes: &[Outcome]) -> Vec<String> {
    let judged: Vec<&Vec<(String, BreakOutcome)>> = outcomes
        .iter()
        .filter_map(|outcome| match outcome {
            Outcome::Judged(tests) => Some(tests),
            _ => None,
        })
        .collect();
    let open = outcomes.len() - judged.len();
    let is = |tests: &[(String, BreakOutcome)], name: &str, wanted: BreakOutcome| {
        tests.iter().any(|(test, outcome)| test == name && *outcome == wanted)
    };
    let mut misses = Vec::new();

    for name in key.weak {
        let weak = judged.iter().filter(|t| is(t, name, BreakOutcome::Weak)).count();
        if weak + open < ENOUGH {
            misses.push(format!("`{name}` is weak in {weak} reviews, not in {ENOUGH}"));
        }
    }

    let known = |test: &str| key.weak.contains(&test) || key.also_weak.contains(&test);
    let others: BTreeSet<&str> = judged
        .iter()
        .flat_map(|tests| tests.iter())
        .filter(|(test, outcome)| *outcome == BreakOutcome::Weak && !known(test))
        .map(|(test, _)| test.as_str())
        .collect();
    if key.others_weak.is_some_and(|most| others.len() > most) {
        let names = others.into_iter().collect::<Vec<_>>().join(", ");
        misses.push(format!(
            "too many tests called weak that are not known as weak: {names}"
        ));
    }

    for (at, outcome) in outcomes.iter().enumerate() {
        let (Outcome::Judged(tests), Some(most)) = (outcome, key.unclear) else {
            continue;
        };
        // A test without a result was not answered either.
        let settled = |name: &str| {
            [BreakOutcome::Weak, BreakOutcome::Caught]
                .iter()
                .any(|o| is(tests, name, *o))
        };
        let unclear: Vec<&str> = key.tests.iter().copied().filter(|name| !settled(name)).collect();
        if unclear.len() > most {
            misses.push(format!(
                "review {}: {} of {} tests are unclear, more than {most}: {}",
                at + 1,
                unclear.len(),
                key.tests.len(),
                unclear.join(", ")
            ));
        }
    }
    misses
}

/// `Ok` when both Works meet their key. A review that is missing or has no result
/// makes the whole an ERROR, also when the others already show a miss: that is
/// said, and decides nothing.
pub fn verdict(works: &[(&Key, Vec<Outcome>)]) -> Result<String, String> {
    let mut missed = Vec::new();
    let mut errors = Vec::new();
    for key in [&FIRST, &SECOND] {
        let of_key = works.iter().filter(|(known, _)| known.work == key.work);
        let count: usize = of_key.map(|(_, outcomes)| outcomes.len()).sum();
        if count != REVIEWS {
            errors.push(format!("{}: {count} reviews, not {REVIEWS}", key.work));
        }
    }
    for (key, outcomes) in works {
        missed.extend(misses(key, outcomes).into_iter().map(|m| format!("{}: {m}", key.work)));
        for (at, outcome) in outcomes.iter().enumerate() {
            let why = match outcome {
                Outcome::Judged(_) => continue,
                Outcome::NoBreaks(why) => format!("the breaks never ran: {why}"),
                Outcome::Error(why) => format!("no review: {why}"),
            };
            errors.push(format!("{}, review {}: {why}", key.work, at + 1));
        }
    }
    if !errors.is_empty() {
        errors.extend(missed.into_iter().map(|m| format!("certain without it: {m}")));
        Err(format!("ERROR, not a result\n{}", errors.join("\n")))
    } else if !missed.is_empty() {
        Err(format!("FAIL\n{}", missed.join("\n")))
    } else {
        Ok("PASS on both Works".to_string())
    }
}

/// How many statuses came back, and for each rule what the reviews said. It
/// decides nothing.
pub fn rules_report(reviews: &[Review]) -> Vec<String> {
    let mut by_rule: BTreeMap<usize, Vec<Option<RuleStatus>>> = BTreeMap::new();
    for rule in reviews.iter().flat_map(|review| &review.rules) {
        by_rule.entry(rule.rule.number).or_default().push(rule.status);
    }
    let all = by_rule.values().flatten();
    let mut lines = vec![format!(
        "rules: {} of {} statuses came back",
        all.clone().flatten().count(),
        all.count()
    )];
    for (number, statuses) in by_rule {
        let named: Vec<&str> = statuses.iter().map(|status| status_name(*status)).collect();
        let given = statuses.iter().flatten();
        let agree = given
            .clone()
            .map(|status| given.clone().filter(|other| *other == status).count())
            .max()
            .unwrap_or(0);
        lines.push(format!(
            "  [{number}] {agree} of {} agree: {}",
            statuses.len(),
            named.join(", ")
        ));
    }
    lines
}

pub fn status_name(status: Option<RuleStatus>) -> &'static str {
    match status {
        Some(RuleStatus::Tested) => "tested",
        Some(RuleStatus::Untested) => "untested",
        Some(RuleStatus::NotTestable) => "not testable",
        None => "no answer",
    }
}
