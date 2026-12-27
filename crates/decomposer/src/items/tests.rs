use super::{ItemKind, PlanItem, number_items, plan_items};

const FIXTURE: &str = include_str!("../../tests/fixtures/whitespace-goal.md");

fn texts(plan: &str) -> Vec<String> {
    plan_items(plan).into_iter().map(|i| i.text).collect()
}

fn contexts(plan: &str) -> Vec<Vec<String>> {
    plan_items(plan).into_iter().map(|i| i.context).collect()
}

fn heading_texts(item: &PlanItem) -> Vec<&str> {
    item.headings.iter().map(|h| h.text.as_str()).collect()
}

/// The only item that has this line of the plan.
fn item_at_line(items: &[PlanItem], line: usize) -> &PlanItem {
    let found: Vec<_> = items.iter().filter(|i| i.lines.contains(&line)).collect();
    assert_eq!(found.len(), 1, "line {line}");
    found[0]
}

/// Every line with words must be in one item, or in the context or headings of
/// an item further down.
fn assert_nothing_is_lost(plan: &str) {
    let items = plan_items(plan);
    for (index, line) in plan.lines().enumerate() {
        let line_number = index + 1;
        let words = line
            .trim_start_matches([' ', '-', '#'])
            .trim_start_matches("[ ] ")
            .trim_end();
        if words.is_empty() {
            continue;
        }
        let owners: Vec<_> = items.iter().filter(|i| i.lines.contains(&line_number)).collect();
        let is_above = items
            .iter()
            .filter(|i| *i.lines.start() > line_number)
            .any(|i| i.context.iter().any(|c| c.contains(words)) || i.headings.iter().any(|h| h.text == words));
        match owners[..] {
            [owner] => assert!(owner.text.contains(words), "line {line_number} of {plan:?}: {owner:?}"),
            [] => assert!(is_above, "line {line_number} of {plan:?} is lost: {items:?}"),
            _ => panic!("line {line_number} of {plan:?} is in {} items", owners.len()),
        }
    }
}

#[test]
fn plan_items_lose_no_line_of_the_whitespace_plan() {
    assert_nothing_is_lost(FIXTURE);
}

#[test]
fn plan_items_lose_no_line_of_any_short_plan() {
    // Every sequence of five lines from this set. The digits keep them apart.
    let kinds = [
        "",
        "## head",
        "text",
        "lead:",
        "- bullet",
        "- label:",
        "  - nested",
        "  inner:",
        "```",
        "| cell",
        "-",
    ];
    for code in 0..kinds.len().pow(5) {
        let plan: Vec<String> = (0..5u32)
            .map(|place| {
                let kind = kinds[code / kinds.len().pow(place) % kinds.len()];
                match kind {
                    "" | "```" | "-" => kind.to_string(),
                    _ => match kind.strip_suffix(':') {
                        Some(start) => format!("{start}{place}:"),
                        None => format!("{kind}{place}"),
                    },
                }
            })
            .collect();
        assert_nothing_is_lost(&plan.join("\n"));
    }
}

#[test]
fn plan_items_of_the_whitespace_plan_have_their_place() {
    let items = plan_items(FIXTURE);
    assert_eq!(items.len(), 114);
    assert!(items.iter().enumerate().all(|(index, i)| i.number == index + 1));

    let non_goal = item_at_line(&items, 46);
    assert!(heading_texts(non_goal).contains(&"Non-Goals"));
    assert!(!heading_texts(non_goal).contains(&"Goals"));
    assert_eq!(
        item_at_line(&items, 38).text,
        "Never scan or rewrite a file that today's walk skips (subset)"
    );

    let ci = item_at_line(&items, 138);
    assert_eq!((ci.text.as_str(), ci.lines.clone()), ("`otto ci` exits 0", 138..=138));
    assert_eq!(ci.context, ["**Model:** opus", "**Success criteria:**"]);

    let scope = item_at_line(&items, 8);
    assert_eq!((scope.kind, scope.lines.clone()), (ItemKind::Quote, 8..=8));
}

#[test]
fn plan_items_of_the_whitespace_plan_keep_their_lead_in() {
    let items = plan_items(FIXTURE);
    assert!(!items.iter().any(|i| i.lines.contains(&87)));
    let under: Vec<_> = items
        .iter()
        .filter(|i| i.context == ["Error handling:"])
        .map(|i| i.lines.clone())
        .collect();
    assert_eq!(under, [89..=89, 90..=90]);
}

#[test]
fn plan_items_keep_a_wrapped_line_with_its_item() {
    let plan = "One\ntwo\n\n- three\n  four\nfive\n- six\n\n1. seven\n   2026. eight\n";
    assert_eq!(
        texts(plan),
        ["One\ntwo", "three\nfour\nfive", "six", "1. seven\n2026. eight"]
    );
}

#[test]
fn plan_items_give_a_nested_bullet_its_parents() {
    let plan = "- [ ] a\n  - b\n    * [x] c\n  - d\n\n    more of d\n1. e\n  - f\n2. g";
    assert_eq!(texts(plan), ["a", "b", "c", "d", "more of d", "1. e", "f", "2. g"]);
    let expected: [&[&str]; 8] = [&[], &["a"], &["a", "b"], &["a"], &["a", "d"], &[], &["1. e"], &[]];
    assert_eq!(contexts(plan), expected);
}

#[test]
fn plan_items_keep_a_table_whole() {
    let items = plan_items("The first row that matches wins:\n| a | b |\n|---|---|\n| 1 | 2 |\n\nAfter");
    assert_eq!(items.len(), 2);
    assert_eq!(items[0].kind, ItemKind::Table);
    assert_eq!(items[0].text, "| a | b |\n|---|---|\n| 1 | 2 |");
    assert_eq!(items[0].context, ["The first row that matches wins:"]);
    assert_eq!(items[1].context, [""; 0]);
}

#[test]
fn plan_items_keep_a_quote_whole() {
    let items = plan_items("> one\n> - two\n>\n> ```\n> # three\n\n- > four\n  > five");
    assert_eq!(items.len(), 2);
    assert_eq!(items[0].text, "> one\n> - two\n>\n> ```\n> # three");
    assert_eq!(items[1].text, "> four\n> five");
    assert!(items.iter().all(|i| i.kind == ItemKind::Quote));
}

#[test]
fn plan_items_take_a_lead_in_as_context_only() {
    let plan = "**When it is not valid:**\n\n- stop\n  - now\n- warn\n\nOther\n\n- x";
    assert_eq!(texts(plan), ["stop", "now", "warn", "Other", "x"]);
    let lead_in = "**When it is not valid:**";
    let expected: [&[&str]; 5] = [&[lead_in], &[lead_in, "stop"], &[lead_in], &[], &["Other"]];
    assert_eq!(contexts(plan), expected);
}

#[test]
fn plan_items_take_a_label_with_bullets_under_it_as_context_only() {
    let plan = "- **Success criteria:**\n\n  - a\n  - b:\n    1. c\n- d\n1. Order:\n   1. e";
    assert_eq!(texts(plan), ["a", "1. c", "d", "1. e"]);
    let label = "**Success criteria:**";
    let expected: [&[&str]; 4] = [&[label], &[label, "b:"], &[], &["1. Order:"]];
    assert_eq!(contexts(plan), expected);
}

#[test]
fn plan_items_keep_a_label_with_no_bullet_under_it() {
    assert_eq!(texts("- a:\n- **b:**\n\n## Next\n\n- c:"), ["a:", "**b:**", "c:"]);
    // What follows is under the label, and not a bullet.
    assert_eq!(texts("- d:\n\n  text\n- e:\n  -"), ["d:", "text", "e:"]);
}

#[test]
fn plan_items_keep_a_bullet_that_says_more_than_a_label() {
    let plan = "1. Each test has its own repo. One guard per test:\n   - a\n2. Test cases:\n   - b";
    assert_eq!(
        texts(plan),
        ["1. Each test has its own repo. One guard per test:", "a", "b"]
    );
    let items = plan_items(FIXTURE);
    assert!(
        item_at_line(&items, 125)
            .text
            .starts_with("Unit tests in `src/walker.rs`")
    );
}

#[test]
fn plan_items_keep_a_colon_paragraph_that_leads_to_nothing() {
    assert_eq!(texts("One:\n\nTwo:\n\n## Next\n\nThree:"), ["One:", "Two:", "Three:"]);
    // The next bullet is beside the paragraph, not under it.
    assert_eq!(texts("- a\n\n  note:\n- b"), ["a", "note:", "b"]);
}

#[test]
fn plan_items_keep_the_indentation_inside_an_indented_fence() {
    let items = plan_items("1. run\n\n   ```yaml\n   a:\n     b: 1\n   ```\n2. next");
    assert_eq!(items.len(), 3);
    assert_eq!(items[1].kind, ItemKind::Fence);
    assert_eq!(items[1].text, "```yaml\na:\n  b: 1\n```");
    assert_eq!(items[1].context, ["1. run"]);
    assert_eq!(items[2].text, "2. next");
}

#[test]
fn plan_items_read_nothing_inside_a_fence() {
    let plan = "````md\n# not a heading\n\n- not a bullet\n```\n\n````\n\n- ```sh\n  # comment\n  ```\n- after";
    let items = plan_items(plan);
    assert_eq!(items.len(), 3);
    assert_eq!(items[0].text, "````md\n# not a heading\n\n- not a bullet\n```\n\n````");
    assert_eq!(
        (items[1].kind, items[1].text.as_str()),
        (ItemKind::Fence, "```sh\n# comment\n```")
    );
    assert!(items[2].headings.is_empty());
}

#[test]
fn plan_items_run_an_open_fence_to_the_end() {
    assert_eq!(texts("a\n```\n# b\n\n- c"), ["a", "```\n# b\n\n- c"]);
    assert_eq!(texts("```x``` is code\n\n- b"), ["```x``` is code", "b"]);
}

#[test]
fn plan_items_keep_a_heading_with_nothing_under_it() {
    let items = plan_items("# Plan\n\n## Add a flag ##\n\n## Rest\n\n### Port it to C#\n#hashtag");
    let found: Vec<_> = items
        .iter()
        .map(|i| (i.kind, i.text.as_str(), heading_texts(i)))
        .collect();
    assert_eq!(
        found,
        [
            (ItemKind::Heading, "Add a flag", vec!["Plan"]),
            (ItemKind::Paragraph, "#hashtag", vec!["Plan", "Rest", "Port it to C#"]),
        ]
    );
    assert_eq!(items[1].headings.iter().map(|h| h.level).collect::<Vec<_>>(), [1, 2, 3]);
}

#[test]
fn plan_items_read_windows_line_ends_and_tabs() {
    let unix = "# A\n\nx:\n\n- b\n  c\n\n```\nd\n```\n\n| e |\n| f |\n";
    assert_eq!(plan_items(&unix.replace('\n', "\r\n")), plan_items(unix));
    assert_eq!(contexts("- a\n\t- b"), [vec![], vec!["a".to_string()]]);
    assert_eq!(texts("  ```\n\ta\n  ```"), ["```\n  a\n```"]);
}

#[test]
fn plan_items_take_a_one_sentence_goal_as_one_item() {
    let items = plan_items("Add a --version flag.");
    assert_eq!(items.len(), 1);
    assert_eq!((items[0].number, items[0].lines.clone()), (1, 1..=1));
    assert_eq!(items[0].text, "Add a --version flag.");
}

#[test]
fn plan_items_drop_only_lines_without_words() {
    assert_eq!(texts("- a\n---\n* * *\n-\n1.\n- [ ]\n##\n\n- b"), ["a", "b"]);
    assert_eq!(texts("\n  \n"), [""; 0]);
}

#[test]
fn plan_items_get_their_number_in_their_place() {
    let plan = "# Head\n\nText that\nwraps.\n\n- one\n  - two\n1. three\n\nLead-in:\n\n```sh\n- no item\n```\n";
    let numbered = "# Head\n\n[1] Text that\nwraps.\n\n[2] - one\n  [3] - two\n[4] 1. three\n\nLead-in:\n\n[5] ```sh\n- no item\n```";
    assert_eq!(number_items(plan, &plan_items(plan)), numbered);
}

#[test]
fn plan_items_of_the_whitespace_plan_are_all_numbered() {
    let items = plan_items(FIXTURE);
    let numbered = number_items(FIXTURE, &items);
    for item in &items {
        let first_line = item.text.lines().next().unwrap();
        let mark = format!("[{}] ", item.number);
        let line = numbered.lines().nth(item.lines.start() - 1).unwrap().trim_start();
        assert!(line.starts_with(&mark) && line.contains(first_line), "{line}");
    }
    assert!(numbered.contains("] - Never scan or rewrite a file that today's walk skips (subset)\n"));
}

#[test]
fn what_was_observed_is_an_item_of_its_own() {
    let texts = |plan: &str| -> Vec<String> { plan_items(plan).into_iter().map(|i| i.text).collect() };
    assert_eq!(
        texts("- [ ] it sells\n  `Observed on main:` it does not,\n  not one"),
        ["it sells", "`Observed on main:` it does not,\nnot one"]
    );
    assert_eq!(
        texts("- it shows what was\n  observed on main: nothing\n  Observed values: none"),
        ["it shows what was\nobserved on main: nothing\nObserved values: none"],
        "a sentence that goes on"
    );
    let items = plan_items("Observed on main: it does not sell.\n\n- it sells");
    assert_eq!(items[1].context, Vec::<String>::new());
    let items = plan_items("Observed on main:\n\n- it does not sell");
    assert_eq!(items[0].context, ["Observed on main:"]);
}
