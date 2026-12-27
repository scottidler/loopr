use std::collections::{BTreeMap, BTreeSet};

use serde_json::{Value, json};

use super::{Owners, assign_items};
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
fn plan_items_that_are_blocks_become_requirements_of_the_work_that_lists_them_as_criteria() {
    let owners = assign(json!([child("A", json!([]), json!(["1-7"]))]), json!([])).expect("accepted");
    let work = &owners.works[0];
    assert_eq!(work.criteria, BTreeSet::from([1, 2, 3, 4]));
    assert_eq!(work.requirements.keys().copied().collect::<Vec<_>>(), [5, 6, 7]);
}

#[test]
fn plan_items_that_are_blocks_belong_whole_to_each_work_that_lists_them_as_criteria() {
    let owners = assign(
        json!([
            child("A", json!([{"items": ["1-4", "7"]}]), json!(["5-6"])),
            child("B", json!([{"items": ["5"], "part": "the tests"}]), json!(["5-6"])),
        ]),
        json!([]),
    )
    .expect("accepted");
    let part = |work: usize, number: usize| owners.works[work].requirements[&number].as_deref();
    assert_eq!((part(0, 5), part(0, 6)), (Some("all of it"), Some("all of it")));
    assert_eq!((part(1, 5), part(1, 6)), (Some("the tests"), Some("all of it")));
    assert_eq!(part(0, 7), None);
}

#[test]
fn plan_items_that_are_blocks_and_background_as_well_are_rejected() {
    let found = faults(
        json!([child("A", json!([{"items": ["1-4", "6-7"]}]), json!(["5"]))]),
        json!([{"items": ["5"], "reason": "history"}]),
    );
    assert_eq!(
        found,
        ["Items that a Work owns and that `background` lists as well: 5."]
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
        "Goals, non-goals and decisions in `background`, which belong to a Work: {}, {}, {}. \
         Decide for each one: it goes to the Works that change the code it is about.",
        number("fly"),
        number("walk"),
        number("by foot")
    );
    assert_eq!(error.lines().nth(1), Some(expected.as_str()), "{error}");
}

#[test]
fn plan_items_under_a_sole_heading_of_level_1_for_non_goals_are_rejected_as_background() {
    let items = plan_items("# Non-Goals\n\n- fly\n- swim\n");
    let reply = json!({
        "children": [child("A", json!([{"items": ["1"]}]), json!([]))],
        "background": [{"items": ["2"], "reason": "not to build"}],
    });
    let response = serde_json::from_value(reply).expect("reply");
    let error = assign_items(&items, &response).expect_err("rejected").to_string();
    assert!(error.contains("which belong to a Work: 2."), "{error}");
}

/// 1 is the goal and 2-4 the design. 5-6 are the tasks of phase 1 and 7-8 its
/// criteria, 9 and 10 those of phase 2. 11-12 stand outside of any phase.
const PHASES: &str = "\
# Planning Doc: Step 1 of the walk

## Goals
- walk

## Design
- the walker
- its flag
- its config

### Phase 1: Walk
- swap the walker
- add the flag
- **Success criteria:**
  - unit tests pass
  - `otto ci` exits 0

### Phase 2: Test
- write the tests

#### Success criteria
- they pass

## Acceptance Criteria
- the flag is in the help
- all tests pass
";

/// The faults when the Works A and B own these requirements and criteria.
fn phase_faults(a: (Value, Value), b: (Value, Value)) -> Vec<String> {
    let works = [("A", a), ("B", b)].map(|(title, (requirements, criteria))| {
        child(title, json!([{"items": requirements, "part": "all of it"}]), criteria)
    });
    let response = serde_json::from_value(json!({"children": works})).expect("reply");
    match assign_items(&plan_items(PHASES), &response) {
        Ok(_) => Vec::new(),
        Err(e) => e.to_string().lines().skip(1).map(str::to_string).collect(),
    }
}

#[test]
fn plan_items_that_are_criteria_of_a_phase_are_rejected_at_other_works_alone() {
    let expected = |numbers: &str| {
        [format!(
            "Success criteria that no Work building their phase owns: {numbers}. \
             \"Phase 1: Walk\" is built by \"A\"."
        )]
    };
    let found = phase_faults((json!(["1-6"]), json!(["7"])), (json!(["9"]), json!(["8", "10-12"])));
    assert_eq!(found, expected("8"));
    // The same as a requirement, and two that could excuse each other.
    let found = phase_faults((json!(["1-6"]), json!(["7"])), (json!(["8-9"]), json!(["10-12"])));
    assert_eq!(found, expected("8"));
    let found = phase_faults((json!(["1-6"]), json!([])), (json!(["9"]), json!(["7-8", "10-12"])));
    assert_eq!(found, expected("7-8"));
    // Under a heading of its own, in the other phase.
    let found = phase_faults((json!(["1-6"]), json!(["7-8", "10"])), (json!(["9"]), json!(["11-12"])));
    assert_eq!(
        found,
        ["Success criteria that no Work building their phase owns: 10. \"Phase 2: Test\" is built by \"B\"."]
    );
}

#[test]
fn plan_items_that_are_criteria_of_a_phase_can_go_to_any_work_that_builds_it() {
    // At its builder, and at another Work in addition.
    let found = phase_faults((json!(["1-6"]), json!(["7-8"])), (json!(["9"]), json!(["8", "10-12"])));
    assert_eq!(found, [""; 0]);
    // Each Work builds a part of phase 1 and has one of its criteria.
    let found = phase_faults(
        (json!(["1-5"]), json!(["7"])),
        (json!(["6", "9"]), json!(["8", "10-12"])),
    );
    assert_eq!(found, [""; 0]);
}

#[test]
fn plan_items_that_are_criteria_outside_a_phase_can_go_to_any_work() {
    // B builds nothing, and gets the flat criteria 11 and 12.
    let found = phase_faults(
        (json!(["1-6", "9"]), json!(["7-8", "10"])),
        (json!([]), json!(["11-12"])),
    );
    assert_eq!(found, [""; 0]);

    // The title of a plan is not a phase of it.
    let plan = "# Step 1: walk\n\n- swap the walker\n\n## Success criteria\n\n- it walks";
    let response = serde_json::from_value(json!({"children": [
        child("A", json!([{"items": ["1"]}]), json!([])),
        child("B", json!([]), json!(["2"])),
    ]}))
    .expect("reply");
    assert!(assign_items(&plan_items(plan), &response).is_ok());
}

/// "Already covered by item 2" lost tasks in two paid runs.
#[test]
fn plan_items_of_a_phase_that_a_work_builds_are_rejected_as_background() {
    let faults_with = |a: Value, background: Value| {
        let response = serde_json::from_value(json!({
            "children": [child("A", json!([{"items": a}]), json!([]))],
            "background": [{"items": background, "reason": "covered"}],
        }))
        .expect("reply");
        match assign_items(&plan_items(PHASES), &response) {
            Ok(_) => Vec::new(),
            Err(e) => e.to_string().lines().skip(1).map(str::to_string).collect(),
        }
    };
    // Item 6 is a task of phase 1, and item 8 one of its criteria.
    assert_eq!(
        faults_with(json!(["1-5", "7", "9-12"]), json!(["6", "8"])),
        [
            "Items in `background` of a phase that Works build, also when another item says the same: 6, 8. \
          \"Phase 1: Walk\" is built by \"A\"."
        ]
    );
    // Nobody builds phase 2: the plan can put it elsewhere.
    assert_eq!(
        faults_with(json!(["1-8", "11-12"]), json!(["9-10"])),
        Vec::<String>::new()
    );
    // The design outside of a phase can be history.
    assert_eq!(
        faults_with(json!(["1-2", "5-12"]), json!(["3-4"])),
        Vec::<String>::new()
    );
}

#[test]
fn plan_items_that_draw_the_solution_are_rejected_as_background() {
    let faults_with = |heading: &str| {
        let plan =
            format!("# Plan\n\n## Tasks\n\n- walk\n\n## {heading}\n\n### Overview\n\n```\na -> b\n```\n\nIt was so.");
        let response = serde_json::from_value(json!({
            "children": [child("A", json!([{"items": ["1"]}]), json!([]))],
            "background": [{"items": ["2-3"], "reason": "covered"}],
        }))
        .expect("reply");
        match assign_items(&plan_items(&plan), &response) {
            Ok(_) => String::new(),
            Err(e) => e.to_string().lines().skip(1).collect(),
        }
    };
    assert_eq!(
        faults_with("Proposed Solution"),
        "Fenced blocks of the proposed solution in `background`, \
         which belong to the Work that builds what they show: 2."
    );
    assert_eq!(faults_with("Background"), "");
}

#[test]
fn plan_items_of_a_phase_that_has_only_criteria_can_be_split() {
    let plan = "Intro.\n\n## Phase 1\n\n- **Success criteria:** `a` passes\n- Success criterion: `b` passes";
    let response = serde_json::from_value(json!({"children": [
        child("A", json!([{"items": ["1"]}]), json!(["2"])),
        child("B", json!([]), json!(["3"])),
    ]}))
    .expect("reply");
    assert!(assign_items(&plan_items(plan), &response).is_ok());
}

/// Every phase of a `/plan:create` doc has such a line, and nobody can build it.
#[test]
fn plan_items_of_a_phase_that_say_what_was_observed_can_be_background() {
    let plan = "## Phase 1\n\n- add the flag\n  Observed on main: there is none\n- **Success criteria:** it is there";
    let response = serde_json::from_value(json!({
        "children": [child("A", json!([{"items": ["1"]}]), json!(["3"]))],
        "background": [{"items": ["2"], "reason": "what was seen before"}],
    }))
    .expect("reply");
    let owners = assign_items(&plan_items(plan), &response).expect("nobody builds what was observed");
    assert!(owners.background.contains_key(&2));
}

#[test]
fn plan_items_that_are_metadata_of_a_phase_do_not_make_a_builder() {
    let faults_with = |metadata: &str| {
        let plan =
            format!("## Phase 1\n\n{metadata}\n\n- add the flag\n- **Success criteria:**\n  - `otto ci` exits 0");
        let response = serde_json::from_value(json!({"children": [
            child("A", json!([{"items": ["2"]}]), json!([])),
            child("B", json!([{"items": ["1"]}]), json!(["3"])),
        ]}))
        .expect("reply");
        match assign_items(&plan_items(&plan), &response) {
            Ok(_) => String::new(),
            Err(e) => e.to_string().lines().skip(1).collect(),
        }
    };
    for metadata in [
        "**Model:** opus",
        "**Model**: opus",
        "**Model:** opus\n**Depends on:** Phases 1, 2",
        "**Model:** opus\n**Part:** Part 5: A planning doc as input",
    ] {
        assert_eq!(
            faults_with(metadata),
            "Success criteria that no Work building their phase owns: 3. \"Phase 1\" is built by \"A\".",
            "{metadata}"
        );
    }
    for task in [
        "**Task:** put the new flag into the help",
        "**Model:** opus\nAdd the config.",
        "**Swap** the walker",
        "- **Config:** add it",
        "Model: opus",
    ] {
        assert_eq!(faults_with(task), "", "{task}");
    }
}

/// The reply that lost line 138 in a paid run, with the line about the model
/// of phase 1 in addition.
#[test]
fn plan_items_of_the_saved_plan_need_more_than_the_model_line_of_a_phase() {
    let items = plan_items(include_str!("../../tests/fixtures/whitespace-goal.md"));
    let model = items
        .iter()
        .find(|i| i.text == "**Model:** opus")
        .expect("model")
        .number;
    let on_line = |line: usize| items.iter().find(|i| i.lines.contains(&line)).expect("item").number;
    let (ci, phase_2) = (on_line(138), on_line(142));
    let others: Vec<String> = (1..=items.len())
        .filter(|n| ![model, ci, phase_2].contains(n))
        .map(|n| n.to_string())
        .collect();
    let response = serde_json::from_value(json!({"children": [
        child("Walker", json!([{"items": others}]), json!([])),
        child("Tests", json!([{"items": [model.to_string(), phase_2.to_string()]}]), json!([ci.to_string()])),
    ]}))
    .expect("reply");
    let error = assign_items(&items, &response).expect_err("rejected").to_string();
    assert!(
        error.contains(&format!(
            "Success criteria that no Work building their phase owns: {ci}. "
        )),
        "{error}"
    );
}

/// The error when these items are background and one Work owns the rest.
fn background_error(plan: &str, background: &[&str]) -> Option<String> {
    let items = plan_items(plan);
    let (dropped, owned): (Vec<_>, Vec<_>) = items.iter().partition(|i| background.contains(&i.text.as_str()));
    assert_eq!(dropped.len(), background.len(), "{items:?}");
    let numbers = |items: &[&crate::items::PlanItem]| items.iter().map(|i| i.number.to_string()).collect::<Vec<_>>();
    let response = serde_json::from_value(json!({
        "children": [child("A", json!([{"items": numbers(&owned)}]), json!([]))],
        "background": [{"items": numbers(&dropped), "reason": "recorded"}],
    }));
    let result = assign_items(&items, &response.expect("reply"));
    result.err().map(|e| e.to_string())
}

const WHOLE_PLAN_CRITERIA: &str = "\
# Planning Doc: The walk

## Tasks
- walk

## Acceptance Criteria
- [ ] `walk --help` prints the flag
  - Observed on main: no match.
  - also with `--quiet`
- [ ] Over 7 days after the install, no error is logged
- [ ] Operator steps 1 and 2 pass
- [ ] The lock is gone after an error
";

#[test]
fn plan_items_that_are_acceptance_criteria_of_the_whole_plan_are_rejected_as_background() {
    for (criterion, number) in [
        ("`walk --help` prints the flag", 2),
        ("also with `--quiet`", 4),
        ("The lock is gone after an error", 7),
    ] {
        let error = background_error(WHOLE_PLAN_CRITERIA, &[criterion]).expect(criterion);
        assert_eq!(
            error.lines().skip(1).collect::<Vec<_>>(),
            [format!(
                "Acceptance criteria of the whole Plan in `background`, which belong to the Works whose files can \
                 make them fail: {number}."
            )]
        );
    }
}

#[test]
fn plan_items_that_no_work_can_show_are_accepted_as_background() {
    let beyond = [
        "Observed on main: no match.",
        "Over 7 days after the install, no error is logged",
        "Operator steps 1 and 2 pass",
    ];
    assert_eq!(background_error(WHOLE_PLAN_CRITERIA, &beyond), None);
}

#[test]
fn plan_items_that_only_mention_an_operator_step_are_rejected_as_background() {
    let plan = "\
# Planning Doc: The walk

## Tasks
- walk

## Acceptance Criteria
- [ ] The CLI refuses an operator step between two phases:
  - it prints the reason
- [ ] An operator step 0 is refused
- [ ] Operator steps are numbered from 1
- [ ] All operator steps pass
- [ ] **Operator step 2** passes, and:
  - its result is in this doc
";
    for criterion in [
        "it prints the reason",
        "An operator step 0 is refused",
        "Operator steps are numbered from 1",
    ] {
        assert!(background_error(plan, &[criterion]).is_some(), "{criterion}");
    }
    let beyond = ["All operator steps pass", "its result is in this doc"];
    assert_eq!(background_error(plan, &beyond), None);
}

#[test]
fn plan_items_that_are_acceptance_criteria_of_a_phase_count_as_its_success_criteria() {
    // The plan puts Phase 2 elsewhere, so nobody builds it.
    let plan = "\
## Phase 1: Walk
- walk

## Phase 2: Run
- run

### Acceptance criteria
- it runs
";
    assert_eq!(background_error(plan, &["run", "it runs"]), None);
    let error = background_error(plan, &["run"]);
    assert_eq!(
        error, None,
        "a criterion alone does not make its owner a builder of the phase"
    );
}

const SHARED_GOAL: &str = "## Goals\n\n- people can buy\n\n## Work\n\n- the cart\n- the till\n";

fn shared_goal(cart: Value, till: Value) -> Result<Owners, String> {
    let response = serde_json::from_value(json!({"children": [cart, till]})).expect("reply");
    assign_items(&plan_items(SHARED_GOAL), &response).map_err(|e| e.to_string())
}

/// A criterion has no part, so both Works would get the whole goal.
#[test]
fn plan_items_that_are_a_shared_goal_need_a_part_in_every_form() {
    let fault = "Goals, non-goals and decisions with several owners in `plan_criteria`, which belong in \
                 `plan_requirements` with a `part` for each: 1.";
    let part = json!({"items": ["1"], "part": "the picking"});
    for cart in [
        child("cart", json!([{"items": ["2"]}]), json!(["1"])),
        child("cart", json!([{"items": ["2"]}, part]), json!(["1"])),
    ] {
        let till = child(
            "till",
            json!([{"items": ["3"]}, {"items": ["1"], "part": "the paying"}]),
            json!([]),
        );
        let error = shared_goal(cart, till).expect_err("rejected");
        assert!(error.contains(fault), "{error}");
    }
    let alone = child("cart", json!([{"items": ["2"]}]), json!(["1"]));
    let till = child("till", json!([{"items": ["3"]}]), json!([]));
    assert!(shared_goal(alone, till).is_ok(), "a sole owner builds all of it");
}

#[test]
fn plan_items_that_were_observed_under_a_goal_can_be_background() {
    let items = plan_items("## Goals\n- Preserve A.\n  Observed on main: A fails.\n");
    let reply = json!({
        "children": [child("A", json!([{"items": ["1"]}]), json!([]))],
        "background": [{"items": ["2"], "reason": "observed"}],
    });
    let response = serde_json::from_value(reply).expect("reply");
    assert!(assign_items(&items, &response).is_ok());
}
