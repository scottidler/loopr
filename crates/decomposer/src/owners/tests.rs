use std::collections::{BTreeMap, BTreeSet};

use serde_json::{Value, json};

use super::{Owners, assign_items, names_requirements};
use crate::items::plan_items;

/// 1 to 4 are bullets, 5 is a table, 6 a quote and 7 a fence.
const PLAN: &str = "\
- one
- two
- three
- four

| five |

> six

```
seven
```
";

fn child(title: &str, requirements: Value, criteria: Value) -> Value {
    json!({"title": title, "plan_requirements": requirements, "plan_criteria": criteria})
}

fn assign(children: Value, background: Value) -> Result<Owners, String> {
    let response = serde_json::from_value(json!({"children": children, "background": background})).expect("reply");
    assign_items(&plan_items(PLAN), &response).map_err(|e| e.to_string())
}

/// The lines of the error behind its first one.
fn faults(children: Value, background: Value) -> Vec<String> {
    let error = assign(children, background).expect_err("must be rejected");
    error.lines().skip(1).map(str::to_string).collect()
}

#[test]
fn plan_items_with_an_owner_each_are_accepted() {
    let owners = assign(
        json!([
            child(
                "A",
                json!([{"items": ["1-2", " 5 - 6 "], "part": "the walker"}]),
                json!(["3"])
            ),
            child(
                "B",
                json!([{"items": ["2"], "part": "all of it"}, {"items": ["7"]}]),
                json!(["3"])
            ),
        ]),
        json!([{"items": ["4"], "reason": "history"}]),
    )
    .expect("accepted");

    let walker = Some("the walker".to_string());
    let requirements = [1, 2, 5, 6].map(|n| (n, walker.clone()));
    assert_eq!(owners.works[0].requirements, BTreeMap::from(requirements));
    assert_eq!(
        owners.works[1].requirements,
        BTreeMap::from([(2, Some("all of it".to_string())), (7, None)])
    );
    // A criterion has no part, so two Works can own one.
    assert!(owners.works.iter().all(|w| w.criteria == BTreeSet::from([3])));
    assert_eq!(owners.background, BTreeMap::from([(4, "history".to_string())]));
}

#[test]
fn plan_items_listed_twice_by_a_work_are_one_criterion_or_one_requirement() {
    let requirements = json!([
        {"items": ["1-7"]},
        {"items": ["4"], "part": "the parser"},
        {"items": ["4"], "part": "its tests"},
    ]);
    let owners = assign(json!([child("A", requirements, json!(["3"]))]), json!([])).expect("accepted");
    let work = &owners.works[0];
    assert_eq!(work.criteria, BTreeSet::from([3]));
    assert!(!work.requirements.contains_key(&3));
    assert_eq!(work.requirements[&4].as_deref(), Some("the parser; its tests"));
}

#[test]
fn plan_items_without_an_owner_are_rejected() {
    let found = faults(
        json!([child("A", json!([{"items": ["1", "5-7"]}]), json!([]))]),
        json!([]),
    );
    assert_eq!(
        found,
        [
            "Items with neither a Work nor a `background` entry: 2-4.",
            "[2] two",
            "[3] three",
            "[4] four"
        ]
    );
}

#[test]
fn plan_items_of_a_work_and_the_background_are_rejected() {
    let found = faults(
        json!([child("A", json!([{"items": ["1-2", "4-7"]}]), json!(["3"]))]),
        json!([{"items": ["1", "3"], "reason": "history"}]),
    );
    assert_eq!(
        found,
        ["Items that a Work owns and that `background` lists as well: 1, 3."]
    );
}

#[test]
fn plan_items_outside_the_list_are_rejected() {
    let requirements = json!([{"items": ["0", "1-7", "6-9"]}]);
    let found = faults(json!([child("A", requirements, json!(["99999999999"]))]), json!([]));
    assert_eq!(
        found,
        [r#"Entries outside the list, which goes from 1 to 7: "99999999999", "0", "6-9"."#]
    );
}

#[test]
fn plan_items_in_an_unreadable_range_are_rejected() {
    let requirements = json!([{"items": ["1-7", "5-3", "two", "1-2-3", ""]}]);
    let found = faults(json!([child("A", requirements, json!([]))]), json!([]));
    assert_eq!(
        found,
        [r#"Entries that are neither a number nor a range such as "21-24": "5-3", "two", "1-2-3", ""."#]
    );
}

#[test]
fn plan_items_in_the_background_without_a_reason_are_rejected() {
    for entry in [json!({"items": ["1-2"], "reason": " "}), json!({"items": ["1-2"]})] {
        let found = faults(
            json!([child("A", json!([{"items": ["3-7"]}]), json!([]))]),
            json!([entry]),
        );
        assert_eq!(found, ["Items in `background` with a blank `reason`: 1-2."]);
    }
}

#[test]
fn plan_items_that_are_blocks_are_rejected_as_criteria() {
    let found = faults(json!([child("A", json!([]), json!(["1-7"]))]), json!([]));
    assert_eq!(
        found,
        ["Tables, quotes and fenced blocks in `plan_criteria`, which can only be requirements: 5-7."]
    );
}

#[test]
fn plan_items_with_several_owners_and_no_part_are_rejected() {
    let found = faults(
        json!([
            child("A", json!([{"items": ["1-6"], "part": "the walker"}]), json!([])),
            child("B", json!([{"items": ["2", "7"], "part": " "}]), json!([])),
        ]),
        json!([]),
    );
    assert_eq!(
        found,
        [r#"Items with several owners, where "B" does not say its `part`: 2."#]
    );
}

#[test]
fn plan_items_that_are_all_background_are_rejected() {
    let found = faults(
        json!([child("A", json!([]), json!([]))]),
        json!([{"items": ["1-7"], "reason": "history"}]),
    );
    assert_eq!(found, ["No Work owns any item."]);
}

#[test]
fn plan_items_with_long_text_are_quoted_as_far_as_they_fit() {
    let plan: String = (1..=200)
        .map(|n| format!("- {n} {}\n  wraps\n", "ä".repeat(200)))
        .collect();
    let response = serde_json::from_value(json!({"children": [child("A", json!([]), json!([]))]})).expect("reply");
    let error = assign_items(&plan_items(&plan), &response)
        .expect_err("rejected")
        .to_string();
    assert!(error.contains("`background` entry: 1-200.\n"), "{error}");
    assert!(error.contains(&format!("\n[1] 1 {}...\n", "ä".repeat(98))), "{error}");
    assert!(error.ends_with("..."), "the last quote is cut: {error}");
    assert!(error.len() <= crate::prompt::RETRY_ERROR_MAX_BYTES, "{}", error.len());
}

#[test]
fn plan_items_under_goals_non_goals_and_decisions_are_rejected_as_background() {
    let plan = "\
# Planning Doc: Goals

## Problem
- history

**Non-goals:**
- fly

Decisions: we wrote them down.
- in March

## Goals

### Speed
- walk

## Alternatives to this decision
- run

- Resolved decisions:
  - by foot
";
    let items = plan_items(plan);
    let reply = json!({
        "children": [child("A", json!([]), json!([]))],
        "background": [{"items": [format!("1-{}", items.len())], "reason": "recorded"}],
    });
    let response = serde_json::from_value(reply).expect("reply");
    let error = assign_items(&items, &response).expect_err("rejected").to_string();
    let number = |text| items.iter().find(|i| i.text == text).expect("item").number;
    let expected = format!(
        "Goals, non-goals and decisions in `background`, which belong to a Work: {}, {}, {}.",
        number("fly"),
        number("walk"),
        number("by foot")
    );
    assert_eq!(error.lines().nth(1), Some(expected.as_str()), "{error}");
}

#[test]
fn plan_items_are_requirements_only_under_a_heading_that_says_so() {
    for heading in [
        "Goals",
        "Goal",
        "**Non-Goals:**",
        "NON GOALS",
        "Nongoals",
        "Goals & Non-Goals",
        "Goals and scope",
        "Resolved Decisions",
        "3. Key design decisions",
        "Decision Log",
        "Phase 2 goals",
    ] {
        assert!(names_requirements(heading), "{heading}");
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
        "",
    ] {
        assert!(!names_requirements(heading), "{heading}");
    }
}
