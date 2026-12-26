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
