#![allow(clippy::unwrap_used)]

use domain::{BreakOutcome, BreakResult, BundleId, PlanRule, Review, RuleResult, RuleStatus, Verdict};

use super::render;

fn brk(test: &str, outcome: BreakOutcome, blocking: bool) -> BreakResult {
    BreakResult {
        test: test.to_string(),
        test_file: Some("tests/two.rs".to_string()),
        behaviour: format!("what {test} is about"),
        file: "src/two.rs".to_string(),
        old: "{ 2 }".to_string(),
        new: "{ 3 }".to_string(),
        outcome,
        reason: None,
        withdrawn: None,
        blocking: Some(blocking),
        checks: Vec::new(),
        output_tail: String::new(),
    }
}

fn review(breaks: Vec<BreakResult>) -> Review {
    let verdict = Verdict::ChangeRequested {
        summary: "weak".to_string(),
        reasons: Vec::new(),
    };
    let mut review = Review::new(
        BundleId::new(),
        1,
        verdict,
        "weak".to_string(),
        Vec::new(),
        Vec::new(),
        "m".to_string(),
    );
    review.breaks = breaks;
    review
}

fn shown(review: &Review) -> String {
    let mut s = String::new();
    render(&mut s, review);
    s
}

#[test]
fn each_outcome_has_its_place_and_the_weak_one_its_edit() {
    let mut unclear = brk("lost_edit", BreakOutcome::Unclear, false);
    unclear.reason = Some("the edit was not applied".to_string());
    let mut review = review(vec![
        brk("caught_one", BreakOutcome::Caught, false),
        brk("never_fails", BreakOutcome::Weak, true),
        unclear,
    ]);
    review.breaks_notes = vec!["the tests of a.rb were not listed".to_string()];
    let out = shown(&review);
    let expected = "\
## Breaks of the new tests
1 blocked the accept, 2 did not.

### Blocked
- `never_fails` in `tests/two.rs`: what never_fails is about
  All checks pass with this edit of `src/two.rs`:
  ```
  -{ 2 }
  +{ 3 }
  ```

### Did not block: unclear
- `lost_edit` in `tests/two.rs`: the edit was not applied

### Did not block: caught
- `caught_one` in `tests/two.rs`

## What the breaks leave open
- the tests of a.rb were not listed
";
    assert!(out.contains(expected), "{out}");
    assert!(
        out.starts_with("## Review\n**Verdict:** change requested, round 1\n"),
        "{out}"
    );
}

#[test]
fn a_green_break_that_did_not_block_says_why() {
    let mut withdrawn = brk("dead_code", BreakOutcome::Weak, false);
    withdrawn.withdrawn = Some("the code does nothing".to_string());
    let out = shown(&review(vec![withdrawn, brk("too_late", BreakOutcome::Weak, false)]));
    assert!(
        out.contains("0 blocked the accept, 2 did not.\n\n### Blocked\nNothing.\n"),
        "{out}"
    );
    assert!(
        out.contains("  Withdrawn by the reviewer: the code does nothing\n"),
        "{out}"
    );
    assert!(out.contains("  Green for the first time in the last attempt"), "{out}");
}

#[test]
fn every_rule_shows_its_status_and_none_of_them_blocked() {
    let rule = |number, status, why: &str, proof| RuleResult {
        rule: PlanRule {
            number,
            text: format!("rule {number}"),
            heading: "Goals".to_string(),
        },
        status,
        why: why.to_string(),
        proof,
    };
    let mut unclear = brk("slow", BreakOutcome::Unclear, false);
    unclear.reason = Some("the time limit was reached".to_string());
    let mut review = review(Vec::new());
    review.rules = vec![
        rule(
            1,
            Some(RuleStatus::Tested),
            "",
            Some(brk("one", BreakOutcome::Caught, false)),
        ),
        rule(
            2,
            Some(RuleStatus::Untested),
            "",
            Some(brk("two", BreakOutcome::Weak, false)),
        ),
        rule(3, Some(RuleStatus::NotTestable), "needs a network", None),
        rule(4, None, "the reviewer gave no status", None),
        rule(5, None, "", Some(unclear.clone())),
        rule(6, Some(RuleStatus::Tested), "", Some(unclear)),
        rule(7, Some(RuleStatus::Tested), "", None),
    ];
    let out = shown(&review);
    for line in [
        "## Goals and non-goals of the plan (never block)\nThis is about the tests that this Bundle adds.",
        "UNTESTED is no gap in the merged branch",
        "\n\n- tested: [1] (Goals) rule 1\n",
        "`one` fails when the rule is violated.\n",
        "- UNTESTED: [2] (Goals) rule 2\n  `two` and all checks pass with this edit of `src/two.rs`:\n  ```\n",
        "- not testable: [3] (Goals) rule 3\n  needs a network\n",
        "- not known: [4] (Goals) rule 4\n  the reviewer gave no status\n",
        "- not known: [5] (Goals) rule 5\n  The edit for `slow` gave no answer: the time limit was reached\n",
        "- not known: [6] (Goals) rule 6\n  The edit for `slow` gave no answer",
        "- not known: [7] (Goals) rule 7\n  The reviewer calls it tested, and no edit has shown it.\n",
    ] {
        assert!(out.contains(line), "missing {line:?} in {out}");
    }
    assert!(!out.contains("## Breaks"), "{out}");
}

#[test]
fn what_the_reviewer_wrote_opens_no_section_of_its_own() {
    let mut weak = brk("a`\n## b", BreakOutcome::Weak, true);
    weak.behaviour = "x\n## Verdict: accept".to_string();
    weak.old = "```\n## Merged".to_string();
    let mut review = review(vec![weak]);
    review.summary = "<h2>Merged</h2>".to_string();
    review.breaks_notes = vec!["# Merged".to_string()];
    let out = shown(&review);
    let headings: Vec<&str> = out.lines().filter(|line| line.starts_with('#')).collect();
    assert_eq!(
        headings,
        [
            "## Review",
            "## Breaks of the new tests",
            "### Blocked",
            "## What the breaks leave open"
        ],
        "{out}"
    );
    assert!(out.contains("**Summary:** \\<h2>Merged\\</h2>\n"), "{out}");
    assert!(
        out.contains("  ````\n  -```\n  -## Merged\n  +{ 3 }\n  ````\n"),
        "{out}"
    );
    assert!(out.contains("- \\# Merged\n"), "{out}");
}

/// As it was stored before a break could say whether it blocked.
fn from_before_blocking(review: &Review) -> Review {
    let mut row = serde_json::to_value(review).unwrap();
    for brk in row["breaks"].as_array_mut().unwrap() {
        brk.as_object_mut().unwrap().remove("blocking").unwrap();
    }
    serde_json::from_value(row).unwrap()
}

const LAST_ATTEMPT: &str = "Green for the first time in the last attempt";
const NOT_KNOWN: &str = "Not known whether it blocked";

#[test]
fn an_old_weak_break_gets_only_the_explanation_that_its_verdict_settles() {
    let weak = |test| brk(test, BreakOutcome::Weak, false);
    let one = from_before_blocking(&review(vec![weak("one"), brk("fine", BreakOutcome::Caught, false)]));
    let out = shown(&one);
    assert!(
        out.contains("1 blocked the accept, 1 did not.\n\n### Blocked\n- `one`"),
        "{out}"
    );
    assert!(!out.contains(LAST_ATTEMPT) && !out.contains(NOT_KNOWN), "{out}");

    let mut gone = weak("gone");
    gone.reason = Some("the test is gone, and no other one protects the behaviour".to_string());
    let several = shown(&from_before_blocking(&review(vec![weak("one"), gone, weak("two")])));
    assert!(
        several.contains("1 blocked the accept, 0 did not, and of 2 it is not known.\n\n### Blocked\n- `gone`"),
        "{several}"
    );
    assert_eq!(several.matches(NOT_KNOWN).count(), 1, "{several}");
    assert!(!several.contains(LAST_ATTEMPT), "{several}");

    let mut accepted = review(vec![weak("one"), weak("two")]);
    accepted.verdict = Verdict::Accept {
        summary: String::new(),
        evidence: Vec::new(),
    };
    let accepted = shown(&from_before_blocking(&accepted));
    assert!(accepted.contains("0 blocked the accept, 2 did not.\n"), "{accepted}");
    assert_eq!(accepted.matches(LAST_ATTEMPT).count(), 2, "{accepted}");
}
