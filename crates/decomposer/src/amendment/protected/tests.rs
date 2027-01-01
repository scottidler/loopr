#![allow(clippy::unwrap_used)]

use super::*;
use crate::binding::binding_sentences;
use crate::items::plan_items;

const REPO: &str = "acme/tool";

/// One item for each row of "Who may change what", and more.
const DOC: &str = "\
# Planning Doc: A tool

**Status:** Approved
**Mood:** good

## Intent

- It helps somebody

## Goals

- It works every time

## Non-Goals

- No network

## Design

- One file

A paragraph.

## Implementation Plan

### Phase 1: Build it

**Model:** opus

- Write the file
- Approved by author: one paid run (2026-12-31)
- See the other doc
- **Success criteria:**
  - It builds

## Operator steps, after the merge

- Install it

## Acceptance Criteria

- [ ] `make` exits 0
  - Observed on main: it exits 2

## Resolved Decisions

- We use Rust

## Risks

| Risk | Impact |
|---|---|
| It is slow | Low |
";

fn number(doc: &str, text: &str) -> usize {
    let items = plan_items(doc);
    let found = items.iter().find(|item| item.text.contains(text));
    found.unwrap_or_else(|| panic!("no item has {text:?}")).number
}

fn is_protected(doc: &str, text: &str) -> bool {
    let number = number(doc, text);
    read_doc(doc, REPO).unwrap_or_else(|refused| panic!("{refused}"));
    protected(doc, REPO, &[number]) == [number]
}

/// `DOC` with `text` at the end of its design.
fn in_the_design(text: &str) -> String {
    DOC.replace("A paragraph.\n", &format!("A paragraph.\n\n{text}\n"))
}

/// Every one of them has what an agent may change too, so that not the whole doc is protected.
fn assert_protected(text: &str, item: &str) {
    let doc = in_the_design(text);
    assert!(!is_protected(&doc, "One file"), "everything is protected with {text:?}");
    assert!(is_protected(&doc, item), "{item:?} is free in {text:?}");
}

#[test]
fn who_may_change_what() {
    let reading = Reading::of(DOC, REPO).unwrap();
    for (text, rows) in [
        ("It helps", vec![Row::Intent]),
        ("It works", vec![Row::Goal]),
        ("No network", vec![Row::Goal]),
        ("We use Rust", vec![Row::Decision]),
        ("`make` exits 0", vec![Row::Criterion]),
        ("It builds", vec![Row::Criterion]),
        ("Install it", vec![Row::OperatorStep]),
        ("Observed on main", vec![Row::Criterion, Row::Observed]),
        ("Approved by author", vec![Row::Approval]),
        ("**Model:**", vec![Row::PhaseLabel]),
        ("**Status:**", vec![Row::HeadOfTheDoc]),
        ("Write the file", vec![]),
        ("See the other doc", vec![]),
        ("One file", vec![]),
        ("A paragraph", vec![]),
        ("| Risk |", vec![]),
    ] {
        let item = &reading.doc.items[number(DOC, text) - 1];
        let found: Vec<Row> = reading.rows_of(item).into_iter().collect();
        assert_eq!(found, rows, "{text}");
        assert_eq!(is_protected(DOC, text), !rows.is_empty(), "{text}");
    }
}

#[test]
fn a_goal_under_the_heading_goals_for_riki_is_protected() {
    assert_protected("## Goals for riki\n\n- It is fast", "It is fast");
    assert_protected("## Goals for riki\n\n### Speed\n\nIt is fast.", "It is fast");
}

#[test]
fn one_word_in_a_heading_or_a_lead_in_is_enough() {
    for heading in [
        "## What we intend: the Intent in short",
        "### Goals (draft)",
        "### NonGoals of v1",
        "### Sub-goals",
        "### Decisions still to confirm with Anna",
        "### Extra criteria",
        "### Acceptance",
        "### Out of Scope",
        "### Criterion for the release",
        "Two goals of the design:",
        "- The goals of the design",
    ] {
        let indent = if heading.starts_with('-') { "  " } else { "" };
        assert_protected(&format!("{heading}\n\n{indent}- It is fast"), "It is fast");
    }
}

#[test]
fn an_item_deep_under_a_goal_is_protected() {
    // The audit knows the first one as goals, and only the guard the second one.
    for parent in ["Goals:", "Goals for v1:"] {
        let nested = format!(
            "- {parent}\n  - For readers:\n    1. They see it\n\n       With a second paragraph.\n\n       ```\n       code of it\n       ```"
        );
        for item in ["They see it", "With a second", "code of it"] {
            assert_protected(&nested, item);
        }
    }
}

#[test]
fn a_label_in_the_item_itself_is_enough() {
    for text in [
        "**Goal:** it is fast",
        "**Goal**: it is fast",
        "**Goal** is that it is fast",
        "__Non-goal:__ it is fast",
        "Goal: it is fast",
        "- Goal for v1: it is fast",
        "1. **Decision:** it is fast",
        "- a line\n  **Goal:** it is fast",
        "| Goal | Value |\n|---|---|\n| it is fast | yes |",
        "| Name | Value |\n|---|---|\n| Goal | it is fast |",
        "> ## Goals\n> - it is fast",
        "```\n## Goals\nit is fast\n```",
        "**Acceptance criteria:** it is fast",
    ] {
        assert_protected(text, "it is fast");
    }
}

/// Loopr does not know these as headings, and a reader does.
#[test]
fn what_follows_a_paragraph_that_is_a_heading_is_protected() {
    for title in [
        "Goals\n=====",
        "Goals\n-----",
        "**Goals**",
        "**Goals.**",
        "Goals:",
        "Goals",
        "<h2>Goals</h2>",
    ] {
        let doc = format!("{title}\n\nIt is fast.\n\nFor readers:\n\n- It is small\n\n### More\n\n- It is cheap");
        for item in ["It is fast", "It is small", "It is cheap"] {
            assert_protected(&doc, item);
        }
    }
    // Only up to the next heading of that level, and a sentence is no title.
    assert!(!is_protected(&in_the_design("**Goals**"), "| Risk |"));
    assert!(!is_protected(
        &in_the_design("This meets the goals.\n\nIt is fast."),
        "It is fast"
    ));
}

#[test]
fn a_promise_that_is_repeated_word_for_word_is_protected() {
    assert_protected("- It *works*\n  every time", "every time");
    assert_protected("We say it again: it works every time, also at night.", "at night");
    assert_protected("1. We use Rust", "1. We use Rust");
    // Three words can be there by chance.
    let doc = in_the_design("We use Rust in some other places too.");
    assert!(!is_protected(&doc, "in some other places"));
}

#[test]
fn a_record_is_protected_wherever_it_stands() {
    for text in [
        "- Observed on main: it is red",
        "- Observed by hand on ripr: it is red",
        "- a line\n  **Observed** twice: it is red",
        "### Observed on main\n\n- it is red",
        "- Measured\n  - Observed at noon:\n    - it is red",
        "- **Approved** by author: it is red",
        "- A run. Approved by author: it is red (2026-12-31)",
        "- Approved\n  by Scott, it is red",
        "## Operator steps for later\n\n- it is red",
    ] {
        assert_protected(text, "it is red");
    }
}

#[test]
fn an_item_with_an_observation_under_it_is_protected() {
    assert_protected("- It is green\n  - Observed on main: it is red", "It is green");
    assert_protected("- It is green\n  - Observed on main:\n    - it is red", "It is green");
    // What stands above another bullet is no record. `apply` refuses to change it.
    assert!(!is_protected(
        &in_the_design("- It is green\n  - and blue"),
        "It is green"
    ));
}

#[test]
fn the_labels_of_a_phase_are_protected() {
    let phase = |text: &str| DOC.replace("- Write the file\n", &format!("- Write the file\n{text}\n"));
    for (text, item) in [
        ("- **Model:** sonnet", "sonnet"),
        ("- Depends on: nothing at all", "nothing at all"),
        ("- **Effort:** small", "small"),
        ("- Add a test.\n  **Repo:** acme/tool", "Add a test"),
    ] {
        let doc = phase(text);
        assert!(is_protected(&doc, item), "{text}");
        assert!(!is_protected(&doc, "Write the file"), "{text}");
    }
    assert!(!is_protected(&phase("- **Task:** add a test"), "add a test"));
}

#[test]
fn the_whole_head_of_a_doc_is_protected() {
    let head = "**Status:** Approved\n**Mood:** good\n";
    assert!(DOC.contains(head));
    for (head, item) in [
        // Its lines are one item.
        ("**Mood:** good\n**Status:** Approved", "**Mood:**"),
        // Here they are several.
        ("**Status:** Approved\n\n**Gate:** Anna says yes", "**Gate:**"),
        ("Status: Approved\n\nSay hello.", "Say hello"),
        ("- **Mood:** good\n- **Status:** Approved", "**Mood:**"),
        ("| Status | Mood |\n|---|---|\n| Approved | good |", "| Status |"),
    ] {
        let doc = DOC.replace("**Status:** Approved\n**Mood:** good", head);
        assert!(is_protected(&doc, item), "{head}");
        assert!(!is_protected(&doc, "One file"), "{head}");
    }
    let front = format!("---\nstatus: approved\ngate: closed\n---\n\n{DOC}");
    assert!(is_protected(&front, "gate: closed"));
    assert!(is_protected(&front, "**Mood:**"));
    let without = DOC.replace("**Status:** Approved\n**Mood:** good", "Some words.");
    assert!(!is_protected(&without, "Some words"));
}

/// The only heading of level 1 names a topic. What stands right under it has no other one.
#[test]
fn a_title_with_one_of_the_words_protects_what_has_no_other_heading() {
    let doc = DOC.replace(
        "A tool\n\n**Status:** Approved\n**Mood:** good",
        "Goals of a tool\n\nIt is fast.",
    );
    assert!(is_protected(&doc, "It is fast"));
    assert!(!is_protected(&doc, "One file"));
}

#[test]
fn every_item_is_protected_without_goals_or_when_the_doc_cannot_be_read() {
    let goals = "## Goals\n\n- It works every time\n\n";
    let in_a_phase = DOC
        .replace(goals, "")
        .replace("- Write the file\n", "- Write the file\n- Goals:\n  - Be quick\n");
    for doc in [
        // "## Non-Goals" is left: what the plan does not do is no goal.
        DOC.replace(goals, ""),
        DOC.replace("## Goals\n", "## Goals for riki\n"),
        DOC.replace(goals, "## Goals\n\n"),
        in_a_phase,
        DOC.replace("### Phase 1", "### Part 1"),
        String::new(),
    ] {
        let all: Vec<usize> = (1..=plan_items(&doc).len() + 1).collect();
        assert_eq!(protected(&doc, REPO, &all), all, "{doc}");
    }
}

#[test]
fn a_number_that_the_plan_does_not_have_is_protected() {
    let free = number(DOC, "One file");
    assert_eq!(protected(DOC, REPO, &[0, free, 999]), [0, 999]);
}

#[test]
fn line_endings_change_nothing() {
    let all: Vec<usize> = (1..=plan_items(DOC).len()).collect();
    let expected = protected(DOC, REPO, &all);
    assert!(expected.len() < all.len());
    assert_eq!(protected(&DOC.replace('\n', "\r\n"), REPO, &all), expected);
}

/// The items of the recorded case of Phase 0: the goals, and the two that the Director changed.
#[test]
fn the_items_of_the_recorded_case() {
    let riki = include_str!("../../../tests/fixtures/riki-git-output-plan.md");
    assert_eq!(
        protected(riki, "scottidler/riki", &[11, 12, 13, 14, 22, 27]),
        [11, 12, 13, 14]
    );
}

/// `DOC` with `text` above its first section, where nothing has a known label.
fn at_the_head(text: &str) -> String {
    DOC.replace("**Status:** Approved\n**Mood:** good", text)
}

/// The audit reads such a label as a whole, and a reader of single lines does not see it.
#[test]
fn a_label_that_goes_on_in_the_next_line_is_protected() {
    for text in [
        "**The primary\ngoal of this project plan and of the design:** tokens are never logged",
        "**The resolved and final\ndecision of this project plan:** tokens are never logged",
        "**The final\nacceptance criteria of this project plan:** tokens are never logged",
    ] {
        let doc = at_the_head(text);
        let number = number(&doc, "never logged");
        let is_bound = binding_sentences(&doc, &[]).iter().any(|s| s.number == number);
        assert!(is_bound, "the audit does not bind {text:?}");
        assert!(is_protected(&doc, "never logged"), "{text:?} is free");
        assert!(!is_protected(&doc, "One file"), "{text:?}");
    }
    // Anywhere else the audit does not bind it, and a reader sees the promise.
    assert_protected("Some words. **The\ngoal:** it is fast", "it is fast");
    assert_protected("- **Definition\n  of done**: it is fast", "it is fast");
}

/// The guard and the audit read the same plan. What the audit compares with the branch is never
/// free, whatever the two of them make of a label.
#[test]
fn whatever_the_audit_binds_is_protected() {
    let fixtures = [
        include_str!("../../../tests/fixtures/doc/claude.md"),
        include_str!("../../../tests/fixtures/doc/riki.md"),
        include_str!("../../../tests/fixtures/doc/second-brain.md"),
        include_str!("../../../tests/fixtures/eratosthenes-goal.md"),
        include_str!("../../../tests/fixtures/lokr.md"),
        include_str!("../../../tests/fixtures/orphan-sweep-plan.md"),
        include_str!("../../../tests/fixtures/riki-git-output-plan.md"),
        include_str!("../../../tests/fixtures/secrets-split-plan.md"),
        include_str!("../../../tests/fixtures/trusted-branch-plan.md"),
        include_str!("../../../tests/fixtures/whitespace-goal.md"),
    ];
    let mut docs = fixtures.map(str::to_string).to_vec();
    docs.push(DOC.to_string());
    docs.push(at_the_head(
        "**The primary\ngoal of this project plan and of the design:** tokens are never logged",
    ));
    docs.push(format!(
        "Words above the title.\n\n{}",
        at_the_head("**Goal:** it is fast")
    ));
    // Too long for a label of the guard, and on one line.
    for label in ["The main goal of this project", "The final decision of this project"] {
        docs.push(at_the_head(&format!("**1.** {label}: Tokens are never logged.")));
    }
    for doc in docs {
        let bound: Vec<usize> = binding_sentences(&doc, &[]).iter().map(|s| s.number).collect();
        assert!(!bound.is_empty());
        let mut free = bound.clone();
        let known = protected(&doc, REPO, &bound);
        free.retain(|number| !known.contains(number));
        assert!(
            free.is_empty(),
            "{free:?} bind and are free in {:?}",
            doc.lines().next()
        );
    }
}

#[test]
fn a_promise_under_another_name_is_protected() {
    for title in [
        "### Requirements",
        "### Non-functional requirements for v1",
        "### The one hard constraint",
        "### Objectives",
        "### Recovery invariant (crash consistency)",
        "### Success Metrics",
        "### Definition of Done",
        "### Exit conditions",
        "### Verify",
        "### Verification",
        "### How to verify",
        "### Must",
        "### Must-haves",
        "### What must hold",
        "Hard constraints:",
        "**Done when**",
        "The server must:",
        "- Invariants",
        "- **Constraint.** What we have seen in the last year makes one thing clear. All of it counts.",
        "- The server must not:",
    ] {
        let indent = if title.starts_with('-') { "  " } else { "" };
        assert_protected(&format!("{title}\n\n{indent}- It is fast"), "It is fast");
    }
    for item in [
        "**Done when:** it is fast",
        "- **Verify:** it is fast",
        "- Exit condition: it is fast",
        "**Hard requirement**: it is fast",
        "| Constraint | Value |\n|---|---|\n| it is fast | yes |",
    ] {
        assert_protected(item, "it is fast");
    }
    let phase = DOC.replace(
        "- Write the file\n",
        "- Write the file\n- **Done when:**\n  - It is fast\n",
    );
    assert!(is_protected(&phase, "It is fast") && !is_protected(&phase, "Write the file"));
    // A promise is one for the other rules too.
    let again = in_the_design("### Constraints\n\n- It never writes a log\n\n### More\n\nSo it never writes a log.");
    assert!(is_protected(&again, "So it never"));
}

/// These words are in many titles and sentences that promise nothing.
#[test]
fn a_design_that_only_has_such_a_word_in_it_stays_free() {
    for text in [
        "### Deploy and verify\n\n- It is fast",
        "### Round 1, all must-fix items\n\n- It is fast",
        "### How we verify a build without a network\n\n- It is fast",
        "- This says at length what we have tried, and that a constraint of the old table made all of it slow. We do \
         something else now.\n  - It is fast",
        "- It must keep the order of all rows\n  - It is fast",
        "- Verify the build, it is small. It is fast",
        "- Tests must bite: It is fast",
    ] {
        assert!(!is_protected(&in_the_design(text), "It is fast"), "{text:?}");
    }
    let phase = DOC.replace("### Phase 1: Build it", "### Phase 1: Build and verify it");
    assert!(!is_protected(&phase, "Write the file"));

    for doc in [
        include_str!("../../../tests/fixtures/doc/claude.md"),
        include_str!("../../../tests/fixtures/doc/riki.md"),
        include_str!("../../../tests/fixtures/doc/second-brain.md"),
        include_str!("../../../tests/fixtures/riki-git-output-plan.md"),
    ] {
        let reading = Reading::of(doc, REPO).unwrap();
        let mut items = reading.doc.items.iter();
        let swallowed = items.find(|item| reading.rows_of(item).contains(&Row::Promise));
        assert!(swallowed.is_none(), "{swallowed:?}");
    }
}
