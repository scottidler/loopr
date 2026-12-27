use super::{Section, is_observation, section_named, section_of};
use crate::items::plan_items;

#[test]
fn plan_items_are_requirements_only_under_a_heading_that_says_so() {
    for (heading, section) in [
        ("Goals", Section::Rules),
        ("Goal", Section::Rules),
        ("**Non-Goals:**", Section::Rules),
        ("NON GOALS", Section::Rules),
        ("Nongoals", Section::Rules),
        ("Goals & Non-Goals", Section::Rules),
        ("Goals and scope", Section::Rules),
        ("Phase 2 goals", Section::Rules),
        ("Resolved Decisions", Section::Decisions),
        ("3. Key design decisions", Section::Decisions),
        ("Decision Log", Section::Decisions),
        ("Acceptance Criteria", Section::AcceptanceCriteria),
        ("**Acceptance criterion:**", Section::AcceptanceCriteria),
    ] {
        assert_eq!(section_named(heading), Some(section), "{heading}");
    }
    for heading in [
        "Alternatives Considered",
        "Alternatives to this decision",
        "Alternative 1: store goals as JSON",
        "Open Decisions",
        "Rejected goals",
        "Goalkeeper",
        "Undecided",
        "Background",
        "The plan",
        "Criteria",
        "Success criteria",
        "Goal criteria",
        "Rejected acceptance criteria",
        "",
    ] {
        assert_eq!(section_named(heading), None, "{heading}");
    }
}

#[test]
fn the_innermost_heading_or_lead_in_decides_and_names_the_place() {
    let items = plan_items(
        "\
# Goals of the walk

- history

## Problem

### Non-Goals

- **Never build these:**
  - a cache

Decisions:
- by foot

#### Speed

- run
",
    );
    let section = |text: &str| {
        let item = items.iter().find(|i| i.text == text).expect(text);
        section_of(item, &items)
    };
    assert_eq!(section("history"), None, "the title of the plan names no section");
    assert_eq!(
        section("a cache"),
        Some((Section::Rules, "Non-Goals > **Never build these:**".to_string()))
    );
    assert_eq!(section("by foot"), Some((Section::Decisions, "Decisions:".to_string())));
    assert_eq!(section("run"), Some((Section::Rules, "Non-Goals > Speed".to_string())));
}

#[test]
fn an_observation_can_say_where_and_when() {
    for text in [
        "Observed on main: 3 tests fail",
        "**Observed on `main` (`8a6836b`, 2026-12-26):** exit 1",
        "Observed 2026-12-26: exit 1",
        "Observed after Phase 3: exit 0",
        "Observed: exit 1",
    ] {
        assert!(is_observation(text), "{text}");
    }
    for text in [
        "Observed on main",
        "Observed values: they are stored",
        "What was observed on main: nothing",
    ] {
        assert!(!is_observation(text), "{text}");
    }
}

#[test]
fn what_was_observed_or_is_an_alternative_binds_nobody() {
    let plan = "\
**Goal:** keep it small

## Goals

- be fast
  Observed on main: it takes a minute

## Resolved Decisions

- numbers are integers

### Alternative 2: floats

- easier to print
";
    let items = plan_items(plan);
    let bound = items.iter().filter(|item| section_of(item, &items).is_some());
    let bound: Vec<&str> = bound.map(|item| item.text.as_str()).collect();
    assert_eq!(bound, ["**Goal:** keep it small", "be fast", "numbers are integers"]);
}
