use super::{Section, section_named, section_of};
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
