use serde_json::{Value, json};

use super::{copy_into_brief, copy_into_criteria};
use crate::items::plan_items;
use crate::owners::{OwnedItems, assign_items};
use crate::tool::DecomposeResponse;

const PLAN: &str = "\
# Planning Doc: Walk

> Phases 1 and 2 only.

## Behaviour

- Skip what git ignores,
  as git does
- Never rewrite a skipped file

## Design

When git fails:

- exit 1
  - and name the file
- write nothing

```rust
fn walk() {

    todo!()
}
```

### Tests

- [ ] `otto ci`
  exits 0
- Unit tests and end to end tests.
";

fn child(title: &str, requirements: Value, criteria: Value) -> Value {
    json!({
        "title": title,
        "content": format!("Build {title}.\n"),
        "plan_requirements": requirements,
        "plan_criteria": criteria,
    })
}

/// The brief and the criteria of every child. Items without an owner go to the
/// background.
fn copy(plan: &str, children: Value, background: &[&str]) -> Vec<(String, Vec<String>)> {
    let items = plan_items(plan);
    let reply = json!({"children": children, "background": [{"items": background, "reason": "history"}]});
    let response: DecomposeResponse = serde_json::from_value(reply).expect("reply");
    let owners = assign_items(&items, &response).expect("assigned").works;
    owners
        .iter()
        .enumerate()
        .map(|(index, owned)| {
            (
                copy_into_brief(index, &response.children, &owners, &items),
                copy_into_criteria(vec!["assert it walks".to_string()], owned, &items),
            )
        })
        .collect()
}

#[test]
fn plan_items_are_copied_into_the_brief_under_their_headings() {
    let copied = copy(
        PLAN,
        json!([child("A", json!([{"items": ["1-7", "9"]}]), json!(["8"]))]),
        &[],
    );
    let expected = "\
Build A.

## From the Plan

- [1]
  > Phases 1 and 2 only.

Behaviour
- [2] Skip what git ignores,
  as git does
- [3] Never rewrite a skipped file

Design
- (for all below) When git fails:
  - [4] exit 1
    - [5] and name the file
  - [6] write nothing
- [7]
  ```rust
  fn walk() {

      todo!()
  }
  ```

Design > Tests
- [9] Unit tests and end to end tests.";
    assert_eq!(copied[0].0, expected);
}

#[test]
fn plan_items_keep_a_parent_bullet_that_another_work_owns() {
    let copied = copy(
        PLAN,
        json!([
            child("A", json!([{"items": ["5"]}]), json!([])),
            child("B", json!([{"items": ["1-4", "6-9"]}]), json!([])),
        ]),
        &[],
    );
    let expected = "\
Build A.

## From the Plan

Design
- (for all below) When git fails:
  - (context) exit 1
    - [5] and name the file";
    assert_eq!(copied[0].0, expected);
}

#[test]
fn plan_items_with_several_owners_show_each_its_part_and_the_others() {
    let copied = copy(
        PLAN,
        json!([
            child(
                "A",
                json!([{"items": ["9"], "part": "the unit\ntests."}, {"items": ["1-6"]}]),
                json!(["8"])
            ),
            child(
                "B",
                json!([{"items": ["9"], "part": "the rest"}, {"items": ["8"], "part": "all of it"}]),
                json!([])
            ),
            child(
                "C",
                json!([{"items": ["9"], "part": "all of it"}, {"items": ["7"]}]),
                json!([])
            ),
        ]),
        &[],
    );
    let ends = [
        "- [9] Unit tests and end to end tests.\n  This Work's part: the unit tests. Also given to \"B\", \"C\".",
        "- [9] Unit tests and end to end tests.\n  This Work's part: the rest. Also given to \"A\", \"C\".",
        "- [9] Unit tests and end to end tests.\n  This Work's part: all of it. Also given to \"A\", \"B\".",
    ];
    for ((brief, _), end) in copied.iter().zip(ends) {
        assert!(brief.ends_with(end), "{brief}");
    }
    // An owner by criterion is an owner too.
    let shared = "exits 0\n  This Work's part: all of it. Also given to \"A\".";
    assert!(copied[1].0.contains(shared), "{}", copied[1].0);
}

/// Otherwise the Work would leave the rest of the item to nobody.
#[test]
fn plan_items_with_one_owner_show_no_part() {
    let children = json!([child(
        "A",
        json!([{"items": ["9"], "part": "the unit tests"}]),
        json!([])
    )]);
    let brief = &copy(PLAN, children, &["1-8"])[0].0;
    assert!(brief.ends_with("\n- [9] Unit tests and end to end tests."), "{brief}");
    assert!(!brief.contains("the unit tests"), "{brief}");
}

#[test]
fn plan_items_are_copied_into_the_criteria_on_one_line_each() {
    let copied = copy(
        PLAN,
        json!([child("A", json!([]), json!(["5", "8"]))]),
        &["1-4", "6-7", "9"],
    );
    let (brief, criteria) = &copied[0];
    assert_eq!(
        criteria[..],
        [
            "assert it walks",
            "[5] and name the file (Design > When git fails: > exit 1)",
            "[8] `otto ci` exits 0 (Design > Tests)",
        ]
    );
    // Without a requirement there is nothing to copy into the brief.
    assert_eq!(brief, "Build A.\n");
}

#[test]
fn plan_items_in_the_words_of_the_model_are_one_criterion() {
    let plan = "- `otto ci`\n  exits 0\n- history";
    let items = plan_items(plan);
    let response = serde_json::from_value(json!({
        "children": [child("A", json!([]), json!(["1"]))],
        "background": [{"items": ["2"], "reason": "history"}],
    }))
    .expect("reply");
    let owners = assign_items(&items, &response).expect("assigned");
    let written = ["`otto ci`\nexits 0", "`otto ci` exits 0 twice"].map(str::to_string);
    let criteria = copy_into_criteria(written.to_vec(), &owners.works[0], &items);
    assert_eq!(criteria, ["`otto ci` exits 0 twice", "[1] `otto ci` exits 0"]);
}

#[test]
fn plan_items_that_differ_in_the_spaces_of_a_command_are_two_criteria() {
    let items = plan_items("- prints `a b`\n- walk");
    let owned = OwnedItems {
        criteria: [1].into(),
        ..Default::default()
    };
    let criteria = copy_into_criteria(vec!["prints `a  b`".to_string()], &owned, &items);
    assert_eq!(criteria, ["prints `a  b`", "[1] prints `a b`"]);
}

/// A plan of nothing but non-goals would otherwise tell both agents to build them.
#[test]
fn plan_items_keep_a_sole_heading_of_level_1_that_names_non_goals() {
    let plan = "# Non-Goals\n\n- fly\n- swim\n";
    let copied = copy(plan, json!([child("A", json!([{"items": ["1-2"]}]), json!([]))]), &[]);
    assert!(
        copied[0].0.ends_with("\n\nNon-Goals\n- [1] fly\n- [2] swim"),
        "{}",
        copied[0].0
    );
}

/// Only the title of the plan is left out. "Non-Goals" says what not to build.
#[test]
fn plan_items_keep_a_heading_of_level_1_that_is_a_section() {
    let plan = "# Goals\n\n- walk\n\n# Non-Goals\n\n- fly\n";
    let copied = copy(plan, json!([child("A", json!([{"items": ["1-2"]}]), json!([]))]), &[]);
    let brief = &copied[0].0;
    assert!(
        brief.ends_with("\n\nGoals\n- [1] walk\n\nNon-Goals\n- [2] fly"),
        "{brief}"
    );
}

#[test]
fn plan_items_keep_the_spaces_inside_a_line_of_a_criterion() {
    let plan = "- it was slow\n- When `a  b`:\n  - `rg  'x   y'`  \n      prints\t1";
    let copied = copy(plan, json!([child("A", json!([]), json!(["2"]))]), &["1"]);
    assert_eq!(
        copied[0].1,
        ["assert it walks", "[2] `rg  'x   y'` prints\t1 (When `a  b`:)"]
    );
}

/// "(context)" means "not a requirement of this Work" to both agents.
#[test]
fn plan_items_point_to_a_parent_bullet_that_is_a_criterion_of_the_work() {
    let copied = copy(
        PLAN,
        json!([
            child("A", json!([{"items": ["5"]}]), json!(["4"])),
            child("B", json!([{"items": ["1-3", "6-9"]}]), json!([])),
        ]),
        &[],
    );
    let expected = "\
Build A.

## From the Plan

Design
- (for all below) When git fails:
  - (criterion [4]) exit 1
    - [5] and name the file";
    assert_eq!(copied[0].0, expected);
    assert_eq!(copied[0].1[1], "[4] exit 1 (Design > When git fails:)");
}

#[test]
fn plan_items_tell_parent_bullets_with_the_same_words_apart() {
    let plan = "## Phase\n\n- run it\n  - once\n- run it\n  - twice";
    let copied = copy(
        plan,
        json!([child("A", json!([{"items": ["2", "4"]}]), json!(["1", "3"]))]),
        &[],
    );
    let expected = "\
Phase
- (criterion [1]) run it
  - [2] once
- (criterion [3]) run it
  - [4] twice";
    assert!(copied[0].0.ends_with(expected), "{}", copied[0].0);
}

/// The sentence over a list says what the list is about, and nobody else has it.
#[test]
fn plan_items_keep_the_sentence_that_governs_them() {
    let plan = "## Goals\n\n- Add the export\n- Never change these files:\n  - src/auth.rs\n  - src/login.rs";
    let copied = copy(
        plan,
        json!([child("A", json!([{"items": ["1-2"]}]), json!(["3"]))]),
        &[],
    );
    assert!(
        copied[0]
            .0
            .ends_with("- [1] Add the export\n- (for all below) Never change these files:\n  - [2] src/auth.rs"),
        "{}",
        copied[0].0
    );
    assert_eq!(copied[0].1[1], "[3] src/login.rs (Goals > Never change these files:)");
}
