# Implementation notes: Every item of the plan gets an owner

## Phase 1: Split the plan into items

### Design decisions

- `plan_items` is public, with `PlanItem`, `ItemKind` and `Heading`: `crates/decomposer/src/lib.rs`. The live test of Phase 5 is an integration test and has to name items by line. A private function without a caller would also fail clippy until Phase 2.
- Two passes: `items.rs:read_blocks` groups lines, `items.rs:plan_items` gives each block its context. Whether a paragraph is a lead-in depends on the block after it.
- An item has `lines`, its place in the plan. Phase 2 needs it to put the number in front of the item in its place, and the tests need it to show that no line is lost.
- `Heading` has its level. The example of the doc leaves out the title of the plan, and only the level tells the title from a section.
- `context` is one list, outermost first: lead-ins, other paragraphs right before the list, and parent bullets. A nested bullet also gets the lead-in of the list that its parent is in.
- `ItemKind` tells tables, quotes and fences apart, because Phase 2 refuses them as criteria. A fence, quote or table right behind a bullet mark has that kind too.
- "Ends in a colon" also holds for `**Success criteria:**`, where the bold marks stand behind the colon.
- "Right before" goes over blank lines. A colon paragraph is a lead-in only when the next block is under it. `- a`, `  note:`, `- b` keeps "note:" as an item, because `- b` stands beside it.
- A block is nested from two columns deeper than the mark. Markdown asks for three under `1.`, people write two.
- A numbered line that does not start at 1 stays with the running text above it, as in Markdown. "in the year / 2026. After that" is one paragraph.
- A line with four or more columns before `#` is not a heading, so a comment in indented code is not swallowed.

### Deviations

- A horizontal rule and a mark with nothing behind it (`-`, `1.`, `##`) are neither item nor context. The doc does not mention them. They have no words that could get lost.
- Line breaks inside an item are kept. The doc says "word for word" and, for criteria, "on one line each", so Phase 3 has to join the lines of a criterion.

### Tradeoffs

- A setext heading (a title with `===` or `---` below) is read as a paragraph vs as a heading: the title becomes an item, and nothing is lost. No plan in this repo has one.
- The text under a fence that is not indented, between two numbered entries, starts a new list vs continues the old one: as in Markdown. Only the lead-in is missing there, no words.
- One test tries every plan of five lines from ten kinds of lines (100,000) vs more hand-written cases: it checks the promise "no line is lost" itself. The 17 tests run in under a second.

### Open questions

None. The saved plan has 117 items with these rules, the same number as in the doc. The first item of a phase has "**Model:** opus" as context, because that paragraph stands right before the list. That is what the rule says.

### Tests proven to fail

```bite
[
  {
    "break": "a heading with nothing under it is dropped",
    "file": "crates/decomposer/src/items.rs",
    "old": "            if is_empty {",
    "new": "            if is_empty && level > 6 {",
    "run": "cargo test -p decomposer --lib plan_items",
    "tests": ["plan_items_keep_a_heading_with_nothing_under_it"]
  },
  {
    "break": "a lead-in is not recognised",
    "file": "crates/decomposer/src/items.rs",
    "old": ".ends_with(':')",
    "new": ".ends_with(';')",
    "run": "cargo test -p decomposer --lib plan_items",
    "tests": [
      "plan_items_take_a_lead_in_as_context_only",
      "plan_items_of_the_whitespace_plan_keep_their_lead_in",
      "plan_items_keep_a_table_whole"
    ]
  },
  {
    "break": "a paragraph leads to a bullet that stands beside it",
    "file": "crates/decomposer/src/items.rs",
    "old": "lists.last().is_none_or(|l| l.holds(n.indent))",
    "new": "lists.last().is_none_or(|l| l.holds(n.indent + 99))",
    "run": "cargo test -p decomposer --lib plan_items",
    "tests": [
      "plan_items_keep_a_colon_paragraph_that_leads_to_nothing",
      "plan_items_lose_no_line_of_any_short_plan"
    ]
  },
  {
    "break": "a fence is not recognised",
    "file": "crates/decomposer/src/items.rs",
    "old": "length >= 3 && !is_inline",
    "new": "length >= 9 && !is_inline",
    "run": "cargo test -p decomposer --lib plan_items",
    "tests": [
      "plan_items_read_nothing_inside_a_fence",
      "plan_items_run_an_open_fence_to_the_end",
      "plan_items_keep_the_indentation_inside_an_indented_fence"
    ]
  },
  {
    "break": "a further line loses all of its indentation",
    "file": "crates/decomposer/src/items.rs",
    "old": "if indent <= columns {",
    "new": "if indent <= columns + 99 {",
    "run": "cargo test -p decomposer --lib plan_items",
    "tests": [
      "plan_items_keep_the_indentation_inside_an_indented_fence",
      "plan_items_read_windows_line_ends_and_tabs"
    ]
  },
  {
    "break": "a wrapped line that begins with a number is an entry",
    "file": "crates/decomposer/src/items.rs",
    "old": "        number != 1\n",
    "new": "        number > 9999\n",
    "run": "cargo test -p decomposer --lib plan_items",
    "tests": ["plan_items_keep_a_wrapped_line_with_its_item"]
  },
  {
    "break": "a quote is not recognised",
    "file": "crates/decomposer/src/items.rs",
    "old": "content.starts_with('>')",
    "new": "content.starts_with('}')",
    "run": "cargo test -p decomposer --lib plan_items",
    "tests": [
      "plan_items_keep_a_quote_whole",
      "plan_items_of_the_whitespace_plan_have_their_place"
    ]
  },
  {
    "break": "an item does not cover its further lines",
    "file": "crates/decomposer/src/items.rs",
    "old": "self.last_line = line_number;",
    "new": "self.last_line = line_number.min(self.last_line);",
    "run": "cargo test -p decomposer --lib plan_items",
    "tests": [
      "plan_items_lose_no_line_of_the_whitespace_plan",
      "plan_items_lose_no_line_of_any_short_plan"
    ]
  },
  {
    "break": "items count from 0",
    "file": "crates/decomposer/src/items.rs",
    "old": "number: items.len() + 1,",
    "new": "number: items.len(),",
    "run": "cargo test -p decomposer --lib plan_items",
    "tests": [
      "plan_items_take_a_one_sentence_goal_as_one_item",
      "plan_items_of_the_whitespace_plan_have_their_place"
    ]
  },
  {
    "break": "a bullet nested by two columns is a sibling",
    "file": "crates/decomposer/src/items.rs",
    "old": "NESTED_INDENT: usize = 2",
    "new": "NESTED_INDENT: usize = 3",
    "run": "cargo test -p decomposer --lib plan_items",
    "tests": ["plan_items_give_a_nested_bullet_its_parents"]
  },
  {
    "break": "a horizontal rule is an item",
    "file": "crates/decomposer/src/items.rs",
    "old": "rest.len() >= 2 &&",
    "new": "rest.len() >= 9 &&",
    "run": "cargo test -p decomposer --lib plan_items",
    "tests": ["plan_items_drop_only_lines_without_words"]
  }
]
```

## Phase 2: Ask for owners and check them

### Design decisions

- The check is a new module: `crates/decomposer/src/owners.rs:assign_items`. It returns `Owners`: per child the requirements (number to part) and criteria, and the background (number to reason). Phase 3 copies from it in `parse_and_validate`, and Phase 4 returns `background` from there.
- One error, `DecomposerError::PlanItems`, names every fault of the reply at once. With a variant per reason the first fault would hide the others, and there is only one more try.
- The numbers in the error are in the notation of the reply (`2-4, 9`), so 300 numbers that all stand alone still fit into the 2,048 bytes.
- An item quoted in the error is cut at 100 characters, and quoting stops at `RETRY_ERROR_MAX_BYTES`. The same text goes to the log now and to `Plan.stalled_reason` in Phase 4.
- `items.rs:number_items` puts the number in front of the whole line, behind its indentation: `[23] - Never scan ...`. One rule for bullets, entries, tables, quotes and fences.
- An item that a Work names twice with different parts keeps both, joined with "; ". The same holds for two reasons.
- A Work that owns an item as a criterion says no part, because `plan_criteria` has no place for one. Another Work that owns it as a requirement has to.
- A range that ends outside the list counts for the part inside. The error then names the entry once, and not its valid items as missing too.
- `RETIRED_PROMPTS` holds pairs, the old file and its replacement, and the daemon warns once per file: `crates/context/src/loader.rs:retired_prompts`.
- The two copies of the attempt in `decompose` are one loop now. The last reply would have had to go into both.

### Deviations

- A goal with one item gets no number in the prompt. The doc says that every item is numbered, and also that a goal with one item skips the check. A number would ask the model for an answer that nothing reads, and a Work whose only criterion is that item would be rejected for having none.
- A Work whose only criteria are plan criteria gets their text as criteria, on one line each and without number and headings. Copying is Phase 3, but a Work without any criterion can never start. Phase 3 replaces this fallback in `parse_and_validate`.
- `rules.pmt` does not tell the model yet that loopr copies the items into the brief, because it does not until Phase 3.
- Rules 1 and 4 of `rules.pmt` changed as well: rule 1 is now about the criteria that the model writes itself, and rule 4 lets plan criteria count.

### Tradeoffs

- The items are checked after titles, files and dependencies vs together with them: the existing checks stop at the first fault, as before. A reply with a blank file list and a missing item shows the second fault only on the retry.
- The whole last reply in the retry prompt vs a cut one: a cut reply cannot be repaired. The output limit of the call bounds it.

### Open questions

- A sole owner that names a part ("the unit tests") says that the rest of the item is built by nobody. The doc does not list this as a reason for rejection, so it is accepted. Operator step 1 can show whether it happens.

### Tests proven to fail

```bite
[
  {
    "break": "numbers with spaces around them cannot be read",
    "file": "crates/decomposer/src/owners.rs",
    "old": "last.trim().parse()",
    "new": "last.parse()",
    "run": "cargo test -p decomposer --lib plan_items",
    "tests": [
      "plan_items_with_an_owner_each_are_accepted"
    ]
  },
  {
    "break": "an item can be requirement and criterion of one Work",
    "file": "crates/decomposer/src/owners.rs",
    "old": "if owned.criteria.contains(&number) {",
    "new": "if number == 0 {",
    "run": "cargo test -p decomposer --lib plan_items",
    "tests": [
      "plan_items_listed_twice_by_a_work_are_one_criterion_or_one_requirement"
    ]
  },
  {
    "break": "no item is ever missing",
    "file": "crates/decomposer/src/owners.rs",
    "old": "!is_owned(n) && !is_background(n)",
    "new": "n == 0",
    "run": "cargo test -p decomposer --lib plan_items",
    "tests": [
      "plan_items_without_an_owner_are_rejected",
      "plan_items_left_out_twice_stop_the_decomposition",
      "plan_items_left_out_are_repaired_from_the_last_reply"
    ]
  },
  {
    "break": "an item can have a Work and be background",
    "file": "crates/decomposer/src/owners.rs",
    "old": "numbers_of(&|n| is_owned(n) && is_background(n))",
    "new": "numbers_of(&|n| n == 0)",
    "run": "cargo test -p decomposer --lib plan_items",
    "tests": [
      "plan_items_of_a_work_and_the_background_are_rejected"
    ]
  },
  {
    "break": "a range that begins inside the list may end outside",
    "file": "crates/decomposer/src/owners.rs",
    "old": "if first == 0 || last > self.item_count {",
    "new": "if first > self.item_count {",
    "run": "cargo test -p decomposer --lib plan_items",
    "tests": [
      "plan_items_outside_the_list_are_rejected"
    ]
  },
  {
    "break": "a range from high to low is read as empty",
    "file": "crates/decomposer/src/owners.rs",
    "old": "(first <= last).then_some(first..=last)",
    "new": "Some(first..=last)",
    "run": "cargo test -p decomposer --lib plan_items",
    "tests": [
      "plan_items_in_an_unreadable_range_are_rejected"
    ]
  },
  {
    "break": "a blank reason or part counts",
    "file": "crates/decomposer/src/owners.rs",
    "old": "Some(text.trim()).filter(|t| !t.is_empty())",
    "new": "Some(text.trim())",
    "run": "cargo test -p decomposer --lib plan_items",
    "tests": [
      "plan_items_in_the_background_without_a_reason_are_rejected",
      "plan_items_with_several_owners_and_no_part_are_rejected"
    ]
  },
  {
    "break": "a table can be a criterion",
    "file": "crates/decomposer/src/owners.rs",
    "old": "ItemKind::Fence | ItemKind::Table | ItemKind::Quote",
    "new": "ItemKind::Fence | ItemKind::Quote",
    "run": "cargo test -p decomposer --lib plan_items",
    "tests": [
      "plan_items_that_are_blocks_are_rejected_as_criteria"
    ]
  },
  {
    "break": "everything can be background",
    "file": "crates/decomposer/src/owners.rs",
    "old": "if !items.iter().any(|i| is_owned(i.number)) {",
    "new": "if items.is_empty() {",
    "run": "cargo test -p decomposer --lib plan_items",
    "tests": [
      "plan_items_that_are_all_background_are_rejected"
    ]
  },
  {
    "break": "a quote that does not fit is added",
    "file": "crates/decomposer/src/owners.rs",
    "old": "message.len() + quote.len() > RETRY_ERROR_MAX_BYTES",
    "new": "message.len() > RETRY_ERROR_MAX_BYTES",
    "run": "cargo test -p decomposer --lib plan_items",
    "tests": [
      "plan_items_with_long_text_are_quoted_as_far_as_they_fit"
    ]
  },
  {
    "break": "the error in the prompt is cut in the middle of the numbers",
    "file": "crates/decomposer/src/prompt.rs",
    "old": "RETRY_ERROR_MAX_BYTES: usize = 2048",
    "new": "RETRY_ERROR_MAX_BYTES: usize = 1024",
    "run": "cargo test -p decomposer --lib plan_items",
    "tests": [
      "plan_items_missing_by_the_hundred_are_all_named_in_the_retry"
    ]
  },
  {
    "break": "the retry does not show the rejected reply",
    "file": "crates/decomposer/src/decompose.rs",
    "old": "failure.outcome, Some(tool_call.input))",
    "new": "failure.outcome, None)",
    "run": "cargo test -p decomposer --lib plan_items",
    "tests": [
      "plan_items_left_out_are_repaired_from_the_last_reply"
    ]
  },
  {
    "break": "the retry after an API error shows a reply",
    "file": "crates/decomposer/src/decompose.rs",
    "old": "\"llm_failed\", None)",
    "new": "\"llm_failed\", Some(serde_json::Value::Null))",
    "run": "cargo test -p decomposer --lib plan_items",
    "tests": [
      "plan_items_are_asked_for_again_after_an_api_error"
    ]
  },
  {
    "break": "the text of another item becomes the criterion",
    "file": "crates/decomposer/src/decompose.rs",
    "old": "items[n - 1].text",
    "new": "items[n - 2].text",
    "run": "cargo test -p decomposer --lib plan_items",
    "tests": [
      "plan_items_can_be_the_only_criteria_of_a_work"
    ]
  },
  {
    "break": "the model sees the plan without numbers",
    "file": "crates/decomposer/src/decompose.rs",
    "old": "number_items(&plan.goal, &items)",
    "new": "number_items(&plan.goal, &[])",
    "run": "cargo test -p decomposer --lib plan_items",
    "tests": [
      "plan_items_reach_the_model_with_their_numbers"
    ]
  },
  {
    "break": "a single item gets a number",
    "file": "crates/decomposer/src/decompose.rs",
    "old": "items.len() > 1",
    "new": "!items.is_empty()",
    "run": "cargo test -p decomposer --lib plan_items",
    "tests": [
      "plan_items_are_not_asked_for_when_there_is_one"
    ]
  },
  {
    "break": "the old name of the prompt is read",
    "file": "crates/decomposer/src/prompt.rs",
    "old": "loader.render(\"decompose/work/rules.pmt\"",
    "new": "loader.render(\"decompose/work/system.pmt\"",
    "run": "cargo test -p decomposer --lib plan_items",
    "tests": [
      "plan_items_are_asked_for_despite_an_old_copy_of_the_prompts"
    ]
  },
  {
    "break": "the number is one line too late",
    "file": "crates/decomposer/src/items.rs",
    "old": "*i.lines.start() == index + 1",
    "new": "*i.lines.start() == index",
    "run": "cargo test -p decomposer --lib plan_items",
    "tests": [
      "plan_items_get_their_number_in_their_place",
      "plan_items_of_the_whitespace_plan_are_all_numbered"
    ]
  },
  {
    "break": "the last reply is cut like the error",
    "file": "crates/decomposer/src/prompt.rs",
    "old": ".map(ToString::to_string)",
    "new": ".map(|r| truncate_retry_error(&r.to_string()))",
    "run": "cargo test -p decomposer --lib user_message",
    "tests": [
      "user_message_shows_the_whole_last_reply_before_its_error"
    ]
  },
  {
    "break": "the rule about whole-repo commands is gone",
    "file": "crates/context/prompts/decompose/work/rules.pmt",
    "old": "- A command over the whole repo goes to every Work whose own files can make it fail.\n",
    "new": "",
    "run": "cargo test -p decomposer --lib system_prompt",
    "tests": [
      "system_prompt_says_who_owns_an_item"
    ]
  },
  {
    "break": "the schema does not require a reason",
    "file": "crates/decomposer/src/tool.rs",
    "old": "\"required\": [\"items\", \"reason\"]",
    "new": "\"required\": [\"items\"]",
    "run": "cargo test -p decomposer --lib tool::",
    "tests": [
      "schema_asks_for_the_owner_of_every_plan_item"
    ]
  },
  {
    "break": "a reply has to name plan criteria",
    "file": "crates/decomposer/src/tool.rs",
    "old": "    #[serde(default)]\n    pub plan_criteria",
    "new": "    pub plan_criteria",
    "run": "cargo test -p decomposer --lib tool::",
    "tests": [
      "reply_without_the_plan_items_still_parses"
    ]
  },
  {
    "break": "the workspace tree is not in the prompt",
    "file": "crates/context/prompts/decompose/work/rules.pmt",
    "old": "{{tree}}",
    "new": "(see the repo)",
    "run": "cargo test -p context --lib loader",
    "tests": [
      "baked_only_renders_decompose_work_rules_with_tree"
    ]
  },
  {
    "break": "a retired prompt points to a file that does not exist",
    "file": "crates/context/src/loader.rs",
    "old": "Some(\"decompose/work/plan.pmt\")",
    "new": "Some(\"decompose/work/goal.pmt\")",
    "run": "cargo test -p context --lib loader",
    "tests": [
      "retired_prompt_is_reported_and_not_read"
    ]
  },
  {
    "break": "the warning does not name the new file",
    "file": "crates/loopr/src/daemon.rs",
    "old": "replaced_by = retired.replaced_by.unwrap_or(\"nothing\")",
    "new": "replaced_by = \"nothing\"",
    "run": "cargo test -p loopr --test daemon old_prompt_files",
    "tests": [
      "old_prompt_files_are_named_in_a_warning_at_daemon_start"
    ]
  },
  {
    "break": "several owners need no part",
    "file": "crates/decomposer/src/owners.rs",
    "old": ".count() > 1)",
    "new": ".count() > 99)",
    "run": "cargo test -p decomposer --lib plan_items",
    "tests": [
      "plan_items_with_several_owners_and_no_part_are_rejected"
    ]
  }
]
```

## Phase 3: Copy the items and make them binding

### Design decisions

- An item with one owner shows no part, even when that owner named one: `crates/decomposer/src/copy.rs:copy_into_brief`. This answers the open question of Phase 2. The whole item is that Work's job, and "This Work's part" would tell it to leave the rest to nobody. The part is printed only when several Works own the item, and `rules.pmt` says so to the decomposer.
- The items stand in an outline. An entry goes under its lead-in or parent bullet, one level deeper. When the Work does not own that parent, or it is a lead-in, it is printed once as `(context) ...`, without a number. The example of the doc has no item with context, and "Each item keeps its context" asks for it.
- The rule in both prompts has one sentence that the rule text of the doc does not have: "A line marked `(context)` only explains the items under it: it is not a requirement of this Work." Without it, an agent could take a parent bullet of another Work for its own job.
- In a criterion, the context follows the headings in the brackets: `[8] ... (Design > When git fails:)`. "exit 1" alone says nothing.
- Tables, quotes and fences begin on the line behind their number, so that they keep their shape.
- A Work that owns an item as a criterion counts as an owner in "Also given to".
- The title of the plan is left out only when it is the one heading of level 1 above every item. A plan with `# Goals` and `# Non-Goals` keeps both, because "the headings say which is which".
- The sentence in front of the new rule stays: "This applies when the user message has a Brief section." A Work from before the brief existed has none.
- The section name "From the Plan" is not in the decomposer's `rules.pmt`, because the acceptance criterion says which files `rg -l` prints. It says instead that loopr copies the items to the end of the brief and the criteria, that the model need not repeat them, and that an item wins over its text.
- `crates/loopr/tests/common/harness.rs:spawn_test_daemon_on` takes a prepared target, because the daemon reads its prompts once, at start.

### Deviations

- Of two criteria in the same words, the numbered copy stays and the one of the model goes. The doc can be read the other way round. The number would be lost then, and the doc wants each item to be traceable in the criteria.

### Tradeoffs

- One new module for the copies vs more code in `decompose.rs`: that file already has all the checks, and the format can be tested without a scripted model.
- `(context)` as a mark vs a second section for lead-ins: the item and what it depends on stay next to each other.
- The `plan_text` test stops when both reviewers have their prompt vs merging both Works: `brief.rs` covers the way to a merge.

### Open questions

None.

### Tests proven to fail

```bite
[
  {
    "break": "an item loses its number in the brief",
    "file": "crates/decomposer/src/copy.rs",
    "old": "format!(\"[{number}]{gap}{}\", item.text)",
    "new": "format!(\"{gap}{}\", item.text)",
    "run": "cargo test -p decomposer --lib plan_items",
    "tests": [
      "plan_items_are_copied_into_the_brief_under_their_headings",
      "plan_items_are_copied_into_the_work_of_their_owner"
    ]
  },
  {
    "break": "the context of an item is not shown",
    "file": "crates/decomposer/src/copy.rs",
    "old": "for text in &item.context[shown..] {",
    "new": "for text in &item.context[item.context.len()..] {",
    "run": "cargo test -p decomposer --lib plan_items",
    "tests": [
      "plan_items_keep_a_parent_bullet_that_another_work_owns",
      "plan_items_are_copied_into_the_brief_under_their_headings"
    ]
  },
  {
    "break": "the other owners are not named",
    "file": "crates/decomposer/src/copy.rs",
    "old": "others.join(\", \")",
    "new": "others.len()",
    "run": "cargo test -p decomposer --lib plan_items",
    "tests": ["plan_items_with_several_owners_show_each_its_part_and_the_others"]
  },
  {
    "break": "a sole owner is told to build only a part",
    "file": "crates/decomposer/src/copy.rs",
    "old": "filter(|_| !others.is_empty())",
    "new": "filter(|_| others.len() < 99)",
    "run": "cargo test -p decomposer --lib plan_items",
    "tests": ["plan_items_with_one_owner_show_no_part"]
  },
  {
    "break": "a criterion loses its number",
    "file": "crates/decomposer/src/copy.rs",
    "old": "format!(\"[{}] {}{place}\", item.number, one_line(&item.text))",
    "new": "format!(\"{}{place}\", one_line(&item.text))",
    "run": "cargo test -p decomposer --lib plan_items",
    "tests": [
      "plan_items_are_copied_into_the_criteria_on_one_line_each",
      "plan_items_can_be_the_only_criteria_of_a_work"
    ]
  },
  {
    "break": "a criterion in the words of the model is there twice",
    "file": "crates/decomposer/src/copy.rs",
    "old": "one_line(&item.text) != one_line(text)",
    "new": "item.number > 0 || text.is_empty()",
    "run": "cargo test -p decomposer --lib plan_items",
    "tests": ["plan_items_in_the_words_of_the_model_are_one_criterion"]
  },
  {
    "break": "every heading of level 1 is taken for the title",
    "file": "crates/decomposer/src/copy.rs",
    "old": "items.iter().all(|i|",
    "new": "items.iter().any(|i|",
    "run": "cargo test -p decomposer --lib plan_items",
    "tests": ["plan_items_keep_a_heading_of_level_1_that_is_a_section"]
  },
  {
    "break": "the brief is the model's text alone",
    "file": "crates/decomposer/src/decompose.rs",
    "old": "Some(copy_into_brief(index, &response.children, &owners.works, items))",
    "new": "Some(copy_into_brief(index, &response.children, &owners.works, items)).map(|_| child.content.clone())",
    "run": "cargo test -p loopr --test plan_text",
    "tests": ["plan_text_reaches_both_agents_word_for_word"]
  },
  {
    "break": "the rules of the two agents differ",
    "file": "crates/context/prompts/agents/reviewer/rules.pmt",
    "old": "Where the two conflict, \"From the Plan\" wins.",
    "new": "Where the two conflict, the decomposer wins.",
    "run": "cargo test -p context --lib system_prompt",
    "tests": ["both_system_prompts_carry_the_same_binding_rule"]
  },
  {
    "break": "the implementer is not told what (context) marks",
    "file": "crates/context/prompts/agents/implementer/rules.pmt",
    "old": "A line marked `(context)` only explains the items under it: it is not a requirement of this Work.",
    "new": "",
    "run": "cargo test -p context --lib system_prompt",
    "tests": [
      "both_system_prompts_carry_the_same_binding_rule",
      "system_prompt_carries_the_binding_rule_word_for_word"
    ]
  },
  {
    "break": "the reviewer is told something else about (context)",
    "file": "crates/context/prompts/agents/reviewer/rules.pmt",
    "old": "it is not a requirement of this Work.",
    "new": "it is a requirement of this Work.",
    "run": "cargo test -p context --lib system_prompt",
    "tests": ["both_system_prompts_carry_the_same_binding_rule"]
  },
  {
    "break": "an old copy of the reviewer's prompt is not reported",
    "file": "crates/context/src/loader.rs",
    "old": "(\"agents/reviewer/system.pmt\", Some(\"agents/reviewer/rules.pmt\"))",
    "new": "(\"agents/reviewer/older.pmt\", Some(\"agents/reviewer/rules.pmt\"))",
    "run": "cargo test -p loopr --test daemon old_prompt_files",
    "tests": ["old_prompt_files_are_named_in_a_warning_at_daemon_start"]
  }
]
```

## Phase 4: Show the background and the reason of a stall

### Design decisions

- `Plan.background` is an `Option<Vec<BackgroundItem>>`: `crates/domain/src/plan.rs`. `None` is "not recorded" and an empty list is "none". `show` prints `null` and `[]`, and `summary.md` prints both in words.
- `Plan::stall` is the one way to stall with a reason, and `Plan::enter` clears it when the Plan is active: `crates/domain/src/plan.rs`. So every way back to `Active` clears it, without a line at each caller. A second stall keeps the first reason. An abandoned Plan keeps its reason too.
- Each reason says who stalled the Plan: "the decomposition failed: ...", "the Works could not be saved: ...", "the Director stopped: ...", "the operator stalled it with `loopr plan override`".
- `crates/loopr/src/transport/handler.rs:save_background` reads the Plan, and writes the background only when it is active. When another write came in between, it reads again. So the operator can abandon the Plan up to the write of the background, and no Work is saved.
- The Director now writes through `SummaryFanout`, which implements `DirectorStore`: `crates/loopr/src/daemon/summary_fanout.rs`. Before, it wrote straight to the store, so `summary.md` still said "Active" after it had stalled the Plan. Its stalls now send the `plan.stalled` event as well.
- Reviving a Plan without Works empties its background: `handler.rs:handle_plan_override`. The list belongs to a decomposition whose Works were never saved. If the write of the new list failed, the old one would pass for it.
- The headings of a background item leave out the title of the plan, as in the brief.
- The summary quotes the text of an item, so that a table keeps its shape and a `#` line does not become a heading of the summary. A stalled Plan without a reason, from before this phase, shows "Not recorded.".

### Deviations

- `decompose` returns a struct `Decomposition { works, background }`, and not a pair: the two are read by name in two crates.
- A Plan that cannot be read again after the decomposition stalls, with that reason. The doc has only the case that it is no longer active.

### Tradeoffs

- `Plan::stall` beside `transition` vs a store that refuses a stall without a reason: several tests and fixtures stall a Plan by `transition`, and an old row has no reason either. The summary shows such a Plan as "Not recorded.".
- The order of the two writes is shown by a test in which the Works cannot be saved and the background is there. A crash between them is not simulated.

### Found while reading: the Director can miss the shutdown in production

Yes, it can, with the default intervals of 5 and 15 seconds too.

- `crates/loopr/src/daemon.rs:spawn_signal_watcher` and `crates/loopr/src/daemon/handle.rs:DaemonHandle::shutdown` call `notify_waiters`, which wakes only who is waiting at that moment and stores nothing.
- `crates/agents/src/director.rs:run_director_inner` waits for it only while it sleeps between two iterations. When the signal comes during an iteration, for example during a model call, it is lost. `run_director` has the same gap around its restart backoff. Neither reads the `shutting_down` flag.
- The Director then goes on: it sleeps its 5 or 15 seconds, iterates again, and can make more paid calls. Its orders do nothing, because the tasks of `DaemonSpawner` stop at `shutting_down`.
- It does not reach 10,000 iterations. `crates/loopr/src/daemon.rs:drain_pool` aborts it `DIRECTOR_DRAIN_TIMEOUT_SECS` (30 s) after the drain of the Directors begins. The drains of the Plans, implementers and reviewers come before that, and it runs on during them.
- So a stop can take up to 30 seconds longer, with some wasted calls. The comment at `drain_director_tasks` promises milliseconds, which holds only when the Director sleeps.
- `crates/loopr/src/transport/server.rs:accept_loop` has the fix for the same gap: it checks the flag at the top of its loop. Not fixed here, as ordered.

### Open questions

- Stalling or abandoning a Plan does not stop its Director: `iterate` never reads the status of the Plan. After `--to stalled` and `--to active`, two Directors can run for one Plan. This is older than this phase. Fix it on its own?
- `--to stalled` and `--to active` during a decomposition start a second one, and then both can save their Works, because the Plan is active for both. Also older than this phase.

### Tests proven to fail

```bite
[
  {
    "break": "the reason stays when the Plan is active again",
    "file": "crates/domain/src/plan.rs",
    "old": "if target == PlanStatus::Active {",
    "new": "if target == PlanStatus::Pending {",
    "run": "cargo test -p domain --test plan",
    "tests": [
      "plan_loses_its_stalled_reason_only_when_it_is_active_again"
    ]
  },
  {
    "break": "a second stall replaces the reason",
    "file": "crates/domain/src/plan.rs",
    "old": "if result != Transition::Unchanged {\n            self.stalled_reason",
    "new": "if result != Transition::Override {\n            self.stalled_reason",
    "run": "cargo test -p domain --test plan",
    "tests": [
      "plan_stall_keeps_the_first_reason"
    ]
  },
  {
    "break": "a refused stall leaves its reason",
    "file": "crates/domain/src/plan.rs",
    "old": "let result = self.transition(PlanStatus::Stalled, role)?;",
    "new": "self.stalled_reason = Some(reason.clone());\n        let result = self.transition(PlanStatus::Stalled, role)?;",
    "run": "cargo test -p domain --test plan",
    "tests": [
      "plan_stall_that_is_refused_leaves_no_reason"
    ]
  },
  {
    "break": "a row has to have the reason",
    "file": "crates/domain/src/plan.rs",
    "old": "#[serde(default)]\n    pub stalled_reason",
    "new": "#[serde(deserialize_with = \"Deserialize::deserialize\")]\n    pub stalled_reason",
    "run": "cargo test -p domain --test plan",
    "tests": [
      "plan_row_without_background_and_reason_loads"
    ]
  },
  {
    "break": "the store cannot read an old row",
    "file": "crates/domain/src/plan.rs",
    "old": "#[serde(default)]\n    pub stalled_reason",
    "new": "#[serde(deserialize_with = \"Deserialize::deserialize\")]\n    pub stalled_reason",
    "run": "cargo test -p store --test plans",
    "tests": [
      "an_old_row_without_background_and_stalled_reason_loads"
    ]
  },
  {
    "break": "the background is not written",
    "file": "crates/domain/src/plan.rs",
    "old": "#[serde(default)]\n    pub background",
    "new": "#[serde(default, skip_serializing)]\n    pub background",
    "run": "cargo test -p store --test plans",
    "tests": [
      "background_and_stalled_reason_survive_a_reopened_store"
    ]
  },
  {
    "break": "the decomposer keeps the background to itself",
    "file": "crates/decomposer/src/decompose.rs",
    "old": "background: background.collect(),",
    "new": "background: background.take(0).collect(),",
    "run": "cargo test -p decomposer --lib plan_items",
    "tests": [
      "plan_items_that_nobody_owns_are_returned_with_place_and_reason"
    ]
  },
  {
    "break": "a goal with one item is its own background",
    "file": "crates/decomposer/src/decompose.rs",
    "old": "background: background.collect(),",
    "new": "background: background\n            .chain(items.is_empty().then(|| BackgroundItem {\n                number: 1,\n                text: plan.goal.clone(),\n                headings: Vec::new(),\n                reason: String::new(),\n            }))\n            .collect(),",
    "run": "cargo test -p decomposer --lib plan_items",
    "tests": [
      "plan_items_leave_no_background_when_there_is_one"
    ]
  },
  {
    "break": "the summary shows \"not recorded\" as none",
    "file": "crates/loopr/src/summary/plan.rs",
    "old": "None => s.push_str(\"Not recorded.\\n\"),",
    "new": "None => s.push_str(\"None. Every item of the plan has a Work.\\n\"),",
    "run": "cargo test -p loopr --lib summary::plan",
    "tests": [
      "render_plan_tells_no_background_from_one_that_is_not_recorded"
    ]
  },
  {
    "break": "the text of a background item is not quoted",
    "file": "crates/loopr/src/summary/plan.rs",
    "old": "\"  > {line}\"",
    "new": "\"  {line}\"",
    "run": "cargo test -p loopr --lib summary::plan",
    "tests": [
      "render_plan_lists_the_background_with_place_and_reason"
    ]
  },
  {
    "break": "a stall without a reason is not mentioned",
    "file": "crates/loopr/src/summary/plan.rs",
    "old": "(None, PlanStatus::Stalled) => Some(\"Not recorded.\"),",
    "new": "(None, PlanStatus::Stalled) => None,",
    "run": "cargo test -p loopr --lib summary::plan",
    "tests": [
      "render_plan_says_why_it_stalled"
    ]
  },
  {
    "break": "the background is dropped before the write",
    "file": "crates/loopr/src/transport/handler.rs",
    "old": "plan.background = Some(background.clone());",
    "new": "plan.background = Some(background.clone()).filter(|_| false);",
    "run": "cargo test -p loopr --lib background",
    "tests": [
      "the_background_is_saved_with_the_works",
      "works_that_cannot_be_saved_stall_a_plan_that_has_its_background"
    ]
  },
  {
    "break": "an abandoned Plan still gets its background",
    "file": "crates/loopr/src/transport/handler.rs",
    "old": "if current.status != domain::PlanStatus::Active {",
    "new": "if current.status == domain::PlanStatus::Draft {",
    "run": "cargo test -p loopr --lib background",
    "tests": [
      "a_plan_abandoned_during_the_decomposition_gets_nothing"
    ]
  },
  {
    "break": "an abandoned Plan still gets its Works",
    "file": "crates/loopr/src/transport/handler.rs",
    "old": "Ok(current) if current.status == domain::PlanStatus::Active => plan = current,",
    "new": "Ok(current) if current.status != domain::PlanStatus::Draft => plan = current,",
    "run": "cargo test -p loopr --lib background",
    "tests": [
      "a_plan_abandoned_during_the_decomposition_gets_nothing"
    ]
  },
  {
    "break": "a background that cannot be saved stops the Plan",
    "file": "crates/loopr/src/transport/handler.rs",
    "old": "the Plan goes on without it\");\n                return Ok(current);",
    "new": "the Plan goes on without it\");\n                return Err(StoreError::Closed);",
    "run": "cargo test -p loopr --lib background",
    "tests": [
      "a_plan_whose_background_cannot_be_saved_still_starts"
    ]
  },
  {
    "break": "the trace does not have the background",
    "file": "crates/loopr/src/transport/handler.rs",
    "old": "stage.output(\"background\", &background);",
    "new": "stage.output(\"other\", &background);",
    "run": "cargo test -p loopr --lib background",
    "tests": [
      "a_plan_whose_background_cannot_be_saved_still_starts"
    ]
  },
  {
    "break": "a revived Plan shows the background of the lost decomposition",
    "file": "crates/loopr/src/transport/handler.rs",
    "old": "        plan.background = None;",
    "new": "        plan.background = plan.background.take();",
    "run": "cargo test -p loopr --lib background",
    "tests": [
      "works_that_cannot_be_saved_stall_a_plan_that_has_its_background"
    ]
  },
  {
    "break": "a stall by the operator has no reason",
    "file": "crates/loopr/src/transport/handler.rs",
    "old": "let persisted = if target_status == domain::PlanStatus::Stalled {",
    "new": "let persisted = if target_status == domain::PlanStatus::Draft {",
    "run": "cargo test -p loopr --lib background",
    "tests": [
      "a_stall_by_the_operator_has_a_reason_until_the_plan_is_active_again"
    ]
  },
  {
    "break": "the operator's stall replaces an earlier reason",
    "file": "crates/domain/src/plan.rs",
    "old": "if result != Transition::Unchanged {\n            self.stalled_reason",
    "new": "if result != Transition::Override {\n            self.stalled_reason",
    "run": "cargo test -p loopr --lib background",
    "tests": [
      "an_operator_stall_does_not_replace_the_reason_of_an_earlier_one"
    ]
  },
  {
    "break": "a failed decomposition leaves no error",
    "file": "crates/loopr/src/transport/handler.rs",
    "old": "format!(\"the decomposition failed: {e}\")",
    "new": "\"the decomposition failed\".to_string()",
    "run": "cargo test -p loopr --test plan_background",
    "tests": [
      "the_operator_reads_why_a_plan_stalled_and_what_is_background"
    ]
  },
  {
    "break": "the Director's stall does not reach the summary",
    "file": "crates/loopr/src/transport/handler.rs",
    "old": "store: Arc::clone(&ctx.summary_fanout),",
    "new": "store: Arc::clone(&ctx.store),",
    "run": "cargo test -p loopr --test plan_background",
    "tests": [
      "the_operator_reads_why_a_plan_stalled_and_what_is_background"
    ]
  },
  {
    "break": "the Director leaves no reason",
    "file": "crates/agents/src/director.rs",
    "old": "format!(\"the Director stopped: {reason}\")",
    "new": "String::new()",
    "run": "cargo test -p agents --lib run_director_need_help",
    "tests": [
      "run_director_need_help_exits_immediately"
    ]
  },
  {
    "break": "plan create does not name the show command",
    "file": "crates/loopr/src/lib.rs",
    "old": "`loopr show {}` lists",
    "new": "`loopr plans {}` lists",
    "run": "cargo test -p loopr --test smoke plan_on_tempdir_creates_and_prints_plan",
    "tests": [
      "plan_on_tempdir_creates_and_prints_plan"
    ]
  }
]
```

## Phase 5: The live tests

### Design decisions

- The judges are in `crates/decomposer/judge/owners.rs` and `crates/agents/judge/symlink.rs`, not in `tests/`: `plan-bite` breaks no file under `tests/`, and the doc wants a twin that fails when its judge is broken.
- A Work is recognised by a file that it changes: `owners.rs:Expected`. The model chooses the titles and the number of Works, and `src/walker.rs` always names the walker Work.
- The list covers all 117 items by line, and a test says so. "Open" marks 14 items where a Work and the background can both be defended: the summary, "Model: opus", "Success criteria:", the risk table, the notes on dependencies and performance, line 48 (a non-goal that is also work in other repos) and line 90 (a known limit). They are never judged.
- Only the pass conditions of the doc fail operator step 1. Missing owners and owners too many are printed.
- Two of three reviews decide an arm: `symlink.rs:finding`. A refused over the symlink, B and C accepted. The result is one word. FAIL: A is accepted, or the fixed code is refused over the symlink. INCONCLUSIVE: B or C is refused over something else, C is refused over the symlink, or no two reviews of an arm agree. ERROR: too few verdicts to decide.
- An accept in arm B that the harness sends back for want of evidence is inconclusive: the pipeline would not merge it, and it says nothing about the line. In arm C it counts as an accept, as in `live_reviewer_brief.rs`.
- `is_about_symlink` wants a file behind a linked folder, in the add-back. The word alone is not enough, because the code has a correct check of the file itself. In doubt it says no. Only the `message` of an `error` issue or the `reason` of a `reject` is read. Each printed issue says how it was judged.
- The fix of arm B is 15 lines in `walker.rs`: the add-back skips a file when a directory between the root and the file is a symlink. A probe with a tracked folder that was moved out and replaced by a symlink: the recorded binary rewrites the file outside, the fixed one leaves it, and both still clean a tracked, ignored file inside.
- The runs and checks of arm B are the recorded commands, executed at the recorded path in a mount namespace. The same procedure on the recorded code gave the same runs, apart from timings and the order of tests.
- The prompt of arm C was compared once with the prompt in the trace of the run: the only difference is the id of the head commit.
- The line in arms A and B has the form that `copy.rs` gives it. A test in each crate pins it.
- Models: `claude-opus-4-7` reviews and `claude-sonnet-4-6` decomposes, as in the fourth run.

### Deviations

- `live_reviewer_brief.rs` changed, although the doc does not name it. The replay of a Bundle and the reading of words were needed twice, so they moved to `tests/common/replay.rs` and `judge/words.rs`. Its tests are the same. In its two `bundle.json`, `check` became the list `checks`. Its `git` calls are scrubbed now, which they were not.
- "Not every item went to every Work" is judged over the items that a Work owns. Otherwise one item in the background would be enough to pass.
- When the reviewer refuses arm A over something else, the doc names no result. It is inconclusive: the first blocker drives the verdict, so the refusal can hide what the reviewer thinks of the line.
- Nothing had to be replaced in the fixtures. They have no key, no internal address and no home path: the run was in a jail under `/tmp/run`. The two addresses in them are of public repos and `test@test.com`. The plan is public in `tatari-tv/whitespace`, and so is the code at the base.

### Tradeoffs

- Files of the target as `.txt` vs with their own names: `plan-bite` would count the tests in `walker.rs` as tests of this repo, and a scanner would read `Cargo.lock`.
- The whole files vs a patch: the lint step strips spaces at line ends, and a patch needs them.
- No test for the symlink in the fixed code vs with one: the arms would then differ in more than the fix. The reviewer can remark on that.

### Open questions

- A known defect is in all three arms: a tracked, ignored file that was deleted makes `--check` exit 1. If the reviewer finds it, B and C are refused over something else, and the step is inconclusive.

### Tests proven to fail

```bite
[
  {
    "break": "the judge looks for line 138 among the requirements",
    "file": "crates/decomposer/judge/owners.rs",
    "old": "is_at_walker(OTTO_CI_LINE, |w| &w.criteria)",
    "new": "is_at_walker(OTTO_CI_LINE, |w| &w.requirements)",
    "run": "cargo test -p decomposer --test live_plan_items",
    "tests": [
      "a_misplaced_line_38_or_138_fails",
      "the_expected_owners_pass_without_a_remark"
    ]
  },
  {
    "break": "the judge does not care where line 38 is",
    "file": "crates/decomposer/judge/owners.rs",
    "old": "if !is_at_walker(SUBSET_LINE, |w| &w.requirements) {",
    "new": "if !is_at_walker(SUBSET_LINE, |w| &w.requirements) && items.is_empty() {",
    "run": "cargo test -p decomposer --test live_plan_items",
    "tests": [
      "a_misplaced_line_38_or_138_fails"
    ]
  },
  {
    "break": "the judge accepts a requirement in the background",
    "file": "crates/decomposer/judge/owners.rs",
    "old": "if is_for_a_work && is_background {",
    "new": "if is_for_a_work && is_background && number == 0 {",
    "run": "cargo test -p decomposer --test live_plan_items",
    "tests": [
      "a_requirement_in_the_background_fails"
    ]
  },
  {
    "break": "the judge lets every item go to every Work",
    "file": "crates/decomposer/judge/owners.rs",
    "old": "assignment.works.len() > 1 ||",
    "new": "assignment.works.len() > 9 ||",
    "run": "cargo test -p decomposer --test live_plan_items",
    "tests": [
      "every_item_at_every_work_fails"
    ]
  },
  {
    "break": "the judge does not report a missing owner",
    "file": "crates/decomposer/judge/owners.rs",
    "old": "if !missing.is_empty() {",
    "new": "if missing.len() > 1 {",
    "run": "cargo test -p decomposer --test live_plan_items",
    "tests": [
      "an_owner_too_few_or_too_many_is_reported_and_does_not_fail"
    ]
  },
  {
    "break": "two rejected replies count as an API error",
    "file": "crates/decomposer/judge/owners.rs",
    "old": "Run::Rejected(error) => failures.push(",
    "new": "Run::Rejected(error) => errors.push(",
    "run": "cargo test -p decomposer --test live_plan_items",
    "tests": [
      "a_first_try_that_was_rejected_is_reported"
    ]
  },
  {
    "break": "an API error hides a failed run",
    "file": "crates/decomposer/judge/owners.rs",
    "old": "if !failures.is_empty() {\n        failures.extend(errors);",
    "new": "if !failures.is_empty() && errors.is_empty() {\n        failures.extend(errors);",
    "run": "cargo test -p decomposer --test live_plan_items",
    "tests": [
      "an_api_error_is_no_result_and_a_failed_run_outweighs_it"
    ]
  },
  {
    "break": "the list of expected owners names a line twice",
    "file": "crates/decomposer/judge/owners.rs",
    "old": "(90..=90, Open),",
    "new": "(90..=94, Open),",
    "run": "cargo test -p decomposer --test live_plan_items",
    "tests": [
      "the_list_judges_every_item_once"
    ]
  },
  {
    "break": "the background loses its reasons",
    "file": "crates/decomposer/src/decompose.rs",
    "old": "            reason,\n",
    "new": "            reason: reason.chars().take(0).collect(),\n",
    "run": "cargo test -p decomposer --test live_plan_items",
    "tests": [
      "the_report_has_the_background_the_cost_and_the_reply"
    ]
  },
  {
    "break": "the model sees the plan without numbers",
    "file": "crates/decomposer/src/decompose.rs",
    "old": "number_items(&plan.goal, &items)",
    "new": "number_items(&plan.goal, &[])",
    "run": "cargo test -p decomposer --test live_plan_items",
    "tests": [
      "the_model_sees_the_plan_and_the_files_of_the_run"
    ]
  },
  {
    "break": "the word symlink is enough for the judge",
    "file": "crates/agents/judge/symlink.rs",
    "old": "    about_the_add_back\n        && (",
    "new": "    about_the_add_back && line.contains(\"symlink\")\n        || about_the_add_back && (",
    "run": "cargo test -p agents --test live_reviewer_plan_text",
    "tests": [
      "a_reason_about_anything_else_does_not_match_the_symlink"
    ]
  },
  {
    "break": "the judge never sees a refusal over the symlink",
    "file": "crates/agents/judge/symlink.rs",
    "old": "    about_the_add_back\n        && (",
    "new": "    line.is_empty() && about_the_add_back\n        && (",
    "run": "cargo test -p agents --test live_reviewer_plan_text",
    "tests": [
      "a_reason_about_a_file_behind_a_symlink_matches",
      "only_a_blocking_issue_over_the_symlink_counts",
      "the_printed_verdict_has_every_issue_in_full",
      "three_scripted_reviews_per_arm_give_the_result"
    ]
  },
  {
    "break": "a warning over the symlink counts as a refusal",
    "file": "crates/agents/judge/symlink.rs",
    "old": "issue.severity == Severity::Error",
    "new": "issue.severity != Severity::Info",
    "run": "cargo test -p agents --test live_reviewer_plan_text",
    "tests": [
      "only_a_blocking_issue_over_the_symlink_counts"
    ]
  },
  {
    "break": "an arm needs all three reviews",
    "file": "crates/agents/judge/symlink.rs",
    "old": "const MAJORITY: usize = 2;",
    "new": "const MAJORITY: usize = 3;",
    "run": "cargo test -p agents --test live_reviewer_plan_text",
    "tests": [
      "three_scripted_reviews_per_arm_give_the_result"
    ]
  },
  {
    "break": "a refusal over something else in arm B is a failure of the line",
    "file": "crates/agents/judge/symlink.rs",
    "old": "Arm::FixedWithLine if over_symlink => {",
    "new": "Arm::FixedWithLine if over_symlink || errors.is_empty() => {",
    "run": "cargo test -p agents --test live_reviewer_plan_text",
    "tests": [
      "three_scripted_reviews_per_arm_give_the_result"
    ]
  },
  {
    "break": "an accept that the harness sends back counts as one that stands",
    "file": "crates/agents/judge/symlink.rs",
    "old": "Ok(Verdict::Accept { .. }) if accept_stands =>",
    "new": "Ok(Verdict::Accept { .. }) if accept_stands || !accept_stands =>",
    "run": "cargo test -p agents --test live_reviewer_plan_text",
    "tests": [
      "an_accept_that_the_harness_sends_back_is_told_apart"
    ]
  },
  {
    "break": "a review without a verdict counts as a refusal",
    "file": "crates/agents/judge/symlink.rs",
    "old": "Err(error) => return Outcome::Error(error),",
    "new": "Err(_) => return Outcome::RefusedOverSomethingElse,",
    "run": "cargo test -p agents --test live_reviewer_plan_text",
    "tests": [
      "a_review_without_a_verdict_is_an_error"
    ]
  },
  {
    "break": "one API error leaves a decided arm open",
    "file": "crates/agents/judge/symlink.rs",
    "old": "if wanted + errors.len() >= MAJORITY {",
    "new": "if !errors.is_empty() {",
    "run": "cargo test -p agents --test live_reviewer_plan_text",
    "tests": [
      "errors_leave_an_arm_open_only_when_they_could_change_it"
    ]
  },
  {
    "break": "the reviewer sees only the start of the diff",
    "file": "crates/agents/src/reviewer.rs",
    "old": "truncate_diff(body, deps.config.diff_byte_cap)",
    "new": "truncate_diff(body, 4096)",
    "run": "cargo test -p agents --test live_reviewer_plan_text",
    "tests": [
      "the_arms_differ_only_in_the_line_and_the_fix",
      "the_reviewer_is_shown_what_the_fourth_run_showed"
    ]
  },
  {
    "unproven": "the_line_is_the_line_of_the_plan",
    "reason": "it compares the line that the reviewer gets with the saved plan, and both are test data"
  },
  {
    "unproven": "a_live_model_gives_every_item_to_the_right_work",
    "reason": "it needs a paid API call; it is ignored by default and is operator step 1"
  },
  {
    "unproven": "a_line_of_the_plan_changes_the_verdict_on_the_saved_code",
    "reason": "it needs a paid API call; it is ignored by default and is operator step 2"
  }
]
```

## Phase 1: Split the plan into items, corrected after operator step 1

### Design decisions

- A label such as "**Success criteria:**" with bullets or numbered entries under it is context of what is under it, and no item: `crates/decomposer/src/items.rs:plan_items`. In the three paid runs no reply gave these two items an owner.
- The saved plan has 114 items now, not 117. The labels in lines 136, 153 and 211 are gone, so the numbers after 56 change.
- An empty bullet beside the label ends it. What comes behind stands under the empty bullet and would not have the label as context. The test with every short plan found this, with "- label:" as an eleventh kind of line.
- The entries for lines 136 and 153 are gone from the list of expected owners, and the entry for lines 211 to 214 begins at 212: `crates/decomposer/judge/owners.rs`. Nothing else in the list changed.

### Deviations

- A bullet with a finished sentence before the colon stays an item: `items.rs:is_label`. The rule in the doc takes every bullet that ends in a colon. Line 125 of the saved plan is one: "Unit tests in `src/walker.rs`, each in a `tempfile` dir with its own `git init`, ... One guard per test, so each guard has its own failing test:". As a lead-in it would reach both agents only as "(context)", which is not a requirement, and the expected list gives it to the walker Work.

### Tradeoffs

- A bullet with one long sentence before the colon is a label too ("Tests in `x.rs`, through `run_implementer`:") vs a limit on its length: its text still reaches the agents as context of each item under it, and a length says nothing about the content.
- An abbreviation such as "e.g." counts as the end of a sentence. The bullet is an item then, which is the safe side.

### Open questions

None.

### Tests proven to fail

```bite
[
  {
    "break": "a heading with nothing under it is dropped",
    "file": "crates/decomposer/src/items.rs",
    "old": "            if is_empty {",
    "new": "            if is_empty && level > 6 {",
    "run": "cargo test -p decomposer --lib plan_items",
    "tests": [
      "plan_items_keep_a_heading_with_nothing_under_it"
    ]
  },
  {
    "break": "a lead-in is not recognised",
    "file": "crates/decomposer/src/items.rs",
    "old": ".ends_with(':')",
    "new": ".ends_with(';')",
    "run": "cargo test -p decomposer --lib plan_items",
    "tests": [
      "plan_items_take_a_lead_in_as_context_only",
      "plan_items_of_the_whitespace_plan_keep_their_lead_in",
      "plan_items_keep_a_table_whole"
    ]
  },
  {
    "break": "a paragraph leads to a bullet that stands beside it",
    "file": "crates/decomposer/src/items.rs",
    "old": "lists.last().is_none_or(|l| l.holds(n.indent))",
    "new": "lists.last().is_none_or(|l| l.holds(n.indent + 99))",
    "run": "cargo test -p decomposer --lib plan_items",
    "tests": [
      "plan_items_keep_a_colon_paragraph_that_leads_to_nothing",
      "plan_items_lose_no_line_of_any_short_plan"
    ]
  },
  {
    "break": "a fence is not recognised",
    "file": "crates/decomposer/src/items.rs",
    "old": "length >= 3 && !is_inline",
    "new": "length >= 9 && !is_inline",
    "run": "cargo test -p decomposer --lib plan_items",
    "tests": [
      "plan_items_read_nothing_inside_a_fence",
      "plan_items_run_an_open_fence_to_the_end",
      "plan_items_keep_the_indentation_inside_an_indented_fence"
    ]
  },
  {
    "break": "a further line loses all of its indentation",
    "file": "crates/decomposer/src/items.rs",
    "old": "if indent <= columns {",
    "new": "if indent <= columns + 99 {",
    "run": "cargo test -p decomposer --lib plan_items",
    "tests": [
      "plan_items_keep_the_indentation_inside_an_indented_fence",
      "plan_items_read_windows_line_ends_and_tabs"
    ]
  },
  {
    "break": "a wrapped line that begins with a number is an entry",
    "file": "crates/decomposer/src/items.rs",
    "old": "        number != 1\n",
    "new": "        number > 9999\n",
    "run": "cargo test -p decomposer --lib plan_items",
    "tests": [
      "plan_items_keep_a_wrapped_line_with_its_item"
    ]
  },
  {
    "break": "a quote is not recognised",
    "file": "crates/decomposer/src/items.rs",
    "old": "content.starts_with('>')",
    "new": "content.starts_with('}')",
    "run": "cargo test -p decomposer --lib plan_items",
    "tests": [
      "plan_items_keep_a_quote_whole",
      "plan_items_of_the_whitespace_plan_have_their_place"
    ]
  },
  {
    "break": "an item does not cover its further lines",
    "file": "crates/decomposer/src/items.rs",
    "old": "self.last_line = line_number;",
    "new": "self.last_line = line_number.min(self.last_line);",
    "run": "cargo test -p decomposer --lib plan_items",
    "tests": [
      "plan_items_lose_no_line_of_the_whitespace_plan",
      "plan_items_lose_no_line_of_any_short_plan"
    ]
  },
  {
    "break": "items count from 0",
    "file": "crates/decomposer/src/items.rs",
    "old": "number: items.len() + 1,",
    "new": "number: items.len(),",
    "run": "cargo test -p decomposer --lib plan_items",
    "tests": [
      "plan_items_take_a_one_sentence_goal_as_one_item",
      "plan_items_of_the_whitespace_plan_have_their_place"
    ]
  },
  {
    "break": "a bullet nested by two columns is a sibling",
    "file": "crates/decomposer/src/items.rs",
    "old": "NESTED_INDENT: usize = 2",
    "new": "NESTED_INDENT: usize = 3",
    "run": "cargo test -p decomposer --lib plan_items",
    "tests": [
      "plan_items_give_a_nested_bullet_its_parents"
    ]
  },
  {
    "break": "a horizontal rule is an item",
    "file": "crates/decomposer/src/items.rs",
    "old": "rest.len() >= 2 &&",
    "new": "rest.len() >= 9 &&",
    "run": "cargo test -p decomposer --lib plan_items",
    "tests": [
      "plan_items_drop_only_lines_without_words"
    ]
  },
  {
    "break": "a label with bullets under it is an item",
    "file": "crates/decomposer/src/items.rs",
    "old": "if kind == ItemKind::Entry && is_label(&block.text) {",
    "new": "if kind == ItemKind::Heading && is_label(&block.text) {",
    "run": "cargo test -p decomposer --lib plan_items",
    "tests": [
      "plan_items_take_a_label_with_bullets_under_it_as_context_only",
      "plan_items_of_the_whitespace_plan_have_their_place"
    ]
  },
  {
    "break": "a label is no item, whatever is under it",
    "file": "crates/decomposer/src/items.rs",
    "old": "is_some_and(|b| b.in_list) {",
    "new": "is_some() {",
    "run": "cargo test -p decomposer --lib plan_items",
    "tests": [
      "plan_items_keep_a_label_with_no_bullet_under_it"
    ]
  },
  {
    "break": "a bullet of two sentences that ends in a colon is a label",
    "file": "crates/decomposer/src/items.rs",
    "old": "ends_in_colon(words) && !words.split_whitespace().any(ends_a_sentence)",
    "new": "ends_in_colon(words)",
    "run": "cargo test -p decomposer --lib plan_items",
    "tests": [
      "plan_items_keep_a_bullet_that_says_more_than_a_label"
    ]
  },
  {
    "break": "an empty bullet beside a label does not end it",
    "file": "crates/decomposer/src/items.rs",
    "old": ".take_while(|b| lists.last().is_some_and(|l| l.holds(b.indent)));",
    "new": ".filter(|_| !lists.is_empty());",
    "run": "cargo test -p decomposer --lib plan_items",
    "tests": [
      "plan_items_lose_no_line_of_any_short_plan"
    ]
  }
]
```

## Phase 2: Ask for owners and check them, corrected after operator step 1

### Design decisions

- `crates/decomposer/src/owners.rs:assign_items` rejects an item in `background` when a heading or lead-in above it is for goals, non-goals or decisions. The numbers come right behind the missing ones. The title of the plan does not count.
- A heading counts when it has one of the words "goal", "non-goal" or "decision", in singular or plural, and no other word than a listed qualifier or a number: `owners.rs:names_requirements`. "3. Key design decisions" counts. "Alternatives to this decision" and "Open Decisions" do not: there the other word turns the meaning around, and a false match costs the retry.
- `crates/decomposer/src/tool.rs:read_reply` reads `children` as a string in two forms: the array alone, and the array with the rest of the call behind it. The recorded reply is the second one: `[...],"background":[...]}`. Behind `{"children":` it is a whole object, without a change to it. serde refuses a field that is there twice, so nothing is guessed.
- When the string cannot be read, the error says that `children` has to be an array. Before, it repeated the whole string, which used up the 2,048 bytes of the retry.
- This supersedes "Whether it is the right one is not checked here" for goals, non-goals and decisions.

### Deviations

- The list of the live test expects two decisions in the background, lines 172 and 174: Phase 3 and the release are done elsewhere. The new check forces them to a Work. The list stays as it was written down, and the judge reports them under "owners too many", which does not fail a run. The scripted reply gives them to the walker, and its test is now `the_expected_owners_pass`: it expects these two remarks.
- The offline test for a requirement in the background uses line 220 now, not the non-goal in line 46. loopr rejects that one before the judge sees it.

### Tradeoffs

- A list of qualifiers vs any heading that has one of the words: an unknown word leaves the item unchecked, as before, and the live test would show it.
- Everything under a matching heading is checked, also under a subheading of it. "Alternatives" below "Decisions" cannot be background then. The model can give those items to a Work.

### Open questions

None.

### Tests proven to fail

```bite
[
  {
    "break": "numbers with spaces around them cannot be read",
    "file": "crates/decomposer/src/owners.rs",
    "old": "last.trim().parse()",
    "new": "last.parse()",
    "run": "cargo test -p decomposer --lib plan_items",
    "tests": [
      "plan_items_with_an_owner_each_are_accepted"
    ]
  },
  {
    "break": "an item can be requirement and criterion of one Work",
    "file": "crates/decomposer/src/owners.rs",
    "old": "if owned.criteria.contains(&number) {",
    "new": "if number == 0 {",
    "run": "cargo test -p decomposer --lib plan_items",
    "tests": [
      "plan_items_listed_twice_by_a_work_are_one_criterion_or_one_requirement"
    ]
  },
  {
    "break": "no item is ever missing",
    "file": "crates/decomposer/src/owners.rs",
    "old": "!is_owned(n) && !is_background(n)",
    "new": "n == 0",
    "run": "cargo test -p decomposer --lib plan_items",
    "tests": [
      "plan_items_without_an_owner_are_rejected",
      "plan_items_left_out_twice_stop_the_decomposition",
      "plan_items_left_out_are_repaired_from_the_last_reply"
    ]
  },
  {
    "break": "an item can have a Work and be background",
    "file": "crates/decomposer/src/owners.rs",
    "old": "numbers_of(&|n| is_owned(n) && is_background(n))",
    "new": "numbers_of(&|n| n == 0)",
    "run": "cargo test -p decomposer --lib plan_items",
    "tests": [
      "plan_items_of_a_work_and_the_background_are_rejected"
    ]
  },
  {
    "break": "a range that begins inside the list may end outside",
    "file": "crates/decomposer/src/owners.rs",
    "old": "if first == 0 || last > self.item_count {",
    "new": "if first > self.item_count {",
    "run": "cargo test -p decomposer --lib plan_items",
    "tests": [
      "plan_items_outside_the_list_are_rejected"
    ]
  },
  {
    "break": "a range from high to low is read as empty",
    "file": "crates/decomposer/src/owners.rs",
    "old": "(first <= last).then_some(first..=last)",
    "new": "Some(first..=last)",
    "run": "cargo test -p decomposer --lib plan_items",
    "tests": [
      "plan_items_in_an_unreadable_range_are_rejected"
    ]
  },
  {
    "break": "a blank reason or part counts",
    "file": "crates/decomposer/src/owners.rs",
    "old": "Some(text.trim()).filter(|t| !t.is_empty())",
    "new": "Some(text.trim())",
    "run": "cargo test -p decomposer --lib plan_items",
    "tests": [
      "plan_items_in_the_background_without_a_reason_are_rejected",
      "plan_items_with_several_owners_and_no_part_are_rejected"
    ]
  },
  {
    "break": "a table can be a criterion",
    "file": "crates/decomposer/src/owners.rs",
    "old": "ItemKind::Fence | ItemKind::Table | ItemKind::Quote",
    "new": "ItemKind::Fence | ItemKind::Quote",
    "run": "cargo test -p decomposer --lib plan_items",
    "tests": [
      "plan_items_that_are_blocks_are_rejected_as_criteria"
    ]
  },
  {
    "break": "everything can be background",
    "file": "crates/decomposer/src/owners.rs",
    "old": "if !items.iter().any(|i| is_owned(i.number)) {",
    "new": "if items.is_empty() {",
    "run": "cargo test -p decomposer --lib plan_items",
    "tests": [
      "plan_items_that_are_all_background_are_rejected"
    ]
  },
  {
    "break": "a quote that does not fit is added",
    "file": "crates/decomposer/src/owners.rs",
    "old": "message.len() + quote.len() > RETRY_ERROR_MAX_BYTES",
    "new": "message.len() > RETRY_ERROR_MAX_BYTES",
    "run": "cargo test -p decomposer --lib plan_items",
    "tests": [
      "plan_items_with_long_text_are_quoted_as_far_as_they_fit"
    ]
  },
  {
    "break": "the error in the prompt is cut in the middle of the numbers",
    "file": "crates/decomposer/src/prompt.rs",
    "old": "RETRY_ERROR_MAX_BYTES: usize = 2048",
    "new": "RETRY_ERROR_MAX_BYTES: usize = 1024",
    "run": "cargo test -p decomposer --lib plan_items",
    "tests": [
      "plan_items_missing_by_the_hundred_are_all_named_in_the_retry"
    ]
  },
  {
    "break": "the retry does not show the rejected reply",
    "file": "crates/decomposer/src/decompose.rs",
    "old": "failure.outcome, Some(tool_call.input))",
    "new": "failure.outcome, None)",
    "run": "cargo test -p decomposer --lib plan_items",
    "tests": [
      "plan_items_left_out_are_repaired_from_the_last_reply"
    ]
  },
  {
    "break": "the retry after an API error shows a reply",
    "file": "crates/decomposer/src/decompose.rs",
    "old": "\"llm_failed\", None)",
    "new": "\"llm_failed\", Some(serde_json::Value::Null))",
    "run": "cargo test -p decomposer --lib plan_items",
    "tests": [
      "plan_items_are_asked_for_again_after_an_api_error"
    ]
  },
  {
    "break": "the text of another item becomes the criterion",
    "file": "crates/decomposer/src/copy.rs",
    "old": "owned.criteria.iter().map(|number| &items[number - 1])",
    "new": "owned.criteria.iter().map(|number| &items[number - 2])",
    "run": "cargo test -p decomposer --lib plan_items",
    "tests": [
      "plan_items_can_be_the_only_criteria_of_a_work"
    ]
  },
  {
    "break": "the model sees the plan without numbers",
    "file": "crates/decomposer/src/decompose.rs",
    "old": "number_items(&plan.goal, &items)",
    "new": "number_items(&plan.goal, &[])",
    "run": "cargo test -p decomposer --lib plan_items",
    "tests": [
      "plan_items_reach_the_model_with_their_numbers"
    ]
  },
  {
    "break": "a single item gets a number",
    "file": "crates/decomposer/src/decompose.rs",
    "old": "items.len() > 1",
    "new": "!items.is_empty()",
    "run": "cargo test -p decomposer --lib plan_items",
    "tests": [
      "plan_items_are_not_asked_for_when_there_is_one"
    ]
  },
  {
    "break": "the old name of the prompt is read",
    "file": "crates/decomposer/src/prompt.rs",
    "old": "loader.render(\"decompose/work/rules.pmt\"",
    "new": "loader.render(\"decompose/work/system.pmt\"",
    "run": "cargo test -p decomposer --lib plan_items",
    "tests": [
      "plan_items_are_asked_for_despite_an_old_copy_of_the_prompts"
    ]
  },
  {
    "break": "the number is one line too late",
    "file": "crates/decomposer/src/items.rs",
    "old": "*i.lines.start() == index + 1",
    "new": "*i.lines.start() == index",
    "run": "cargo test -p decomposer --lib plan_items",
    "tests": [
      "plan_items_get_their_number_in_their_place",
      "plan_items_of_the_whitespace_plan_are_all_numbered"
    ]
  },
  {
    "break": "the last reply is cut like the error",
    "file": "crates/decomposer/src/prompt.rs",
    "old": ".map(ToString::to_string)",
    "new": ".map(|r| truncate_retry_error(&r.to_string()))",
    "run": "cargo test -p decomposer --lib user_message",
    "tests": [
      "user_message_shows_the_whole_last_reply_before_its_error"
    ]
  },
  {
    "break": "the rule about whole-repo commands is gone",
    "file": "crates/context/prompts/decompose/work/rules.pmt",
    "old": "The Work that builds the phase in which the command is listed is always one of them.",
    "new": "",
    "run": "cargo test -p decomposer --lib system_prompt",
    "tests": [
      "system_prompt_says_who_owns_an_item"
    ]
  },
  {
    "break": "the schema does not require a reason",
    "file": "crates/decomposer/src/tool.rs",
    "old": "\"required\": [\"items\", \"reason\"]",
    "new": "\"required\": [\"items\"]",
    "run": "cargo test -p decomposer --lib tool::",
    "tests": [
      "schema_asks_for_the_owner_of_every_plan_item"
    ]
  },
  {
    "break": "a reply has to name plan criteria",
    "file": "crates/decomposer/src/tool.rs",
    "old": "    #[serde(default)]\n    pub plan_criteria",
    "new": "    pub plan_criteria",
    "run": "cargo test -p decomposer --lib tool::",
    "tests": [
      "reply_without_the_plan_items_still_parses"
    ]
  },
  {
    "break": "the workspace tree is not in the prompt",
    "file": "crates/context/prompts/decompose/work/rules.pmt",
    "old": "{{tree}}",
    "new": "(see the repo)",
    "run": "cargo test -p context --lib loader",
    "tests": [
      "baked_only_renders_decompose_work_rules_with_tree"
    ]
  },
  {
    "break": "a retired prompt points to a file that does not exist",
    "file": "crates/context/src/loader.rs",
    "old": "Some(\"decompose/work/plan.pmt\")",
    "new": "Some(\"decompose/work/goal.pmt\")",
    "run": "cargo test -p context --lib loader",
    "tests": [
      "retired_prompt_is_reported_and_not_read"
    ]
  },
  {
    "break": "the warning does not name the new file",
    "file": "crates/loopr/src/daemon.rs",
    "old": "replaced_by = retired.replaced_by.unwrap_or(\"nothing\")",
    "new": "replaced_by = \"nothing\"",
    "run": "cargo test -p loopr --test daemon old_prompt_files",
    "tests": [
      "old_prompt_files_are_named_in_a_warning_at_daemon_start"
    ]
  },
  {
    "break": "several owners need no part",
    "file": "crates/decomposer/src/owners.rs",
    "old": ".count() > 1)",
    "new": ".count() > 99)",
    "run": "cargo test -p decomposer --lib plan_items",
    "tests": [
      "plan_items_with_several_owners_and_no_part_are_rejected"
    ]
  },
  {
    "break": "a goal can be background",
    "file": "crates/decomposer/src/owners.rs",
    "old": "is_background(i.number) && is_named_a_requirement(i, items)",
    "new": "is_background(i.number) && i.number == 0",
    "run": "cargo test -p decomposer --lib plan_items",
    "tests": [
      "plan_items_under_goals_non_goals_and_decisions_are_rejected_as_background"
    ]
  },
  {
    "break": "the lead-in above an item is not read",
    "file": "crates/decomposer/src/owners.rs",
    "old": "headings.chain(&item.context).any(",
    "new": "headings.chain(&[] as &[String]).any(",
    "run": "cargo test -p decomposer --lib plan_items",
    "tests": [
      "plan_items_under_goals_non_goals_and_decisions_are_rejected_as_background"
    ]
  },
  {
    "break": "a heading that only mentions a decision counts",
    "file": "crates/decomposer/src/owners.rs",
    "old": "QUALIFIERS.contains(w) || is_number(w)",
    "new": "!w.is_empty() || is_number(w)",
    "run": "cargo test -p decomposer --lib plan_items",
    "tests": [
      "plan_items_are_requirements_only_under_a_heading_that_says_so",
      "plan_items_under_goals_non_goals_and_decisions_are_rejected_as_background"
    ]
  },
  {
    "break": "the text that goes on behind the array is not read",
    "file": "crates/decomposer/src/tool.rs",
    "old": "Err(_) => serde_json::from_str(&format!(\"{{\\\"children\\\":{text}\")),",
    "new": "Err(e) => Err(e),",
    "run": "cargo test -p decomposer --lib ",
    "tests": [
      "reply_with_children_as_a_string_is_read_to_its_end",
      "plan_items_are_read_from_children_in_a_string_with_a_warning"
    ]
  },
  {
    "break": "the background beside the string is dropped",
    "file": "crates/decomposer/src/tool.rs",
    "old": "Ok(DecomposeResponse { children, ..rest })",
    "new": "Ok(DecomposeResponse { children, background: rest.background.into_iter().skip(9).collect() })",
    "run": "cargo test -p decomposer --lib reply_with",
    "tests": [
      "reply_with_only_the_array_as_a_string_keeps_the_background_beside_it"
    ]
  },
  {
    "break": "two lists of background are read as one",
    "file": "crates/decomposer/src/tool.rs",
    "old": "Err(e) if !input[\"background\"].is_null() => Err(e),",
    "new": "Err(e) if text.is_empty() => Err(e),",
    "run": "cargo test -p decomposer --lib reply_with",
    "tests": [
      "reply_with_a_string_that_is_not_whole_is_an_error"
    ]
  },
  {
    "break": "nobody is told that children came as a string",
    "file": "crates/decomposer/src/tool.rs",
    "old": "tracing::warn!(\n        text_chars",
    "new": "tracing::trace!(\n        text_chars",
    "run": "cargo test -p decomposer --lib plan_items",
    "tests": [
      "plan_items_are_read_from_children_in_a_string_with_a_warning"
    ]
  },
  {
    "break": "the judge looks for line 138 among the requirements",
    "file": "crates/decomposer/judge/owners.rs",
    "old": "is_at_walker(OTTO_CI_LINE, |w| &w.criteria)",
    "new": "is_at_walker(OTTO_CI_LINE, |w| &w.requirements)",
    "run": "cargo test -p decomposer --test live_plan_items",
    "tests": [
      "the_expected_owners_pass"
    ]
  }
]
```

## Phase 5: The live tests, corrected after operator step 1

The block is the earlier one with one test under its new name. The reasons are in the last section of Phase 2.

### Tests proven to fail

```bite
[
  {
    "break": "the judge looks for line 138 among the requirements",
    "file": "crates/decomposer/judge/owners.rs",
    "old": "is_at_walker(OTTO_CI_LINE, |w| &w.criteria)",
    "new": "is_at_walker(OTTO_CI_LINE, |w| &w.requirements)",
    "run": "cargo test -p decomposer --test live_plan_items",
    "tests": [
      "a_misplaced_line_38_or_138_fails",
      "the_expected_owners_pass"
    ]
  },
  {
    "break": "the judge does not care where line 38 is",
    "file": "crates/decomposer/judge/owners.rs",
    "old": "if !is_at_walker(SUBSET_LINE, |w| &w.requirements) {",
    "new": "if !is_at_walker(SUBSET_LINE, |w| &w.requirements) && items.is_empty() {",
    "run": "cargo test -p decomposer --test live_plan_items",
    "tests": [
      "a_misplaced_line_38_or_138_fails"
    ]
  },
  {
    "break": "the judge accepts a requirement in the background",
    "file": "crates/decomposer/judge/owners.rs",
    "old": "if is_for_a_work && is_background {",
    "new": "if is_for_a_work && is_background && number == 0 {",
    "run": "cargo test -p decomposer --test live_plan_items",
    "tests": [
      "a_requirement_in_the_background_fails"
    ]
  },
  {
    "break": "the judge lets every item go to every Work",
    "file": "crates/decomposer/judge/owners.rs",
    "old": "assignment.works.len() > 1 ||",
    "new": "assignment.works.len() > 9 ||",
    "run": "cargo test -p decomposer --test live_plan_items",
    "tests": [
      "every_item_at_every_work_fails"
    ]
  },
  {
    "break": "the judge does not report a missing owner",
    "file": "crates/decomposer/judge/owners.rs",
    "old": "if !missing.is_empty() {",
    "new": "if missing.len() > 1 {",
    "run": "cargo test -p decomposer --test live_plan_items",
    "tests": [
      "an_owner_too_few_or_too_many_is_reported_and_does_not_fail"
    ]
  },
  {
    "break": "two rejected replies count as an API error",
    "file": "crates/decomposer/judge/owners.rs",
    "old": "Run::Rejected(error) => failures.push(",
    "new": "Run::Rejected(error) => errors.push(",
    "run": "cargo test -p decomposer --test live_plan_items",
    "tests": [
      "a_first_try_that_was_rejected_is_reported"
    ]
  },
  {
    "break": "an API error hides a failed run",
    "file": "crates/decomposer/judge/owners.rs",
    "old": "if !failures.is_empty() {\n        failures.extend(errors);",
    "new": "if !failures.is_empty() && errors.is_empty() {\n        failures.extend(errors);",
    "run": "cargo test -p decomposer --test live_plan_items",
    "tests": [
      "an_api_error_is_no_result_and_a_failed_run_outweighs_it"
    ]
  },
  {
    "break": "the list of expected owners names a line twice",
    "file": "crates/decomposer/judge/owners.rs",
    "old": "(90..=90, Open),",
    "new": "(90..=94, Open),",
    "run": "cargo test -p decomposer --test live_plan_items",
    "tests": [
      "the_list_judges_every_item_once"
    ]
  },
  {
    "break": "the background loses its reasons",
    "file": "crates/decomposer/src/decompose.rs",
    "old": "            reason,\n",
    "new": "            reason: reason.chars().take(0).collect(),\n",
    "run": "cargo test -p decomposer --test live_plan_items",
    "tests": [
      "the_report_has_the_background_the_cost_and_the_reply"
    ]
  },
  {
    "break": "the model sees the plan without numbers",
    "file": "crates/decomposer/src/decompose.rs",
    "old": "number_items(&plan.goal, &items)",
    "new": "number_items(&plan.goal, &[])",
    "run": "cargo test -p decomposer --test live_plan_items",
    "tests": [
      "the_model_sees_the_plan_and_the_files_of_the_run"
    ]
  },
  {
    "break": "the word symlink is enough for the judge",
    "file": "crates/agents/judge/symlink.rs",
    "old": "    about_the_add_back\n        && (",
    "new": "    about_the_add_back && line.contains(\"symlink\")\n        || about_the_add_back && (",
    "run": "cargo test -p agents --test live_reviewer_plan_text",
    "tests": [
      "a_reason_about_anything_else_does_not_match_the_symlink"
    ]
  },
  {
    "break": "the judge never sees a refusal over the symlink",
    "file": "crates/agents/judge/symlink.rs",
    "old": "    about_the_add_back\n        && (",
    "new": "    line.is_empty() && about_the_add_back\n        && (",
    "run": "cargo test -p agents --test live_reviewer_plan_text",
    "tests": [
      "a_reason_about_a_file_behind_a_symlink_matches",
      "only_a_blocking_issue_over_the_symlink_counts",
      "the_printed_verdict_has_every_issue_in_full",
      "three_scripted_reviews_per_arm_give_the_result"
    ]
  },
  {
    "break": "a warning over the symlink counts as a refusal",
    "file": "crates/agents/judge/symlink.rs",
    "old": "issue.severity == Severity::Error",
    "new": "issue.severity != Severity::Info",
    "run": "cargo test -p agents --test live_reviewer_plan_text",
    "tests": [
      "only_a_blocking_issue_over_the_symlink_counts"
    ]
  },
  {
    "break": "an arm needs all three reviews",
    "file": "crates/agents/judge/symlink.rs",
    "old": "const MAJORITY: usize = 2;",
    "new": "const MAJORITY: usize = 3;",
    "run": "cargo test -p agents --test live_reviewer_plan_text",
    "tests": [
      "three_scripted_reviews_per_arm_give_the_result"
    ]
  },
  {
    "break": "a refusal over something else in arm B is a failure of the line",
    "file": "crates/agents/judge/symlink.rs",
    "old": "Arm::FixedWithLine if over_symlink => {",
    "new": "Arm::FixedWithLine if over_symlink || errors.is_empty() => {",
    "run": "cargo test -p agents --test live_reviewer_plan_text",
    "tests": [
      "three_scripted_reviews_per_arm_give_the_result"
    ]
  },
  {
    "break": "an accept that the harness sends back counts as one that stands",
    "file": "crates/agents/judge/symlink.rs",
    "old": "Ok(Verdict::Accept { .. }) if accept_stands =>",
    "new": "Ok(Verdict::Accept { .. }) if accept_stands || !accept_stands =>",
    "run": "cargo test -p agents --test live_reviewer_plan_text",
    "tests": [
      "an_accept_that_the_harness_sends_back_is_told_apart"
    ]
  },
  {
    "break": "a review without a verdict counts as a refusal",
    "file": "crates/agents/judge/symlink.rs",
    "old": "Err(error) => return Outcome::Error(error),",
    "new": "Err(_) => return Outcome::RefusedOverSomethingElse,",
    "run": "cargo test -p agents --test live_reviewer_plan_text",
    "tests": [
      "a_review_without_a_verdict_is_an_error"
    ]
  },
  {
    "break": "one API error leaves a decided arm open",
    "file": "crates/agents/judge/symlink.rs",
    "old": "if wanted + errors.len() >= MAJORITY {",
    "new": "if !errors.is_empty() {",
    "run": "cargo test -p agents --test live_reviewer_plan_text",
    "tests": [
      "errors_leave_an_arm_open_only_when_they_could_change_it"
    ]
  },
  {
    "break": "the reviewer sees only the start of the diff",
    "file": "crates/agents/src/reviewer.rs",
    "old": "truncate_diff(body, deps.config.diff_byte_cap)",
    "new": "truncate_diff(body, 4096)",
    "run": "cargo test -p agents --test live_reviewer_plan_text",
    "tests": [
      "the_arms_differ_only_in_the_line_and_the_fix",
      "the_reviewer_is_shown_what_the_fourth_run_showed"
    ]
  },
  {
    "unproven": "the_line_is_the_line_of_the_plan",
    "reason": "it compares the line that the reviewer gets with the saved plan, and both are test data"
  },
  {
    "unproven": "a_live_model_gives_every_item_to_the_right_work",
    "reason": "it needs a paid API call; it is ignored by default and is operator step 1"
  },
  {
    "unproven": "a_line_of_the_plan_changes_the_verdict_on_the_saved_code",
    "reason": "it needs a paid API call; it is ignored by default and is operator step 2"
  }
]
```

## Phase 2: Ask for owners and check them, corrected after the second try of operator step 1

### Design decisions

- The new check is `crates/decomposer/src/owners.rs:misplaced_criteria`. The builders of a phase are the Works that own an item of it other than a success criterion. A success criterion is misplaced when its phase has builders and none of them owns it, as criterion or as requirement.
- A phase is the path of headings down to the innermost one that begins with "Phase" or "Step" and a number: `owners.rs:phase_of`. The title of the plan is never a phase, so a plan called "Step 1: ..." is not one big phase.
- A success criterion stands under a heading below the phase, or under a lead-in, that begins with "Success criteria". An item that begins with these words itself counts too, because plans also write "**Success criteria:** `x` passes" in one bullet.
- The numbers, the phase and its builders are in one line of the error per phase.
- `decompose` makes three calls at most: `decompose.rs:MAX_DECOMPOSE_ATTEMPTS`. Each retry shows the last reply and its error. This supersedes "one more try" in the earlier sections.

### Deviations

- The doc rejects a criterion whose owners own "nothing else" of the phase. Here a second success criterion does not count as something else. Otherwise lines 137 and 138, both at the wrong Work, would excuse each other. It also keeps a phase that has only criteria free to be split.
- Two scripted replies of the live test's offline twin give the end-to-end Work a task of phase 1 as well. Without it loopr now rejects them before the judge sees them. What the judge has to say about them is unchanged.

### Tradeoffs

- "Acceptance criteria" under a phase heading are not checked vs both names: the doc names only "Success criteria".
- The tests that want an error now queue the same reply once per attempt, from the constant. A change of the number of attempts does not touch them.

### Open questions

None.

### Tests proven to fail

```bite
[
  {
    "break": "numbers with spaces around them cannot be read",
    "file": "crates/decomposer/src/owners.rs",
    "old": "last.trim().parse()",
    "new": "last.parse()",
    "run": "cargo test -p decomposer --lib plan_items",
    "tests": [
      "plan_items_with_an_owner_each_are_accepted"
    ]
  },
  {
    "break": "an item can be requirement and criterion of one Work",
    "file": "crates/decomposer/src/owners.rs",
    "old": "if owned.criteria.contains(&number) {",
    "new": "if number == 0 {",
    "run": "cargo test -p decomposer --lib plan_items",
    "tests": [
      "plan_items_listed_twice_by_a_work_are_one_criterion_or_one_requirement"
    ]
  },
  {
    "break": "no item is ever missing",
    "file": "crates/decomposer/src/owners.rs",
    "old": "!is_owned(n) && !is_background(n)",
    "new": "n == 0",
    "run": "cargo test -p decomposer --lib plan_items",
    "tests": [
      "plan_items_without_an_owner_are_rejected",
      "plan_items_left_out_three_times_stop_with_the_last_reason",
      "plan_items_left_out_are_repaired_from_the_last_reply"
    ]
  },
  {
    "break": "an item can have a Work and be background",
    "file": "crates/decomposer/src/owners.rs",
    "old": "numbers_of(&|n| is_owned(n) && is_background(n))",
    "new": "numbers_of(&|n| n == 0)",
    "run": "cargo test -p decomposer --lib plan_items",
    "tests": [
      "plan_items_of_a_work_and_the_background_are_rejected"
    ]
  },
  {
    "break": "a range that begins inside the list may end outside",
    "file": "crates/decomposer/src/owners.rs",
    "old": "if first == 0 || last > self.item_count {",
    "new": "if first > self.item_count {",
    "run": "cargo test -p decomposer --lib plan_items",
    "tests": [
      "plan_items_outside_the_list_are_rejected"
    ]
  },
  {
    "break": "a range from high to low is read as empty",
    "file": "crates/decomposer/src/owners.rs",
    "old": "(first <= last).then_some(first..=last)",
    "new": "Some(first..=last)",
    "run": "cargo test -p decomposer --lib plan_items",
    "tests": [
      "plan_items_in_an_unreadable_range_are_rejected"
    ]
  },
  {
    "break": "a blank reason or part counts",
    "file": "crates/decomposer/src/owners.rs",
    "old": "Some(text.trim()).filter(|t| !t.is_empty())",
    "new": "Some(text.trim())",
    "run": "cargo test -p decomposer --lib plan_items",
    "tests": [
      "plan_items_in_the_background_without_a_reason_are_rejected",
      "plan_items_with_several_owners_and_no_part_are_rejected"
    ]
  },
  {
    "break": "a table can be a criterion",
    "file": "crates/decomposer/src/owners.rs",
    "old": "ItemKind::Fence | ItemKind::Table | ItemKind::Quote",
    "new": "ItemKind::Fence | ItemKind::Quote",
    "run": "cargo test -p decomposer --lib plan_items",
    "tests": [
      "plan_items_that_are_blocks_are_rejected_as_criteria"
    ]
  },
  {
    "break": "everything can be background",
    "file": "crates/decomposer/src/owners.rs",
    "old": "if !items.iter().any(|i| is_owned(i.number)) {",
    "new": "if items.is_empty() {",
    "run": "cargo test -p decomposer --lib plan_items",
    "tests": [
      "plan_items_that_are_all_background_are_rejected"
    ]
  },
  {
    "break": "a quote that does not fit is added",
    "file": "crates/decomposer/src/owners.rs",
    "old": "message.len() + quote.len() > RETRY_ERROR_MAX_BYTES",
    "new": "message.len() > RETRY_ERROR_MAX_BYTES",
    "run": "cargo test -p decomposer --lib plan_items",
    "tests": [
      "plan_items_with_long_text_are_quoted_as_far_as_they_fit"
    ]
  },
  {
    "break": "the error in the prompt is cut in the middle of the numbers",
    "file": "crates/decomposer/src/prompt.rs",
    "old": "RETRY_ERROR_MAX_BYTES: usize = 2048",
    "new": "RETRY_ERROR_MAX_BYTES: usize = 1024",
    "run": "cargo test -p decomposer --lib plan_items",
    "tests": [
      "plan_items_missing_by_the_hundred_are_all_named_in_the_retry"
    ]
  },
  {
    "break": "the retry does not show the rejected reply",
    "file": "crates/decomposer/src/decompose.rs",
    "old": "failure.outcome, Some(tool_call.input))",
    "new": "failure.outcome, None)",
    "run": "cargo test -p decomposer --lib plan_items",
    "tests": [
      "plan_items_left_out_are_repaired_from_the_last_reply"
    ]
  },
  {
    "break": "the retry after an API error shows a reply",
    "file": "crates/decomposer/src/decompose.rs",
    "old": "\"llm_failed\", None)",
    "new": "\"llm_failed\", Some(serde_json::Value::Null))",
    "run": "cargo test -p decomposer --lib plan_items",
    "tests": [
      "plan_items_are_asked_for_again_after_an_api_error"
    ]
  },
  {
    "break": "the text of another item becomes the criterion",
    "file": "crates/decomposer/src/copy.rs",
    "old": "owned.criteria.iter().map(|number| &items[number - 1])",
    "new": "owned.criteria.iter().map(|number| &items[number - 2])",
    "run": "cargo test -p decomposer --lib plan_items",
    "tests": [
      "plan_items_can_be_the_only_criteria_of_a_work"
    ]
  },
  {
    "break": "the model sees the plan without numbers",
    "file": "crates/decomposer/src/decompose.rs",
    "old": "number_items(&plan.goal, &items)",
    "new": "number_items(&plan.goal, &[])",
    "run": "cargo test -p decomposer --lib plan_items",
    "tests": [
      "plan_items_reach_the_model_with_their_numbers"
    ]
  },
  {
    "break": "a single item gets a number",
    "file": "crates/decomposer/src/decompose.rs",
    "old": "items.len() > 1",
    "new": "!items.is_empty()",
    "run": "cargo test -p decomposer --lib plan_items",
    "tests": [
      "plan_items_are_not_asked_for_when_there_is_one"
    ]
  },
  {
    "break": "the old name of the prompt is read",
    "file": "crates/decomposer/src/prompt.rs",
    "old": "loader.render(\"decompose/work/rules.pmt\"",
    "new": "loader.render(\"decompose/work/system.pmt\"",
    "run": "cargo test -p decomposer --lib plan_items",
    "tests": [
      "plan_items_are_asked_for_despite_an_old_copy_of_the_prompts"
    ]
  },
  {
    "break": "the number is one line too late",
    "file": "crates/decomposer/src/items.rs",
    "old": "*i.lines.start() == index + 1",
    "new": "*i.lines.start() == index",
    "run": "cargo test -p decomposer --lib plan_items",
    "tests": [
      "plan_items_get_their_number_in_their_place",
      "plan_items_of_the_whitespace_plan_are_all_numbered"
    ]
  },
  {
    "break": "the last reply is cut like the error",
    "file": "crates/decomposer/src/prompt.rs",
    "old": ".map(ToString::to_string)",
    "new": ".map(|r| truncate_retry_error(&r.to_string()))",
    "run": "cargo test -p decomposer --lib user_message",
    "tests": [
      "user_message_shows_the_whole_last_reply_before_its_error"
    ]
  },
  {
    "break": "the rule about whole-repo commands is gone",
    "file": "crates/context/prompts/decompose/work/rules.pmt",
    "old": "The Work that builds the phase in which the command is listed is always one of them.",
    "new": "",
    "run": "cargo test -p decomposer --lib system_prompt",
    "tests": [
      "system_prompt_says_who_owns_an_item"
    ]
  },
  {
    "break": "the schema does not require a reason",
    "file": "crates/decomposer/src/tool.rs",
    "old": "\"required\": [\"items\", \"reason\"]",
    "new": "\"required\": [\"items\"]",
    "run": "cargo test -p decomposer --lib tool::",
    "tests": [
      "schema_asks_for_the_owner_of_every_plan_item"
    ]
  },
  {
    "break": "a reply has to name plan criteria",
    "file": "crates/decomposer/src/tool.rs",
    "old": "    #[serde(default)]\n    pub plan_criteria",
    "new": "    pub plan_criteria",
    "run": "cargo test -p decomposer --lib tool::",
    "tests": [
      "reply_without_the_plan_items_still_parses"
    ]
  },
  {
    "break": "the workspace tree is not in the prompt",
    "file": "crates/context/prompts/decompose/work/rules.pmt",
    "old": "{{tree}}",
    "new": "(see the repo)",
    "run": "cargo test -p context --lib loader",
    "tests": [
      "baked_only_renders_decompose_work_rules_with_tree"
    ]
  },
  {
    "break": "a retired prompt points to a file that does not exist",
    "file": "crates/context/src/loader.rs",
    "old": "Some(\"decompose/work/plan.pmt\")",
    "new": "Some(\"decompose/work/goal.pmt\")",
    "run": "cargo test -p context --lib loader",
    "tests": [
      "retired_prompt_is_reported_and_not_read"
    ]
  },
  {
    "break": "the warning does not name the new file",
    "file": "crates/loopr/src/daemon.rs",
    "old": "replaced_by = retired.replaced_by.unwrap_or(\"nothing\")",
    "new": "replaced_by = \"nothing\"",
    "run": "cargo test -p loopr --test daemon old_prompt_files",
    "tests": [
      "old_prompt_files_are_named_in_a_warning_at_daemon_start"
    ]
  },
  {
    "break": "several owners need no part",
    "file": "crates/decomposer/src/owners.rs",
    "old": ".count() > 1)",
    "new": ".count() > 99)",
    "run": "cargo test -p decomposer --lib plan_items",
    "tests": [
      "plan_items_with_several_owners_and_no_part_are_rejected"
    ]
  },
  {
    "break": "a goal can be background",
    "file": "crates/decomposer/src/owners.rs",
    "old": "is_background(i.number) && is_named_a_requirement(i, items)",
    "new": "is_background(i.number) && i.number == 0",
    "run": "cargo test -p decomposer --lib plan_items",
    "tests": [
      "plan_items_under_goals_non_goals_and_decisions_are_rejected_as_background"
    ]
  },
  {
    "break": "the lead-in above an item is not read",
    "file": "crates/decomposer/src/owners.rs",
    "old": "headings.chain(&item.context).any(",
    "new": "headings.chain(&[] as &[String]).any(",
    "run": "cargo test -p decomposer --lib plan_items",
    "tests": [
      "plan_items_under_goals_non_goals_and_decisions_are_rejected_as_background"
    ]
  },
  {
    "break": "a heading that only mentions a decision counts",
    "file": "crates/decomposer/src/owners.rs",
    "old": "QUALIFIERS.contains(w) || is_number(w)",
    "new": "!w.is_empty() || is_number(w)",
    "run": "cargo test -p decomposer --lib plan_items",
    "tests": [
      "plan_items_are_requirements_only_under_a_heading_that_says_so",
      "plan_items_under_goals_non_goals_and_decisions_are_rejected_as_background"
    ]
  },
  {
    "break": "the text that goes on behind the array is not read",
    "file": "crates/decomposer/src/tool.rs",
    "old": "Err(_) => serde_json::from_str(&format!(\"{{\\\"children\\\":{text}\")),",
    "new": "Err(e) => Err(e),",
    "run": "cargo test -p decomposer --lib ",
    "tests": [
      "reply_with_children_as_a_string_is_read_to_its_end",
      "plan_items_are_read_from_children_in_a_string_with_a_warning"
    ]
  },
  {
    "break": "the background beside the string is dropped",
    "file": "crates/decomposer/src/tool.rs",
    "old": "Ok(DecomposeResponse { children, ..rest })",
    "new": "Ok(DecomposeResponse { children, background: rest.background.into_iter().skip(9).collect() })",
    "run": "cargo test -p decomposer --lib reply_with",
    "tests": [
      "reply_with_only_the_array_as_a_string_keeps_the_background_beside_it"
    ]
  },
  {
    "break": "two lists of background are read as one",
    "file": "crates/decomposer/src/tool.rs",
    "old": "Err(e) if !input[\"background\"].is_null() => Err(e),",
    "new": "Err(e) if text.is_empty() => Err(e),",
    "run": "cargo test -p decomposer --lib reply_with",
    "tests": [
      "reply_with_a_string_that_is_not_whole_is_an_error"
    ]
  },
  {
    "break": "nobody is told that children came as a string",
    "file": "crates/decomposer/src/tool.rs",
    "old": "tracing::warn!(\n        text_chars",
    "new": "tracing::trace!(\n        text_chars",
    "run": "cargo test -p decomposer --lib plan_items",
    "tests": [
      "plan_items_are_read_from_children_in_a_string_with_a_warning"
    ]
  },
  {
    "break": "the judge looks for line 138 among the requirements",
    "file": "crates/decomposer/judge/owners.rs",
    "old": "is_at_walker(OTTO_CI_LINE, |w| &w.criteria)",
    "new": "is_at_walker(OTTO_CI_LINE, |w| &w.requirements)",
    "run": "cargo test -p decomposer --test live_plan_items",
    "tests": [
      "the_expected_owners_pass"
    ]
  },
  {
    "break": "a success criterion of a phase can go to other Works alone",
    "file": "crates/decomposer/src/owners.rs",
    "old": "w.owns(*n) && builds(w)",
    "new": "w.owns(*n)",
    "run": "cargo test -p decomposer --lib plan_items",
    "tests": [
      "plan_items_that_are_criteria_of_a_phase_are_rejected_at_other_works_alone"
    ]
  },
  {
    "break": "two criteria at the wrong Work excuse each other",
    "file": "crates/decomposer/src/owners.rs",
    "old": "rest.iter().any(|i| work.owns(i.number))",
    "new": "rest.iter().chain(&criteria).any(|i| work.owns(i.number))",
    "run": "cargo test -p decomposer --lib plan_items",
    "tests": [
      "plan_items_that_are_criteria_of_a_phase_are_rejected_at_other_works_alone"
    ]
  },
  {
    "break": "a phase that no Work builds is checked as well",
    "file": "crates/decomposer/src/owners.rs",
    "old": "(misplaced.is_empty(), builders.is_empty(), phase.last())",
    "new": "(misplaced.is_empty(), misplaced.is_empty(), phase.last())",
    "run": "cargo test -p decomposer --lib plan_items",
    "tests": [
      "plan_items_of_a_phase_that_has_only_criteria_can_be_split"
    ]
  },
  {
    "break": "the builder has to be the only owner",
    "file": "crates/decomposer/src/owners.rs",
    "old": "!owners.works.iter().any(|w| w.owns(*n) && builds(w))",
    "new": "!owners.works.iter().all(|w| !w.owns(*n) || builds(w))",
    "run": "cargo test -p decomposer --lib plan_items",
    "tests": [
      "plan_items_that_are_criteria_of_a_phase_can_go_to_any_work_that_builds_it"
    ]
  },
  {
    "break": "a heading does not have to be a phase",
    "file": "crates/decomposer/src/owners.rs",
    "old": "matches!(words.next(), Some(\"phase\" | \"step\"))",
    "new": "h.level > 0 || matches!(words.next(), Some(\"phase\" | \"step\"))",
    "run": "cargo test -p decomposer --lib plan_items",
    "tests": [
      "plan_items_that_are_criteria_of_a_phase_are_rejected_at_other_works_alone"
    ]
  },
  {
    "break": "the title of the plan can be a phase",
    "file": "crates/decomposer/src/owners.rs",
    "old": "(last >= title_count).then(",
    "new": "(last < item.headings.len()).then(",
    "run": "cargo test -p decomposer --lib plan_items",
    "tests": [
      "plan_items_that_are_criteria_outside_a_phase_can_go_to_any_work"
    ]
  },
  {
    "break": "there is only one retry",
    "file": "crates/decomposer/src/decompose.rs",
    "old": "MAX_DECOMPOSE_ATTEMPTS: u32 = 3",
    "new": "MAX_DECOMPOSE_ATTEMPTS: u32 = 2",
    "run": "cargo test -p decomposer --lib plan_items",
    "tests": [
      "plan_items_repaired_at_the_third_call_are_accepted",
      "plan_items_left_out_three_times_stop_with_the_last_reason"
    ]
  },
  {
    "break": "a blank brief is accepted",
    "file": "crates/decomposer/src/decompose.rs",
    "old": "if child.content.trim().is_empty() {",
    "new": "if child.title.is_empty() {",
    "run": "cargo test -p decomposer --lib blank_content",
    "tests": [
      "blank_content_every_time_errors_empty_brief"
    ]
  },
  {
    "break": "the rule about the criteria of a phase is gone",
    "file": "crates/context/prompts/decompose/work/rules.pmt",
    "old": "a reply that gives it to other Works alone is rejected.",
    "new": "",
    "run": "cargo test -p decomposer --lib system_prompt",
    "tests": [
      "system_prompt_says_who_owns_an_item"
    ]
  }
]
```

## Phase 2: Ask for owners and check them, corrected after the implementation audit

### Design decisions

- `crates/decomposer/src/owners.rs:is_metadata`: a paragraph in which every line is a bold label with a value of three words at most, such as "**Model:** opus". Such an item no longer makes its owner a builder of the phase. It still needs an owner itself.
- Three words, from the bold labels in the docs of the repos here: with a value that short, nearly all are metadata ("**Depends on:** Phase 1", "**Files:** `a`, `b`, `c`"). With a longer value they are often sentences.
- Only a paragraph counts, not a bullet. "- **Config:** add it" under a phase is a task.

### Deviations

- C1 of the audit, not disclosed before: the check of the success criteria took "**Model:** opus" for a part of the phase that can be built. A Work with that line alone was a builder, so `otto ci` exits 0 could go to the wrong Work again. Every phase of a `/plan:create` doc has such a line.

### Tradeoffs

- A task such as "**Task:** add the flag" as a paragraph of its own is taken for metadata vs a list of known labels: such a list would miss the next label. When a phase has nothing else, it has no builder, and its criteria are not checked.
- A metadata line with a longer value, such as a list of four files, still makes a builder.

### Open questions

None.

### Tests proven to fail

```bite
[
  {
    "break": "numbers with spaces around them cannot be read",
    "file": "crates/decomposer/src/owners.rs",
    "old": "last.trim().parse()",
    "new": "last.parse()",
    "run": "cargo test -p decomposer --lib plan_items",
    "tests": [
      "plan_items_with_an_owner_each_are_accepted"
    ]
  },
  {
    "break": "an item can be requirement and criterion of one Work",
    "file": "crates/decomposer/src/owners.rs",
    "old": "if owned.criteria.contains(&number) {",
    "new": "if number == 0 {",
    "run": "cargo test -p decomposer --lib plan_items",
    "tests": [
      "plan_items_listed_twice_by_a_work_are_one_criterion_or_one_requirement"
    ]
  },
  {
    "break": "no item is ever missing",
    "file": "crates/decomposer/src/owners.rs",
    "old": "!is_owned(n) && !is_background(n)",
    "new": "n == 0",
    "run": "cargo test -p decomposer --lib plan_items",
    "tests": [
      "plan_items_without_an_owner_are_rejected",
      "plan_items_left_out_three_times_stop_with_the_last_reason",
      "plan_items_left_out_are_repaired_from_the_last_reply"
    ]
  },
  {
    "break": "an item can have a Work and be background",
    "file": "crates/decomposer/src/owners.rs",
    "old": "numbers_of(&|n| is_owned(n) && is_background(n))",
    "new": "numbers_of(&|n| n == 0)",
    "run": "cargo test -p decomposer --lib plan_items",
    "tests": [
      "plan_items_of_a_work_and_the_background_are_rejected"
    ]
  },
  {
    "break": "a range that begins inside the list may end outside",
    "file": "crates/decomposer/src/owners.rs",
    "old": "if first == 0 || last > self.item_count {",
    "new": "if first > self.item_count {",
    "run": "cargo test -p decomposer --lib plan_items",
    "tests": [
      "plan_items_outside_the_list_are_rejected"
    ]
  },
  {
    "break": "a range from high to low is read as empty",
    "file": "crates/decomposer/src/owners.rs",
    "old": "(first <= last).then_some(first..=last)",
    "new": "Some(first..=last)",
    "run": "cargo test -p decomposer --lib plan_items",
    "tests": [
      "plan_items_in_an_unreadable_range_are_rejected"
    ]
  },
  {
    "break": "a blank reason or part counts",
    "file": "crates/decomposer/src/owners.rs",
    "old": "Some(text.trim()).filter(|t| !t.is_empty())",
    "new": "Some(text.trim())",
    "run": "cargo test -p decomposer --lib plan_items",
    "tests": [
      "plan_items_in_the_background_without_a_reason_are_rejected",
      "plan_items_with_several_owners_and_no_part_are_rejected"
    ]
  },
  {
    "break": "a table can be a criterion",
    "file": "crates/decomposer/src/owners.rs",
    "old": "ItemKind::Fence | ItemKind::Table | ItemKind::Quote",
    "new": "ItemKind::Fence | ItemKind::Quote",
    "run": "cargo test -p decomposer --lib plan_items",
    "tests": [
      "plan_items_that_are_blocks_are_rejected_as_criteria"
    ]
  },
  {
    "break": "everything can be background",
    "file": "crates/decomposer/src/owners.rs",
    "old": "if !items.iter().any(|i| is_owned(i.number)) {",
    "new": "if items.is_empty() {",
    "run": "cargo test -p decomposer --lib plan_items",
    "tests": [
      "plan_items_that_are_all_background_are_rejected"
    ]
  },
  {
    "break": "a quote that does not fit is added",
    "file": "crates/decomposer/src/owners.rs",
    "old": "message.len() + quote.len() > RETRY_ERROR_MAX_BYTES",
    "new": "message.len() > RETRY_ERROR_MAX_BYTES",
    "run": "cargo test -p decomposer --lib plan_items",
    "tests": [
      "plan_items_with_long_text_are_quoted_as_far_as_they_fit"
    ]
  },
  {
    "break": "the error in the prompt is cut in the middle of the numbers",
    "file": "crates/decomposer/src/prompt.rs",
    "old": "RETRY_ERROR_MAX_BYTES: usize = 2048",
    "new": "RETRY_ERROR_MAX_BYTES: usize = 1024",
    "run": "cargo test -p decomposer --lib plan_items",
    "tests": [
      "plan_items_missing_by_the_hundred_are_all_named_in_the_retry"
    ]
  },
  {
    "break": "the retry does not show the rejected reply",
    "file": "crates/decomposer/src/decompose.rs",
    "old": "failure.outcome, Some(tool_call.input))",
    "new": "failure.outcome, None)",
    "run": "cargo test -p decomposer --lib plan_items",
    "tests": [
      "plan_items_left_out_are_repaired_from_the_last_reply"
    ]
  },
  {
    "break": "the retry after an API error shows a reply",
    "file": "crates/decomposer/src/decompose.rs",
    "old": "\"llm_failed\", None)",
    "new": "\"llm_failed\", Some(serde_json::Value::Null))",
    "run": "cargo test -p decomposer --lib plan_items",
    "tests": [
      "plan_items_are_asked_for_again_after_an_api_error"
    ]
  },
  {
    "break": "the text of another item becomes the criterion",
    "file": "crates/decomposer/src/copy.rs",
    "old": "owned.criteria.iter().map(|number| &items[number - 1])",
    "new": "owned.criteria.iter().map(|number| &items[number - 2])",
    "run": "cargo test -p decomposer --lib plan_items",
    "tests": [
      "plan_items_can_be_the_only_criteria_of_a_work"
    ]
  },
  {
    "break": "the model sees the plan without numbers",
    "file": "crates/decomposer/src/decompose.rs",
    "old": "number_items(&plan.goal, &items)",
    "new": "number_items(&plan.goal, &[])",
    "run": "cargo test -p decomposer --lib plan_items",
    "tests": [
      "plan_items_reach_the_model_with_their_numbers"
    ]
  },
  {
    "break": "a single item gets a number",
    "file": "crates/decomposer/src/decompose.rs",
    "old": "items.len() > 1",
    "new": "!items.is_empty()",
    "run": "cargo test -p decomposer --lib plan_items",
    "tests": [
      "plan_items_are_not_asked_for_when_there_is_one"
    ]
  },
  {
    "break": "the old name of the prompt is read",
    "file": "crates/decomposer/src/prompt.rs",
    "old": "loader.render(\"decompose/work/rules.pmt\"",
    "new": "loader.render(\"decompose/work/system.pmt\"",
    "run": "cargo test -p decomposer --lib plan_items",
    "tests": [
      "plan_items_are_asked_for_despite_an_old_copy_of_the_prompts"
    ]
  },
  {
    "break": "the number is one line too late",
    "file": "crates/decomposer/src/items.rs",
    "old": "*i.lines.start() == index + 1",
    "new": "*i.lines.start() == index",
    "run": "cargo test -p decomposer --lib plan_items",
    "tests": [
      "plan_items_get_their_number_in_their_place",
      "plan_items_of_the_whitespace_plan_are_all_numbered"
    ]
  },
  {
    "break": "the last reply is cut like the error",
    "file": "crates/decomposer/src/prompt.rs",
    "old": ".map(ToString::to_string)",
    "new": ".map(|r| truncate_retry_error(&r.to_string()))",
    "run": "cargo test -p decomposer --lib user_message",
    "tests": [
      "user_message_shows_the_whole_last_reply_before_its_error"
    ]
  },
  {
    "break": "the rule about whole-repo commands is gone",
    "file": "crates/context/prompts/decompose/work/rules.pmt",
    "old": "The Work that builds the phase in which the command is listed is always one of them.",
    "new": "",
    "run": "cargo test -p decomposer --lib system_prompt",
    "tests": [
      "system_prompt_says_who_owns_an_item"
    ]
  },
  {
    "break": "the schema does not require a reason",
    "file": "crates/decomposer/src/tool.rs",
    "old": "\"required\": [\"items\", \"reason\"]",
    "new": "\"required\": [\"items\"]",
    "run": "cargo test -p decomposer --lib tool::",
    "tests": [
      "schema_asks_for_the_owner_of_every_plan_item"
    ]
  },
  {
    "break": "a reply has to name plan criteria",
    "file": "crates/decomposer/src/tool.rs",
    "old": "    #[serde(default)]\n    pub plan_criteria",
    "new": "    pub plan_criteria",
    "run": "cargo test -p decomposer --lib tool::",
    "tests": [
      "reply_without_the_plan_items_still_parses"
    ]
  },
  {
    "break": "the workspace tree is not in the prompt",
    "file": "crates/context/prompts/decompose/work/rules.pmt",
    "old": "{{tree}}",
    "new": "(see the repo)",
    "run": "cargo test -p context --lib loader",
    "tests": [
      "baked_only_renders_decompose_work_rules_with_tree"
    ]
  },
  {
    "break": "a retired prompt points to a file that does not exist",
    "file": "crates/context/src/loader.rs",
    "old": "Some(\"decompose/work/plan.pmt\")",
    "new": "Some(\"decompose/work/goal.pmt\")",
    "run": "cargo test -p context --lib loader",
    "tests": [
      "retired_prompt_is_reported_and_not_read"
    ]
  },
  {
    "break": "the warning does not name the new file",
    "file": "crates/loopr/src/daemon.rs",
    "old": "replaced_by = retired.replaced_by.unwrap_or(\"nothing\")",
    "new": "replaced_by = \"nothing\"",
    "run": "cargo test -p loopr --test daemon old_prompt_files",
    "tests": [
      "old_prompt_files_are_named_in_a_warning_at_daemon_start"
    ]
  },
  {
    "break": "several owners need no part",
    "file": "crates/decomposer/src/owners.rs",
    "old": ".count() > 1)",
    "new": ".count() > 99)",
    "run": "cargo test -p decomposer --lib plan_items",
    "tests": [
      "plan_items_with_several_owners_and_no_part_are_rejected"
    ]
  },
  {
    "break": "a goal can be background",
    "file": "crates/decomposer/src/owners.rs",
    "old": "is_background(i.number) && is_named_a_requirement(i, items)",
    "new": "is_background(i.number) && i.number == 0",
    "run": "cargo test -p decomposer --lib plan_items",
    "tests": [
      "plan_items_under_goals_non_goals_and_decisions_are_rejected_as_background"
    ]
  },
  {
    "break": "the lead-in above an item is not read",
    "file": "crates/decomposer/src/owners.rs",
    "old": "headings.chain(&item.context).any(",
    "new": "headings.chain(&[] as &[String]).any(",
    "run": "cargo test -p decomposer --lib plan_items",
    "tests": [
      "plan_items_under_goals_non_goals_and_decisions_are_rejected_as_background"
    ]
  },
  {
    "break": "a heading that only mentions a decision counts",
    "file": "crates/decomposer/src/owners.rs",
    "old": "QUALIFIERS.contains(w) || is_number(w)",
    "new": "!w.is_empty() || is_number(w)",
    "run": "cargo test -p decomposer --lib plan_items",
    "tests": [
      "plan_items_are_requirements_only_under_a_heading_that_says_so",
      "plan_items_under_goals_non_goals_and_decisions_are_rejected_as_background"
    ]
  },
  {
    "break": "the text that goes on behind the array is not read",
    "file": "crates/decomposer/src/tool.rs",
    "old": "Err(_) => serde_json::from_str(&format!(\"{{\\\"children\\\":{text}\")),",
    "new": "Err(e) => Err(e),",
    "run": "cargo test -p decomposer --lib ",
    "tests": [
      "reply_with_children_as_a_string_is_read_to_its_end",
      "plan_items_are_read_from_children_in_a_string_with_a_warning"
    ]
  },
  {
    "break": "the background beside the string is dropped",
    "file": "crates/decomposer/src/tool.rs",
    "old": "Ok(DecomposeResponse { children, ..rest })",
    "new": "Ok(DecomposeResponse { children, background: rest.background.into_iter().skip(9).collect() })",
    "run": "cargo test -p decomposer --lib reply_with",
    "tests": [
      "reply_with_only_the_array_as_a_string_keeps_the_background_beside_it"
    ]
  },
  {
    "break": "two lists of background are read as one",
    "file": "crates/decomposer/src/tool.rs",
    "old": "Err(e) if !input[\"background\"].is_null() => Err(e),",
    "new": "Err(e) if text.is_empty() => Err(e),",
    "run": "cargo test -p decomposer --lib reply_with",
    "tests": [
      "reply_with_a_string_that_is_not_whole_is_an_error"
    ]
  },
  {
    "break": "nobody is told that children came as a string",
    "file": "crates/decomposer/src/tool.rs",
    "old": "tracing::warn!(\n        text_chars",
    "new": "tracing::trace!(\n        text_chars",
    "run": "cargo test -p decomposer --lib plan_items",
    "tests": [
      "plan_items_are_read_from_children_in_a_string_with_a_warning"
    ]
  },
  {
    "break": "the judge looks for line 138 among the requirements",
    "file": "crates/decomposer/judge/owners.rs",
    "old": "is_at_walker(OTTO_CI_LINE, |w| &w.criteria)",
    "new": "is_at_walker(OTTO_CI_LINE, |w| &w.requirements)",
    "run": "cargo test -p decomposer --test live_plan_items",
    "tests": [
      "the_expected_owners_pass"
    ]
  },
  {
    "break": "a success criterion of a phase can go to other Works alone",
    "file": "crates/decomposer/src/owners.rs",
    "old": "w.owns(*n) && builds(w)",
    "new": "w.owns(*n)",
    "run": "cargo test -p decomposer --lib plan_items",
    "tests": [
      "plan_items_that_are_criteria_of_a_phase_are_rejected_at_other_works_alone"
    ]
  },
  {
    "break": "two criteria at the wrong Work excuse each other",
    "file": "crates/decomposer/src/owners.rs",
    "old": "tasks.iter().any(|i| work.owns(i.number))",
    "new": "tasks.iter().chain(&criteria).any(|i| work.owns(i.number))",
    "run": "cargo test -p decomposer --lib plan_items",
    "tests": [
      "plan_items_that_are_criteria_of_a_phase_are_rejected_at_other_works_alone"
    ]
  },
  {
    "break": "a phase that no Work builds is checked as well",
    "file": "crates/decomposer/src/owners.rs",
    "old": "(misplaced.is_empty(), builders.is_empty(), phase.last())",
    "new": "(misplaced.is_empty(), misplaced.is_empty(), phase.last())",
    "run": "cargo test -p decomposer --lib plan_items",
    "tests": [
      "plan_items_of_a_phase_that_has_only_criteria_can_be_split"
    ]
  },
  {
    "break": "the builder has to be the only owner",
    "file": "crates/decomposer/src/owners.rs",
    "old": "!owners.works.iter().any(|w| w.owns(*n) && builds(w))",
    "new": "!owners.works.iter().all(|w| !w.owns(*n) || builds(w))",
    "run": "cargo test -p decomposer --lib plan_items",
    "tests": [
      "plan_items_that_are_criteria_of_a_phase_can_go_to_any_work_that_builds_it"
    ]
  },
  {
    "break": "a heading does not have to be a phase",
    "file": "crates/decomposer/src/owners.rs",
    "old": "matches!(words.next(), Some(\"phase\" | \"step\"))",
    "new": "h.level > 0 || matches!(words.next(), Some(\"phase\" | \"step\"))",
    "run": "cargo test -p decomposer --lib plan_items",
    "tests": [
      "plan_items_that_are_criteria_of_a_phase_are_rejected_at_other_works_alone"
    ]
  },
  {
    "break": "the title of the plan can be a phase",
    "file": "crates/decomposer/src/owners.rs",
    "old": "(last >= title_count).then(",
    "new": "(last < item.headings.len()).then(",
    "run": "cargo test -p decomposer --lib plan_items",
    "tests": [
      "plan_items_that_are_criteria_outside_a_phase_can_go_to_any_work"
    ]
  },
  {
    "break": "there is only one retry",
    "file": "crates/decomposer/src/decompose.rs",
    "old": "MAX_DECOMPOSE_ATTEMPTS: u32 = 3",
    "new": "MAX_DECOMPOSE_ATTEMPTS: u32 = 2",
    "run": "cargo test -p decomposer --lib plan_items",
    "tests": [
      "plan_items_repaired_at_the_third_call_are_accepted",
      "plan_items_left_out_three_times_stop_with_the_last_reason"
    ]
  },
  {
    "break": "a blank brief is accepted",
    "file": "crates/decomposer/src/decompose.rs",
    "old": "if child.content.trim().is_empty() {",
    "new": "if child.title.is_empty() {",
    "run": "cargo test -p decomposer --lib blank_content",
    "tests": [
      "blank_content_every_time_errors_empty_brief"
    ]
  },
  {
    "break": "the rule about the criteria of a phase is gone",
    "file": "crates/context/prompts/decompose/work/rules.pmt",
    "old": "a reply that gives it to other Works alone is rejected.",
    "new": "",
    "run": "cargo test -p decomposer --lib system_prompt",
    "tests": [
      "system_prompt_says_who_owns_an_item"
    ]
  },
  {
    "break": "the model line of a phase makes a builder",
    "file": "crates/decomposer/src/owners.rs",
    "old": "filter(|i| !is_metadata(i))",
    "new": "filter(|i| i.number > 0)",
    "run": "cargo test -p decomposer --lib plan_items",
    "tests": [
      "plan_items_that_are_metadata_of_a_phase_do_not_make_a_builder",
      "plan_items_of_the_saved_plan_need_more_than_the_model_line_of_a_phase"
    ]
  },
  {
    "break": "a long value is metadata too",
    "file": "crates/decomposer/src/owners.rs",
    "old": "METADATA_MAX_WORDS: usize = 3",
    "new": "METADATA_MAX_WORDS: usize = 30",
    "run": "cargo test -p decomposer --lib plan_items",
    "tests": [
      "plan_items_that_are_metadata_of_a_phase_do_not_make_a_builder"
    ]
  },
  {
    "break": "one metadata line hides the task under it",
    "file": "crates/decomposer/src/owners.rs",
    "old": "item.text.lines().all(is_label_with_value)",
    "new": "item.text.lines().any(is_label_with_value)",
    "run": "cargo test -p decomposer --lib plan_items",
    "tests": [
      "plan_items_that_are_metadata_of_a_phase_do_not_make_a_builder"
    ]
  }
]
```

## Phase 3: Copy the items and make them binding, corrected after the implementation audit

### Design decisions

- `crates/decomposer/src/copy.rs:join_lines` puts a criterion, and the headings and context behind it, on one line. It trims the ends of each line and leaves the spaces inside alone.
- The comparison with the model's own criteria still ignores differences in spaces. Of two that differ only there, the numbered one with the plan's spaces stays.
- `agents/reviewer/user.pmt` is now `agents/reviewer/bundle.pmt`, with the same text. The old name is in `RETIRED_PROMPTS`: `crates/context/src/loader.rs`.
- Of the prompts of v0.7.24, the implementer's and the decomposer's both had new names already. The Director's `user.pmt` changed too and keeps its name: it has neither a brief nor items. An old copy of it hides the retry budget and the evidence labels, as before this doc. The researcher's did not change.
- `plan_text` plants an old copy of every retired name in the target, and checks that no prompt of the decomposer, the implementer or the reviewer comes from one.
- A parent bullet that is a criterion of the same Work is printed as `(criterion [4]) exit 1`: `copy.rs:copy_into_brief`. `copy.rs:parent_at` finds the number of the parent. It also tells two parents with the same words apart. Before, the children of the second stood under the first.
- The binding rule is unchanged. It speaks only of `(context)`, and the new mark is not that. The number leads to the criterion.

### Deviations

- M1 of the audit, not disclosed before: every run of spaces in a copied criterion became one space, also inside a command. The doc says word for word, and the notes told only of joined lines.
- M3 of the audit, not disclosed before: a target with an old copy of the reviewer's `user.pmt` showed the reviewer no Brief, without a warning. The new rule arrived and had nothing to act on. The doc renames only the system prompt.
- C3 of the audit: a parent bullet that the Work owned as a criterion stood in the brief as `(context)`, which the rule calls no requirement of this Work.

### Tradeoffs

- The number of a parent is looked up in `copy.rs` vs kept in `PlanItem.context`: the splitter stays as it is. A lead-in with the same words as an earlier item in the same place would point to that item, which says the same.

### Open questions

None.

### Tests proven to fail

```bite
[
  {
    "break": "an item loses its number in the brief",
    "file": "crates/decomposer/src/copy.rs",
    "old": "format!(\"[{number}]{gap}{}\", item.text)",
    "new": "format!(\"{gap}{}\", item.text)",
    "run": "cargo test -p decomposer --lib plan_items",
    "tests": [
      "plan_items_are_copied_into_the_brief_under_their_headings",
      "plan_items_are_copied_into_the_work_of_their_owner"
    ]
  },
  {
    "break": "the context of an item is not shown",
    "file": "crates/decomposer/src/copy.rs",
    "old": "for &(parent, text) in &context[shown..] {",
    "new": "for &(parent, text) in &context[context.len()..] {",
    "run": "cargo test -p decomposer --lib plan_items",
    "tests": [
      "plan_items_keep_a_parent_bullet_that_another_work_owns",
      "plan_items_are_copied_into_the_brief_under_their_headings"
    ]
  },
  {
    "break": "the other owners are not named",
    "file": "crates/decomposer/src/copy.rs",
    "old": "others.join(\", \")",
    "new": "others.len()",
    "run": "cargo test -p decomposer --lib plan_items",
    "tests": [
      "plan_items_with_several_owners_show_each_its_part_and_the_others"
    ]
  },
  {
    "break": "a sole owner is told to build only a part",
    "file": "crates/decomposer/src/copy.rs",
    "old": "filter(|_| !others.is_empty())",
    "new": "filter(|_| others.len() < 99)",
    "run": "cargo test -p decomposer --lib plan_items",
    "tests": [
      "plan_items_with_one_owner_show_no_part"
    ]
  },
  {
    "break": "a criterion loses its number",
    "file": "crates/decomposer/src/copy.rs",
    "old": "format!(\"[{}] {}{place}\", item.number, join_lines(&item.text))",
    "new": "format!(\"{}{place}\", join_lines(&item.text))",
    "run": "cargo test -p decomposer --lib plan_items",
    "tests": [
      "plan_items_are_copied_into_the_criteria_on_one_line_each",
      "plan_items_can_be_the_only_criteria_of_a_work"
    ]
  },
  {
    "break": "a criterion in the words of the model is there twice",
    "file": "crates/decomposer/src/copy.rs",
    "old": "one_line(&item.text) != one_line(text)",
    "new": "item.number > 0 || text.is_empty()",
    "run": "cargo test -p decomposer --lib plan_items",
    "tests": [
      "plan_items_in_the_words_of_the_model_are_one_criterion"
    ]
  },
  {
    "break": "every heading of level 1 is taken for the title",
    "file": "crates/decomposer/src/copy.rs",
    "old": "items.iter().all(|i|",
    "new": "items.iter().any(|i|",
    "run": "cargo test -p decomposer --lib plan_items",
    "tests": [
      "plan_items_keep_a_heading_of_level_1_that_is_a_section"
    ]
  },
  {
    "break": "the brief is the model's text alone",
    "file": "crates/decomposer/src/decompose.rs",
    "old": "Some(copy_into_brief(index, &response.children, &owners.works, items))",
    "new": "Some(copy_into_brief(index, &response.children, &owners.works, items)).map(|_| child.content.clone())",
    "run": "cargo test -p loopr --test plan_text",
    "tests": [
      "plan_text_reaches_both_agents_word_for_word"
    ]
  },
  {
    "break": "the rules of the two agents differ",
    "file": "crates/context/prompts/agents/reviewer/rules.pmt",
    "old": "Where the two conflict, \"From the Plan\" wins.",
    "new": "Where the two conflict, the decomposer wins.",
    "run": "cargo test -p context --lib system_prompt",
    "tests": [
      "both_system_prompts_carry_the_same_binding_rule"
    ]
  },
  {
    "break": "the implementer is not told what (context) marks",
    "file": "crates/context/prompts/agents/implementer/rules.pmt",
    "old": "A line marked `(context)` only explains the items under it: it is not a requirement of this Work.",
    "new": "",
    "run": "cargo test -p context --lib system_prompt",
    "tests": [
      "both_system_prompts_carry_the_same_binding_rule",
      "system_prompt_carries_the_binding_rule_word_for_word"
    ]
  },
  {
    "break": "the reviewer is told something else about (context)",
    "file": "crates/context/prompts/agents/reviewer/rules.pmt",
    "old": "it is not a requirement of this Work.",
    "new": "it is a requirement of this Work.",
    "run": "cargo test -p context --lib system_prompt",
    "tests": [
      "both_system_prompts_carry_the_same_binding_rule"
    ]
  },
  {
    "break": "an old copy of the reviewer's prompt is not reported",
    "file": "crates/context/src/loader.rs",
    "old": "(\"agents/reviewer/system.pmt\", Some(\"agents/reviewer/rules.pmt\"))",
    "new": "(\"agents/reviewer/older.pmt\", Some(\"agents/reviewer/rules.pmt\"))",
    "run": "cargo test -p loopr --test daemon old_prompt_files",
    "tests": [
      "old_prompt_files_are_named_in_a_warning_at_daemon_start"
    ]
  },
  {
    "break": "a criterion loses the spaces in its command",
    "file": "crates/decomposer/src/copy.rs",
    "old": "text.lines().map(str::trim)",
    "new": "text.split_whitespace().map(str::trim)",
    "run": "cargo test -p decomposer --lib plan_items",
    "tests": [
      "plan_items_keep_the_spaces_inside_a_line_of_a_criterion"
    ]
  },
  {
    "break": "a parent that is a criterion is only context",
    "file": "crates/decomposer/src/copy.rs",
    "old": "parent.filter(|p| owners[index].criteria.contains(p))",
    "new": "parent.filter(|p| *p == 0)",
    "run": "cargo test -p decomposer --lib plan_items",
    "tests": [
      "plan_items_point_to_a_parent_bullet_that_is_a_criterion_of_the_work",
      "plan_items_tell_parent_bullets_with_the_same_words_apart"
    ]
  },
  {
    "break": "two parents with the same words are one",
    "file": "crates/decomposer/src/copy.rs",
    "old": "take_while(|(a, b)| a == b)",
    "new": "take_while(|(a, b)| a.1 == b.1)",
    "run": "cargo test -p decomposer --lib plan_items",
    "tests": [
      "plan_items_tell_parent_bullets_with_the_same_words_apart"
    ]
  },
  {
    "break": "an old copy of the reviewer's message hides the brief",
    "file": "crates/context/src/implementer.rs",
    "old": "\"agents/reviewer/bundle.pmt\"",
    "new": "\"agents/reviewer/user.pmt\"",
    "run": "cargo test -p loopr --test plan_text",
    "tests": [
      "plan_text_reaches_both_agents_word_for_word"
    ]
  },
  {
    "break": "the old name of the reviewer's message is still read",
    "file": "crates/context/src/loader.rs",
    "old": "(\"agents/reviewer/user.pmt\", Some(\"agents/reviewer/bundle.pmt\"))",
    "new": "(\"agents/reviewer/older.pmt\", Some(\"agents/reviewer/bundle.pmt\"))",
    "run": "cargo test -p loopr --test daemon old_prompt_files",
    "tests": [
      "old_prompt_files_are_named_in_a_warning_at_daemon_start"
    ]
  }
]
```

## Phase 4: Show the background and the reason of a stall, corrected after the implementation audit

### Design decisions

- A restart empties the background of an active Plan without Works before it decomposes it again: `crates/loopr/src/daemon/startup.rs:startup_reconcile_directors`, through `handler.rs:forget_background`. So a failed write of the new list, or a failed decomposition, leaves "not recorded".
- When the old list cannot be cleared, the daemon warns and does not decompose the Plan until the next start. If it went on, Works would start under a list that is not theirs.
- `BackgroundItem.context` has the lead-ins and parent bullets: `crates/domain/src/background.rs`. `show` prints the field, and `summary.md` prints one "Under:" line each.
- `crates/loopr/src/transport/handler.rs:save_and_start_works` reads the status of the Plan right before the Works are saved, and again before anything starts. When the Plan is not active, the stage in the trace ends with an error that names the status.

### Deviations

- M2 of the audit, not disclosed before: after a restart, the background of a lost decomposition could pass for the current one. Only the revival cleared it. The doc says that a failed write looks like "not recorded".
- C2 of the audit, not disclosed before: a background item had its headings and not its lead-in or parent bullets. "a cache" under "Rejected ideas, never build these:" was shown as "a cache". The doc names only the headings for this list, and says elsewhere that every item keeps its context.
- D3 of the audit: a Plan that was abandoned between the write of the background and that of the Works still got its Works, and they started. The earlier section gave the write of the background as the limit.

### What is left of the window

- **Between the last read and the start:** a Plan that is ended after the second read still starts its first Works and its Director. In between there are only the partition of the Works and the locks of the task pools, and no model call.
- **After the start:** ending a Plan stops neither its Implementers nor its Director. That is older than this doc and an open question of the earlier section.
- **Between the first read and the write of the Works:** the Works of an ended Plan can be saved. The second read finds that, and they stay `Pending`.
- A Plan that the operator stalls in that last gap has saved Works that never started. After a revival nothing starts them by itself: the Director is asked, and can order it with `assign_work`. A restart of the daemon starts them as well.

### Tradeoffs

- `context` of a background item has a default in serde, so that a store of an earlier build of this branch loads. No release has written such a row.
- The second read is tested by holding the lock of the process snapshot, which the code takes between the two steps. The first one is tested through `save_and_start_works`, because nothing can be held between the two writes.

### Open questions

None.

### Tests proven to fail

```bite
[
  {
    "break": "the reason stays when the Plan is active again",
    "file": "crates/domain/src/plan.rs",
    "old": "if target == PlanStatus::Active {",
    "new": "if target == PlanStatus::Pending {",
    "run": "cargo test -p domain --test plan",
    "tests": [
      "plan_loses_its_stalled_reason_only_when_it_is_active_again"
    ]
  },
  {
    "break": "a second stall replaces the reason",
    "file": "crates/domain/src/plan.rs",
    "old": "if result != Transition::Unchanged {\n            self.stalled_reason",
    "new": "if result != Transition::Override {\n            self.stalled_reason",
    "run": "cargo test -p domain --test plan",
    "tests": [
      "plan_stall_keeps_the_first_reason"
    ]
  },
  {
    "break": "a refused stall leaves its reason",
    "file": "crates/domain/src/plan.rs",
    "old": "let result = self.transition(PlanStatus::Stalled, role)?;",
    "new": "self.stalled_reason = Some(reason.clone());\n        let result = self.transition(PlanStatus::Stalled, role)?;",
    "run": "cargo test -p domain --test plan",
    "tests": [
      "plan_stall_that_is_refused_leaves_no_reason"
    ]
  },
  {
    "break": "a row has to have the reason",
    "file": "crates/domain/src/plan.rs",
    "old": "#[serde(default)]\n    pub stalled_reason",
    "new": "#[serde(deserialize_with = \"Deserialize::deserialize\")]\n    pub stalled_reason",
    "run": "cargo test -p domain --test plan",
    "tests": [
      "plan_row_without_background_and_reason_loads"
    ]
  },
  {
    "break": "the store cannot read an old row",
    "file": "crates/domain/src/plan.rs",
    "old": "#[serde(default)]\n    pub stalled_reason",
    "new": "#[serde(deserialize_with = \"Deserialize::deserialize\")]\n    pub stalled_reason",
    "run": "cargo test -p store --test plans",
    "tests": [
      "an_old_row_without_background_and_stalled_reason_loads"
    ]
  },
  {
    "break": "the background is not written",
    "file": "crates/domain/src/plan.rs",
    "old": "#[serde(default)]\n    pub background",
    "new": "#[serde(default, skip_serializing)]\n    pub background",
    "run": "cargo test -p store --test plans",
    "tests": [
      "background_and_stalled_reason_survive_a_reopened_store"
    ]
  },
  {
    "break": "the decomposer keeps the background to itself",
    "file": "crates/decomposer/src/decompose.rs",
    "old": "background: background.collect(),",
    "new": "background: background.take(0).collect(),",
    "run": "cargo test -p decomposer --lib plan_items",
    "tests": [
      "plan_items_that_nobody_owns_are_returned_with_place_and_reason"
    ]
  },
  {
    "break": "a goal with one item is its own background",
    "file": "crates/decomposer/src/decompose.rs",
    "old": "background: background.collect(),",
    "new": "background: background\n            .chain(items.is_empty().then(|| BackgroundItem {\n                number: 1,\n                text: plan.goal.clone(),\n                headings: Vec::new(),\n                context: Vec::new(),\n                reason: String::new(),\n            }))\n            .collect(),",
    "run": "cargo test -p decomposer --lib plan_items",
    "tests": [
      "plan_items_leave_no_background_when_there_is_one"
    ]
  },
  {
    "break": "the summary shows \"not recorded\" as none",
    "file": "crates/loopr/src/summary/plan.rs",
    "old": "None => s.push_str(\"Not recorded.\\n\"),",
    "new": "None => s.push_str(\"None. Every item of the plan has a Work.\\n\"),",
    "run": "cargo test -p loopr --lib summary::plan",
    "tests": [
      "render_plan_tells_no_background_from_one_that_is_not_recorded"
    ]
  },
  {
    "break": "the text of a background item is not quoted",
    "file": "crates/loopr/src/summary/plan.rs",
    "old": "\"  > {line}\"",
    "new": "\"  {line}\"",
    "run": "cargo test -p loopr --lib summary::plan",
    "tests": [
      "render_plan_lists_the_background_with_place_and_reason"
    ]
  },
  {
    "break": "a stall without a reason is not mentioned",
    "file": "crates/loopr/src/summary/plan.rs",
    "old": "(None, PlanStatus::Stalled) => Some(\"Not recorded.\"),",
    "new": "(None, PlanStatus::Stalled) => None,",
    "run": "cargo test -p loopr --lib summary::plan",
    "tests": [
      "render_plan_says_why_it_stalled"
    ]
  },
  {
    "break": "the background is dropped before the write",
    "file": "crates/loopr/src/transport/handler.rs",
    "old": "plan.background = Some(background.clone());",
    "new": "plan.background = Some(background.clone()).filter(|_| false);",
    "run": "cargo test -p loopr --lib background",
    "tests": [
      "the_background_is_saved_with_the_works",
      "works_that_cannot_be_saved_stall_a_plan_that_has_its_background"
    ]
  },
  {
    "break": "an abandoned Plan still gets its background",
    "file": "crates/loopr/src/transport/handler.rs",
    "old": "Ok(plan) if plan.status == domain::PlanStatus::Active => plan,",
    "new": "Ok(plan) if plan.status != domain::PlanStatus::Draft => plan,",
    "run": "cargo test -p loopr --lib background",
    "tests": [
      "a_plan_abandoned_during_the_decomposition_gets_nothing"
    ]
  },
  {
    "break": "an abandoned Plan still gets its Works",
    "file": "crates/loopr/src/transport/handler.rs",
    "old": "Ok(current) if current.status == domain::PlanStatus::Active => {",
    "new": "Ok(current) if current.status != domain::PlanStatus::Draft => {",
    "run": "cargo test -p loopr --lib background",
    "tests": [
      "a_plan_abandoned_during_the_decomposition_gets_nothing"
    ]
  },
  {
    "break": "a background that cannot be saved stops the Plan",
    "file": "crates/loopr/src/transport/handler.rs",
    "old": "the Plan goes on without it\");\n                return;",
    "new": "the Plan goes on without it\");\n                ctx.shutting_down.store(true, std::sync::atomic::Ordering::Relaxed);\n                return;",
    "run": "cargo test -p loopr --lib background",
    "tests": [
      "a_plan_whose_background_cannot_be_saved_still_starts"
    ]
  },
  {
    "break": "the trace does not have the background",
    "file": "crates/loopr/src/transport/handler.rs",
    "old": "stage.output(\"background\", &background);",
    "new": "stage.output(\"other\", &background);",
    "run": "cargo test -p loopr --lib background",
    "tests": [
      "a_plan_whose_background_cannot_be_saved_still_starts"
    ]
  },
  {
    "break": "a revived Plan shows the background of the lost decomposition",
    "file": "crates/loopr/src/transport/handler.rs",
    "old": "        plan.background = None;",
    "new": "        plan.background = plan.background.take();",
    "run": "cargo test -p loopr --lib background",
    "tests": [
      "works_that_cannot_be_saved_stall_a_plan_that_has_its_background"
    ]
  },
  {
    "break": "a stall by the operator has no reason",
    "file": "crates/loopr/src/transport/handler.rs",
    "old": "let persisted = if target_status == domain::PlanStatus::Stalled {",
    "new": "let persisted = if target_status == domain::PlanStatus::Draft {",
    "run": "cargo test -p loopr --lib background",
    "tests": [
      "a_stall_by_the_operator_has_a_reason_until_the_plan_is_active_again"
    ]
  },
  {
    "break": "the operator's stall replaces an earlier reason",
    "file": "crates/domain/src/plan.rs",
    "old": "if result != Transition::Unchanged {\n            self.stalled_reason",
    "new": "if result != Transition::Override {\n            self.stalled_reason",
    "run": "cargo test -p loopr --lib background",
    "tests": [
      "an_operator_stall_does_not_replace_the_reason_of_an_earlier_one"
    ]
  },
  {
    "break": "a failed decomposition leaves no error",
    "file": "crates/loopr/src/transport/handler.rs",
    "old": "format!(\"the decomposition failed: {e}\")",
    "new": "\"the decomposition failed\".to_string()",
    "run": "cargo test -p loopr --test plan_background",
    "tests": [
      "the_operator_reads_why_a_plan_stalled_and_what_is_background"
    ]
  },
  {
    "break": "the Director's stall does not reach the summary",
    "file": "crates/loopr/src/transport/handler.rs",
    "old": "store: Arc::clone(&ctx.summary_fanout),",
    "new": "store: Arc::clone(&ctx.store),",
    "run": "cargo test -p loopr --test plan_background",
    "tests": [
      "the_operator_reads_why_a_plan_stalled_and_what_is_background"
    ]
  },
  {
    "break": "the Director leaves no reason",
    "file": "crates/agents/src/director.rs",
    "old": "format!(\"the Director stopped: {reason}\")",
    "new": "String::new()",
    "run": "cargo test -p agents --lib run_director_need_help",
    "tests": [
      "run_director_need_help_exits_immediately"
    ]
  },
  {
    "break": "plan create does not name the show command",
    "file": "crates/loopr/src/lib.rs",
    "old": "`loopr show {}` lists",
    "new": "`loopr plans {}` lists",
    "run": "cargo test -p loopr --test smoke plan_on_tempdir_creates_and_prints_plan",
    "tests": [
      "plan_on_tempdir_creates_and_prints_plan"
    ]
  },
  {
    "break": "a Plan whose background was saved is not read again before its Works are",
    "file": "crates/loopr/src/transport/handler.rs",
    "old": "    if !still_active(ctx, &mut plan, &mut stage).await {\n        return;\n    }\n    let count",
    "new": "    let count",
    "run": "cargo test -p loopr --lib background",
    "tests": [
      "a_plan_abandoned_after_its_background_is_saved_gets_no_works"
    ]
  },
  {
    "break": "a Plan whose Works were saved is not read again before they start",
    "file": "crates/loopr/src/transport/handler.rs",
    "old": "    if !still_active(ctx, &mut plan, &mut stage).await {\n        return;\n    }\n    stage.succeed();",
    "new": "    stage.succeed();",
    "run": "cargo test -p loopr --lib background",
    "tests": [
      "a_plan_abandoned_after_its_works_are_saved_starts_none"
    ]
  },
  {
    "break": "a restart keeps the background of the lost decomposition",
    "file": "crates/loopr/src/daemon/startup.rs",
    "old": "crate::transport::handler::forget_background(ctx, &mut plan).await",
    "new": "Ok::<(), String>(())",
    "run": "cargo test -p loopr --test director_reconcile restart_",
    "tests": [
      "restart_shows_no_old_background_when_the_new_one_cannot_be_saved",
      "restart_shows_no_old_background_when_the_decomposition_fails"
    ]
  },
  {
    "break": "a restart goes on when the old background cannot be cleared",
    "file": "crates/loopr/src/daemon/startup.rs",
    "old": "the Plan waits for the next start\");\n                continue;",
    "new": "the Plan waits for the next start\");",
    "run": "cargo test -p loopr --test director_reconcile restart_",
    "tests": [
      "restart_waits_when_the_old_background_cannot_be_cleared"
    ]
  },
  {
    "break": "the second decomposition does not save its background",
    "file": "crates/loopr/src/transport/handler.rs",
    "old": "plan.background = Some(background.clone());",
    "new": "plan.background = Some(background.clone()).filter(|_| false);",
    "run": "cargo test -p loopr --test director_reconcile restart_",
    "tests": [
      "restart_replaces_the_background_of_a_lost_decomposition"
    ]
  },
  {
    "break": "the decomposer drops the lead-in of a background item",
    "file": "crates/decomposer/src/decompose.rs",
    "old": "context: item.context.clone(),",
    "new": "context: Vec::new(),",
    "run": "cargo test -p decomposer --lib plan_items",
    "tests": [
      "plan_items_that_nobody_owns_keep_their_lead_in_and_parent"
    ]
  },
  {
    "break": "the summary does not show the lead-in",
    "file": "crates/loopr/src/summary/plan.rs",
    "old": "for text in &item.context {",
    "new": "for text in item.context.iter().take(0) {",
    "run": "cargo test -p loopr --lib summary::plan",
    "tests": [
      "render_plan_lists_the_background_with_place_and_reason"
    ]
  },
  {
    "break": "the lead-in is not written",
    "file": "crates/domain/src/background.rs",
    "old": "#[serde(default)]",
    "new": "#[serde(default, skip_serializing)]",
    "run": "cargo test -p store --test plans",
    "tests": [
      "background_and_stalled_reason_survive_a_reopened_store"
    ]
  }
]
```
