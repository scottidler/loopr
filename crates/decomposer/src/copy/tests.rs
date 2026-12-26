use serde_json::{Value, json};

use super::{copy_into_brief, copy_into_criteria};
use crate::items::plan_items;
use crate::owners::assign_items;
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
- (context) When git fails:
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
- (context) When git fails:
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
    let written = ["`otto ci`  exits 0", "`otto ci` exits 0 twice"].map(str::to_string);
    let criteria = copy_into_criteria(written.to_vec(), &owners.works[0], &items);
    assert_eq!(criteria, ["`otto ci` exits 0 twice", "[1] `otto ci` exits 0"]);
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
