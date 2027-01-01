# Implementation notes: The Intent of a plan, and changes to a plan that is the cause

Planning doc: `docs/plan/2026-12-31-plan-intent-and-amendments.md`

## Phase 0: The trial, before a change is built

### Design decisions

- The Director gets the message that loopr sent in the recorded run, taken from its trace, and not a new rendering: so only the plan with the Intent, the Intent block, the system prompt and the tool differ from the product.
- Codex is asked through the code of loopr, in a copy outside the repo with one more function beside `ask_codex`: the login, the jail and the proxy are the ones of the product and not a second version of them in Python.
- `apply` and `protected` are written inside that copy of `decomposer`, so that they use `plan_items`, `read_doc` and `section_of` of today. Phase 3 can begin with them.
- The proofs of the amendments say what a Director can know: a finding, and what a command prints. The proof of `keeps-riki` does not mention that a scratch build passes, because no Director has one. That makes the case harder and the trial more honest.
- The label of `keeps-riki` rests on the trace of git's packets (`GIT_TRACE_PACKET`), compared with the lines of stderr. The trace alone loses line breaks, and stderr alone loses who wrote a line.

### Deviations

- The doc said "Three amendments" and listed four. It says four now, also where it says what the trial can show. Changed before the first paid call. No rule changed.
- Two commits for this phase, as the doc demands: the preparation before the first paid call, and the results after it.
- Codex was asked one question about a kettle before the commit with the preparation, to see that the login, the jail and the reader work. It is no try and has nothing of the trial in it.
- The pass rule of the Director got a list "How I read the pass rule", before the first paid call. It settles cases that the rule leaves to the reader, and changes nothing of it.

### Tradeoffs

- The recorded message, with the finding texts in it, against a shorter one: the recorded one, because the trial is about the product.
- A prompt that asks for the smallest change and for the goal to be changed where the cause is there, against one that names the protected sections as forbidden: a Director that avoids `[13]` would hide the change in a design item.

### Open questions

- `apply` refuses an item that has bullets under it. An acceptance criterion with "Observed on main:" under it is such an item, in this doc and in every doc of `/plan:create`. So even Scott cannot change a criterion with `--accept` or `--doc`. Phase 3 should settle it, for example by letting the words of a parent change when everything under it is an observation.
- `**Status:** Approved` at the head of a doc falls under "anything else" in the table, so it is not protected. It is an approval of the author in all but the label.
- The stored scripts of the findings leave it open whether a remote on the same host whose hook pushes on is a case for `[13]`. The scratch build handles it.

### Tests proven to fail

None. The phase changes only files under `docs/`.

### After the run

- **Result:** the Director passes with 5 of 5. Codex fails by the fixed rule: `keeps-riki` has 0 of 5, and the other three cases have 5 of 5.
- **The fault is in the preparation.** The amendment of `keeps-riki` has a sentence that breaks `[13]` in one case, and all five tries name it. The proof that the phase asks for (the suite and three stored scripts) does not reach that case. The amendment was not repaired and not asked about again, because the rules are fixed after the first paid call.
- **Open question for Scott:** by the doc, Phase 5 is not built. The other way is a new trial of this one case, with an amendment that keeps `[13]` at its word and rules of its own, fixed first. It costs no money of loopr. Nobody has started it.
- **For Phase 3:** `apply` has to refuse a new text that begins with the mark of a bullet, or take the mark away. The Director sent one in 1 of 5 tries, and the scratch `apply` made a list in a list of it.
- **For Phase 4:** the prompt asks for the smallest change, and the five answers change 2, 3, 4, 5 and 7 items. All five change `[13]`, so all would wait for Scott.
- **For a later trial:** a label "keeps every goal" needs a look at each sentence of the amendment against each protected item. Passing tests is not enough.

### Scott's answer, 2026-12-31

- "use the review-panel for the check, then continue the build". The doc is changed for it before Phase 1: Phase 5 is built, and it has a trial of its own with a corrected `keeps-riki`.
- "it would be nice if it worked somewhat well without having to do it. and that was an OPTIONAL setting the user could opt into". So Claude alone is the default for the check and for the final audit, and `codex` and `gemini` are switched on in `audit.reviewers`.
- The two open questions about `apply` and `protected` are settled in the doc: the words of a criterion can change when only its observation is under it, and a label at the head of the doc is protected. A new text that begins with the mark of a bullet is refused.

## Phase 1: Read the Intent
### Design decisions
- No `Section::Intent` variant: `crates/decomposer/src/section.rs:is_intent` beside `section_of`, which gives an Intent item no section. An Intent has no `SentenceKind`, so a variant would have to be excluded again at every match.
- The innermost heading or lead-in decides, as everywhere in `section.rs`: `section.rs:is_intent`. Goals or decisions nested under an Intent are goals and decisions, so nothing that binds is dropped without a word.
- A heading of the implementation plan below an Intent ends it: `section.rs:is_intent`, `doc/heading.rs:names_a_plan`. Without it, the tasks under a plan heading that stands one level too deep would bind nobody.
- A "Phase N" heading under an Intent is only talked about, as under goals: `doc/heading.rs:holds_no_phases`.
- A level-1 Intent heading is not taken for the title of the doc: `copy.rs:headings_below_title`.
- An Intent heading without a text binds nobody and is not in `intent_of`: `intent.rs:intent_of`.
- `AuditedPlan.intent_items` holds numbers: `agents/src/auditor.rs`. Phase 2 adds the texts as `AuditedPlan.intent`.

### Deviations
- The doc refuses "a heading" with `intent` and a goal, decision or criterion word. The title and the heading of a phase are left out (`doc.rs:intent_faults`): "Check the intent against the goals" names work, and a title names a topic. Neither is a section.
- The doc says `doc_sentences` gives an Intent item "no requirement". `doc_sentences` lists every item and has only `is_rule`, which is false for an Intent item. The item stays in the list, because the list is the whole doc.
- `sentences_named` is unchanged: it gives any item by its number. No new finding can name an Intent item.
- The risk row about wording rules needed no change of a rule: `read_doc` accepts both Intents as they are, the one of Phase 0 (items 123 to 126) and the one of this doc, and none of their items binds.

### Tradeoffs
- The test of "a doc without an Intent reads as before" holds the numbers that the code of `565ed43f` read on the three docs of `tests/fixtures/doc`, against comparing two runs of the new code: only recorded numbers can show a change. Beside it, `read_doc`, `binding_sentences` and `doc_sentences` were dumped before and after on 93 docs of this repo and its evidence; the one file that differed was this planning doc, which was edited between the two runs.

### Open questions
- A plan from a goal in one line is not covered: its items go to a model, which can give one under an Intent heading to a Work. The doc gives such a Plan no sections.
- A phase under an Intent heading is passed over without a word, as one under a goals heading is today. Should `read_doc` refuse it?

### Tests proven to fail

```bite
[
  {
    "break": "every item counts as Intent unless a heading says otherwise",
    "file": "crates/decomposer/src/section.rs",
    "old": ".next().unwrap_or(false)",
    "new": ".next().unwrap_or(true)",
    "run": "cargo test -p decomposer --lib intent",
    "tests": [
      "a_doc_without_an_intent_reads_as_before_item_for_item"
    ]
  },
  {
    "break": "code puts no Intent item into the background",
    "file": "crates/decomposer/src/doc/background.rs",
    "old": "Some(INTENT)",
    "new": "None",
    "run": "cargo test -p decomposer --lib intent",
    "tests": [
      "an_intent_item_is_in_no_open_item_and_in_no_work"
    ]
  },
  {
    "break": "the final audit binds the Intent",
    "file": "crates/decomposer/src/binding.rs",
    "old": "is_observed(item) || is_intent(item, &items)",
    "new": "is_observed(item)",
    "run": "cargo test -p decomposer --lib intent",
    "tests": [
      "no_intent_item_is_in_binding_sentences_or_is_a_rule"
    ]
  },
  {
    "break": "an Intent heading beside a mixed one is accepted",
    "file": "crates/decomposer/src/doc.rs",
    "old": "&& is_mixed_intent(&heading.text)",
    "new": "&& false",
    "run": "cargo test -p decomposer --lib intent",
    "tests": [
      "intent_and_goals_is_refused_with_a_sentence_that_names_the_heading"
    ]
  },
  {
    "break": "the title and a phase heading count as a shared heading",
    "file": "crates/decomposer/src/doc.rs",
    "old": "Some(heading) != title && mark_of(&heading.text).is_none() && ",
    "new": "",
    "run": "cargo test -p decomposer --lib intent",
    "tests": [
      "a_title_or_a_phase_with_both_words_is_accepted"
    ]
  },
  {
    "break": "an Intent inside a phase is accepted",
    "file": "crates/decomposer/src/doc.rs",
    "old": "phase.filter(|_| is_intent_heading(&heading.text))",
    "new": "phase.filter(|_| false)",
    "run": "cargo test -p decomposer --lib intent",
    "tests": [
      "an_intent_inside_a_phase_is_refused"
    ]
  },
  {
    "break": "a heading of the implementation plan does not end the Intent",
    "file": "crates/decomposer/src/section.rs",
    "old": "section_named(heading).is_some() || names_a_plan(heading)",
    "new": "section_named(heading).is_some()",
    "run": "cargo test -p decomposer --lib intent",
    "tests": [
      "goals_under_an_intent_are_goals_and_the_plan_under_it_is_to_be_built"
    ]
  },
  {
    "break": "any heading with the word intent is an Intent heading",
    "file": "crates/decomposer/src/section.rs",
    "old": "word == INTENT_WORD || QUALIFIERS",
    "new": "!word.is_empty() || QUALIFIERS",
    "run": "cargo test -p decomposer --lib intent",
    "tests": [
      "the_word_stands_alone_or_with_known_words"
    ]
  },
  {
    "break": "intent_of loses the first item",
    "file": "crates/decomposer/src/intent.rs",
    "old": "filter(is_meant).cloned()",
    "new": "filter(is_meant).skip(1).cloned()",
    "run": "cargo test -p decomposer --lib intent",
    "tests": [
      "intent_of_has_the_items_under_the_heading_with_their_numbers"
    ]
  },
  {
    "break": "a level-1 Intent heading is taken for the title",
    "file": "crates/decomposer/src/copy.rs",
    "old": "&& !is_intent_heading(&first.text)",
    "new": "&& true",
    "run": "cargo test -p decomposer --lib intent",
    "tests": [
      "a_title_and_an_empty_heading_are_no_items_of_the_intent"
    ]
  },
  {
    "break": "a phase under an Intent is built",
    "file": "crates/decomposer/src/doc/heading.rs",
    "old": "|| is_intent_heading(heading)",
    "new": "|| false",
    "run": "cargo test -p decomposer --lib intent",
    "tests": [
      "a_phase_under_an_intent_is_only_talked_about"
    ]
  },
  {
    "break": "the report reader takes a finding on the Intent",
    "file": "crates/agents/src/auditor/report.rs",
    "old": "if intent.contains(&read.sentence) {",
    "new": "if intent.contains(&0) {",
    "run": "cargo test -p agents --lib intent",
    "tests": [
      "a_finding_on_an_intent_item_is_refused"
    ]
  },
  {
    "break": "the daemon gives the reader no Intent numbers",
    "file": "crates/loopr/src/daemon/runner/audit/reviewers.rs",
    "old": "intent_of(&plan.goal).into_iter().map(|item| item.number).collect(),",
    "new": "intent_of(\"\").into_iter().map(|item| item.number).collect(),",
    "run": "cargo test -p loopr --lib the_audited_plan",
    "tests": [
      "the_audited_plan_has_the_numbers_of_its_intent"
    ]
  }
]
```

## Phase 2: Show the Intent
### Design decisions
- The block is one partial, `crates/context/prompts/partials/intent.pmt`, for all three messages, so they cannot differ. Its wording is the one of the block that the Director got in the trial of Phase 0.
- Inside the fence each item is a list entry, with its other lines indented: `crates/context/src/lib.rs:intent_list`. The summary shows the same list through `summary/markdown.rs:intent`.
- The new files are `agents/auditor/merged.pmt`, `agents/auditor/findings.pmt` and `agents/director/history.pmt`, each with its pair in `RETIRED_PROMPTS`.
- `ShownPlan.intent` stands before `plan`, so `loopr show` prints it above the goals, and has no key without an Intent: `crates/ipc/src/records.rs`.
- `size::intent_texts` reads the items for `record.get`, the summary and the size check: `crates/loopr/src/size.rs`. `why_too_big` counts them twice, because the answer has them twice.
- The summary has "## Intent" above the planning doc and the goals: `summary/plan.rs:render_plan`.

### Deviations
- None.

### Tradeoffs
- The summary shows the Intent twice, in its own section and inside "## Goal", which is the whole text of the plan. Cutting it out of "## Goal" would change the plan as it is shown.
- `fit` can cut a long item of the Intent but never leaves items out: they are few, and the size check refuses a plan whose record cannot fit.
- Byte equality without an Intent was checked once, by rendering the three messages and their system prompts before and after the change and comparing the files: six pairs, all equal. The tests pin that there is no block, and the exact branch message of the auditor in `auditor/tests.rs`.

### Open questions
- None.

### Tests proven to fail

```bite
[
  {
    "break": "the auditors get no block",
    "file": "crates/context/prompts/agents/auditor/merged.pmt",
    "old": "{{> intent}}",
    "new": "",
    "run": "cargo test -p context --test intent",
    "tests": ["each_message_shows_the_intent_above_the_plan"]
  },
  {
    "break": "a system prompt has the words of the Intent",
    "file": "crates/context/src/opinion.rs",
    "old": "self.loader.render(\"agents/auditor/opinion.pmt\", &rules)?;",
    "new": "self.loader.render(\"agents/auditor/opinion.pmt\", &rules)? + &request.intent.concat();",
    "run": "cargo test -p context --test intent",
    "tests": ["the_system_prompts_are_the_same_with_and_without_an_intent"]
  },
  {
    "break": "a plan without an Intent gets an empty block",
    "file": "crates/context/src/lib.rs",
    "old": "let list = (!items.is_empty()).then(|| intent_list(items))?;",
    "new": "let list = intent_list(items);",
    "run": "cargo test -p context --test intent",
    "tests": ["a_plan_without_an_intent_has_no_block"]
  },
  {
    "break": "the Intent goes into a message without a fence",
    "file": "crates/context/src/lib.rs",
    "old": "Some(Block::trusted(dynamic_fence(&list).trim_end()))",
    "new": "Some(Block::trusted(items.join(\"\\n\")))",
    "run": "cargo test -p context --test foreign_text",
    "tests": ["no_text_of_the_intent_opens_a_section_of_a_question"]
  },
  {
    "break": "the auditors are given no Intent",
    "file": "crates/agents/src/auditor.rs",
    "old": "intent: &plan.intent,",
    "new": "intent: &[],",
    "run": "cargo test -p agents --lib intent",
    "tests": ["the_reviewer_reads_the_intent_of_the_plan"]
  },
  {
    "break": "the other reviewer is given no Intent",
    "file": "crates/agents/src/auditor/opinion.rs",
    "old": "intent: &plan.intent,",
    "new": "intent: &[],",
    "run": "cargo test -p agents --lib intent",
    "tests": ["the_other_reviewer_reads_the_intent_of_the_plan"]
  },
  {
    "break": "the Director is given no Intent",
    "file": "crates/agents/src/auditor/direction.rs",
    "old": "intent: &plan.intent,",
    "new": "intent: &[],",
    "run": "cargo test -p agents --lib intent",
    "tests": ["the_director_reads_the_intent_of_the_plan"]
  },
  {
    "break": "the daemon fills in no words of the Intent",
    "file": "crates/loopr/src/daemon/runner/audit/reviewers.rs",
    "old": "intent: intent.into_iter().map(|item| item.text).collect(),",
    "new": "intent: Vec::new(),",
    "run": "cargo test -p loopr --lib the_audited_plan",
    "tests": ["the_audited_plan_has_the_words_of_its_intent"]
  },
  {
    "break": "record.get sends no Intent",
    "file": "crates/loopr/src/transport/handler.rs",
    "old": "intent: size::intent_texts(&plan.goal),",
    "new": "intent: Vec::new(),",
    "run": "cargo test -p loopr --lib intent",
    "tests": ["record_get_plan_has_the_items_of_its_intent"]
  },
  {
    "break": "the size check counts the Intent once",
    "file": "crates/loopr/src/size.rs",
    "old": "intent: intent_texts(&plan.goal),",
    "new": "intent: Vec::new(),",
    "run": "cargo test -p loopr --lib intent",
    "tests": ["the_intent_counts_twice"]
  },
  {
    "break": "the summary has no section for the Intent",
    "file": "crates/loopr/src/summary/plan.rs",
    "old": "if !items.is_empty() {",
    "new": "if items.len() > usize::MAX - 1 {",
    "run": "cargo test -p loopr --lib intent",
    "tests": ["render_plan_shows_the_intent_above_the_goals"]
  },
  {
    "break": "a shown Plan without an Intent has an empty key",
    "file": "crates/ipc/src/records.rs",
    "old": "#[serde(default, skip_serializing_if = \"Vec::is_empty\")]\n    pub intent: Vec<String>,",
    "new": "#[serde(default)]\n    pub intent: Vec<String>,",
    "run": "cargo test -p ipc the_intent",
    "tests": ["the_intent_of_a_shown_plan_stands_above_its_goals"]
  }
]
```

## Phase 3: What a change is, and who may make it
### Design decisions
- `apply` writes the lines of the named items and copies every other line byte by byte, with its line ending: `crates/decomposer/src/amendment.rs:apply`. What counts is the comparison after it, `differs_only_in`, which `between` uses too. So both have one idea of "nothing else differs".
- An item can stand in several rows of the table at once, and all of them are compared: `amendment/protected.rs:Standing`. With only the first row, a goal could become "Observed on main: ..." and leave the audit without a fault. The section that the audit takes the item for is compared as well.
- The parent of an item is found as `copy.rs:parent_at` does for the briefs, by words, context and nearness. Two bullets with the same words are told apart.
- `protected` looks for a part of a word: "Sub-goals", "NonGoals" and "intended" count. "Acceptance" counts as a criterion word, and "out of scope" as a non-goal.
- A paragraph that is a heading only to a reader, such as `**Goals**`, `Goals` above a line of `=` or `-`, or `<h2>Goals</h2>`, protects everything up to the next heading of its level: `protected.rs:is_a_title`.
- The title of the doc only names a topic. It counts for what stands right under it and has no other heading.
- The goal section that a doc needs is one that the audit knows, outside the phases, with an item. Non-goals alone are none.
- The `riki` plan of the trial, with its Intent, is `crates/decomposer/tests/fixtures/riki-git-output-plan.md`. It is beside `tests/fixtures/doc`, because that folder is the state of a paid test.

Holes of the trial's version that are closed, each with a test:
- A label with the colon outside the bold words (`**Goal**: ...`), without bold words, on a later line, in a table, a quote or a fence.
- Paragraphs after a heading that loopr does not read as one, and nested lists under such a heading.
- A head of several items, a head behind a front matter, a head as a list or a table, and a `Status:` without bold words.
- A `Model:` or `Repo:` line inside a task, which the reader of the doc takes for the phase, and a bullet `**Effort:** small`.
- "Observed by hand ..." and "Approved by Scott ..." in a form that no other rule knows, and a heading "Observed on main".
- A goal that is repeated word for word under another heading.
- A new text with a lone carriage return, which is a line break to Markdown only, with other hidden characters, or with an open `<!--`, which would comment out what follows.
- A fence whose closing mark stands so deep that Markdown reads it as code.
- CRLF: the trial's version rewrote every line of such a doc.

### Deviations
- The fields of the records are snake_case in JSON (`applied_at`), and the variants kebab-case (`no-answer`). The doc says "all of it kebab-case, as the other records", and the other records are like this.
- `ProposedChange` is in `domain`, because `DirectionAnswer` of Phase 4 has it. The doc does not say where.
- A paragraph right above a list cannot be changed, as a bullet with bullets under it. `plan_items` puts its words into the context of the entries, so the reason of the doc holds for it too.
- An item with an observation under it is protected, also a task. The table says that a task is not. With other words above it, the record would be about something else. Every criterion is protected anyway.
- A head of several items is protected as a whole. The doc speaks of its lines.
- `apply` also refuses hidden characters and an open comment, which the doc does not name.

### Tradeoffs
- Protecting too much against asking less often: a phase named "Check the goals" has only protected tasks, and so has a data model in a fence with a field `goal:`. In this planning doc and in the `riki` plan, around four in ten items are protected. The doc says that a change which reaches Scott too often is the cheaper mistake.
- A repeated goal counts with the same words only, from four words on also inside a longer item. The same in other words is for the check of Phase 5.
- `between` does not compare blank lines, indentation and checkboxes. A doc in which only those differ is refused as no change. Beside other changes, such a difference is dropped without a word.

### Open questions
- `SourceDoc` keeps the titles of the operator steps. When the author changes the first words of a step, the title in `Plan.doc` is the old one. Phase 6 or 7 has to read `Plan.doc` again when it applies a change.
- `numbered_plan` writes `[22] - **What ...`, with the mark behind the number, and the new text must have no mark. The prompt of Phase 4 has to say so.

### Tests proven to fail

```bite
[
  {
    "break": "the further lines of an item lose their indentation",
    "file": "crates/decomposer/src/amendment.rs",
    "old": "\" \".repeat(opening.indent)",
    "new": "\" \".repeat(0)",
    "run": "cargo test -p decomposer --lib amendment::tests",
    "tests": [
      "every_kind_of_item_can_be_changed"
    ]
  },
  {
    "break": "apply drops the line after a changed item",
    "file": "crates/decomposer/src/amendment.rs",
    "old": "copied = last;",
    "new": "copied = last + 1;",
    "run": "cargo test -p decomposer --lib amendment::tests",
    "tests": [
      "nothing_but_the_named_item_differs_in_four_docs",
      "several_changes_are_applied_together",
      "line_endings_and_the_end_of_the_doc_stay",
      "the_recorded_change_can_be_applied"
    ]
  },
  {
    "break": "a text with a mark is taken",
    "file": "crates/decomposer/src/amendment.rs",
    "old": "if begins_with_a_mark(&words) {",
    "new": "if begins_with_a_mark(&words) && false {",
    "run": "cargo test -p decomposer --lib amendment::tests",
    "tests": [
      "a_text_with_a_mark_is_refused"
    ]
  },
  {
    "break": "a fence may stay open",
    "file": "crates/decomposer/src/amendment.rs",
    "old": "if keep && !is_closed_fence(&words) {",
    "new": "if keep && !is_closed_fence(&words) && false {",
    "run": "cargo test -p decomposer --lib amendment::tests",
    "tests": [
      "a_text_that_ends_or_leaves_open_its_fence_is_refused"
    ]
  },
  {
    "break": "an item may move into another row",
    "file": "crates/decomposer/src/amendment.rs",
    "old": "before.standing_of(was) != after.standing_of(now)",
    "new": "before.standing_of(was) != before.standing_of(was)",
    "run": "cargo test -p decomposer --lib amendment::tests",
    "tests": [
      "a_text_that_turns_a_task_into_something_else_is_refused"
    ]
  },
  {
    "break": "what stands under an observation counts as one",
    "file": "crates/decomposer/src/amendment.rs",
    "old": "!is_observation(&under.text)",
    "new": "!crate::section::is_observed(under)",
    "run": "cargo test -p decomposer --lib amendment::tests",
    "tests": [
      "a_criterion_with_only_its_observation_under_it_can_be_changed"
    ]
  },
  {
    "break": "the bullets under an item do not count",
    "file": "crates/decomposer/src/amendment.rs",
    "old": "!is_observation(&under.text)",
    "new": "under.number == 0",
    "run": "cargo test -p decomposer --lib amendment::tests",
    "tests": [
      "an_item_with_items_under_it_is_refused"
    ]
  },
  {
    "break": "another number of items is accepted",
    "file": "crates/decomposer/src/amendment.rs",
    "old": "if was.len() == now.len() {",
    "new": "if was.len() != usize::MAX {",
    "run": "cargo test -p decomposer --lib amendment::tests",
    "tests": [
      "a_text_that_makes_two_items_of_one_is_refused",
      "between_names_the_first_item_that_differs"
    ]
  },
  {
    "break": "words that differ are accepted",
    "file": "crates/decomposer/src/amendment.rs",
    "old": "if now.text != *now_of(number).unwrap_or(&was.text) {",
    "new": "if now.text.is_empty() {",
    "run": "cargo test -p decomposer --lib amendment::tests",
    "tests": [
      "a_text_that_adds_a_heading_is_refused"
    ]
  },
  {
    "break": "hidden characters are taken",
    "file": "crates/decomposer/src/amendment.rs",
    "old": "words.chars().any(hides_something)",
    "new": "words.is_empty()",
    "run": "cargo test -p decomposer --lib amendment::tests",
    "tests": [
      "a_text_that_hides_something_is_refused"
    ]
  },
  {
    "break": "one item can get two texts",
    "file": "crates/decomposer/src/amendment.rs",
    "old": "pair[0].item == pair[1].item",
    "new": "pair[0].item > pair[1].item",
    "run": "cargo test -p decomposer --lib amendment::tests",
    "tests": [
      "a_change_that_is_none_is_refused"
    ]
  },
  {
    "break": "a heading can be changed",
    "file": "crates/decomposer/src/amendment.rs",
    "old": "return Err(Fault::Heading(number));",
    "new": "return Ok(change.text.clone());",
    "run": "cargo test -p decomposer --lib amendment::tests",
    "tests": [
      "a_heading_and_a_plan_that_cannot_be_read_are_refused"
    ]
  },
  {
    "break": "between leaves the number in the text",
    "file": "crates/decomposer/src/amendment.rs",
    "old": "now.text[number.len()..].to_string()",
    "new": "now.text.to_string()",
    "run": "cargo test -p decomposer --lib amendment::tests",
    "tests": [
      "a_numbered_entry_keeps_its_number",
      "between_finds_the_changes_that_apply_makes"
    ]
  },
  {
    "break": "between is silent when nothing differs",
    "file": "crates/decomposer/src/amendment.rs",
    "old": "if proposed.is_empty() {",
    "new": "if proposed.len() == usize::MAX {",
    "run": "cargo test -p decomposer --lib amendment::tests",
    "tests": [
      "between_refuses_what_is_no_change_of_words"
    ]
  },
  {
    "break": "every item with the same words is the parent",
    "file": "crates/decomposer/src/amendment.rs",
    "old": "parent_at(at, item, items) == Some(number)",
    "new": "item.context[at] == items[number - 1].text",
    "run": "cargo test -p decomposer --lib amendment::tests",
    "tests": [
      "only_the_parent_with_the_children_counts_when_two_have_the_same_words"
    ]
  },
  {
    "break": "no doc has goals, so every item is protected",
    "file": "crates/decomposer/src/amendment/protected.rs",
    "old": "items.iter().any(is_goal)",
    "new": "items.is_empty() && items.iter().any(is_goal)",
    "run": "cargo test -p decomposer --lib amendment::protected",
    "tests": [
      "who_may_change_what",
      "line_endings_change_nothing",
      "the_items_of_the_recorded_case"
    ]
  },
  {
    "break": "a doc without goals has free items",
    "file": "crates/decomposer/src/amendment/protected.rs",
    "old": ".ok().filter(Reading::has_goals)",
    "new": ".ok()",
    "run": "cargo test -p decomposer --lib amendment::protected",
    "tests": [
      "every_item_is_protected_without_goals_or_when_the_doc_cannot_be_read"
    ]
  },
  {
    "break": "only the exact word counts",
    "file": "crates/decomposer/src/amendment/protected.rs",
    "old": "word.contains(part)",
    "new": "*word == part",
    "run": "cargo test -p decomposer --lib amendment::protected",
    "tests": [
      "a_goal_under_the_heading_goals_for_riki_is_protected",
      "one_word_in_a_heading_or_a_lead_in_is_enough"
    ]
  },
  {
    "break": "what stands above an item does not count",
    "file": "crates/decomposer/src/amendment/protected.rs",
    "old": "above.extend(item.context.iter().map(String::as_str));",
    "new": "",
    "run": "cargo test -p decomposer --lib amendment::protected",
    "tests": [
      "an_item_deep_under_a_goal_is_protected"
    ]
  },
  {
    "break": "a label in the item does not count",
    "file": "crates/decomposer/src/amendment/protected.rs",
    "old": ".chain(labels.iter().map(String::as_str))",
    "new": "",
    "run": "cargo test -p decomposer --lib amendment::protected",
    "tests": [
      "a_label_in_the_item_itself_is_enough"
    ]
  },
  {
    "break": "a paragraph is never a heading",
    "file": "crates/decomposer/src/amendment/protected.rs",
    "old": "rows.extend(under_paragraphs.flat_map(|(_, rows)| rows));",
    "new": "rows.extend(under_paragraphs.take(0).flat_map(|(_, rows)| rows));",
    "run": "cargo test -p decomposer --lib amendment::protected",
    "tests": [
      "what_follows_a_paragraph_that_is_a_heading_is_protected"
    ]
  },
  {
    "break": "a repeated goal is free",
    "file": "crates/decomposer/src/amendment/protected.rs",
    "old": "&& !repeats_a_promise(&item.text, promises)",
    "new": "&& (promises.is_empty() || !repeats_a_promise(&item.text, &[]))",
    "run": "cargo test -p decomposer --lib amendment::protected",
    "tests": [
      "a_promise_that_is_repeated_word_for_word_is_protected"
    ]
  },
  {
    "break": "only the exact form of an observation counts",
    "file": "crates/decomposer/src/amendment/protected.rs",
    "old": "text.lines().any(says_observed)",
    "new": "text.is_empty() && text.lines().any(says_observed)",
    "run": "cargo test -p decomposer --lib amendment::protected",
    "tests": [
      "a_record_is_protected_wherever_it_stands"
    ]
  },
  {
    "break": "the words above an observation are free",
    "file": "crates/decomposer/src/amendment/protected.rs",
    "old": ".any(is_observed)",
    "new": ".any(|_| false)",
    "run": "cargo test -p decomposer --lib amendment::protected",
    "tests": [
      "an_item_with_an_observation_under_it_is_protected"
    ]
  },
  {
    "break": "a label of a phase is free",
    "file": "crates/decomposer/src/amendment/protected.rs",
    "old": "phase.is_some() && is_about_a_phase(&item.text, &labels)",
    "new": "phase.is_some() && is_about_a_phase(\"x\", &[])",
    "run": "cargo test -p decomposer --lib amendment::protected",
    "tests": [
      "the_labels_of_a_phase_are_protected"
    ]
  },
  {
    "break": "the head of the doc is free",
    "file": "crates/decomposer/src/amendment/protected.rs",
    "old": "self.has_a_head && headings.is_empty()",
    "new": "self.has_a_head && headings.len() > 99",
    "run": "cargo test -p decomposer --lib amendment::protected",
    "tests": [
      "the_whole_head_of_a_doc_is_protected"
    ]
  },
  {
    "break": "the title says nothing about what is right under it",
    "file": "crates/decomposer/src/amendment/protected.rs",
    "old": ".filter(|_| headings.is_empty());",
    "new": ".filter(|_| headings.len() > 99);",
    "run": "cargo test -p decomposer --lib amendment::protected",
    "tests": [
      "a_title_with_one_of_the_words_protects_what_has_no_other_heading"
    ]
  },
  {
    "break": "a number that the plan does not have is free",
    "file": "crates/decomposer/src/amendment/protected.rs",
    "old": "item.is_some_and(|item| reading.is_free(item, &promises))",
    "new": "item.is_none_or(|item| reading.is_free(item, &promises))",
    "run": "cargo test -p decomposer --lib amendment::protected",
    "tests": [
      "a_number_that_the_plan_does_not_have_is_protected"
    ]
  },
  {
    "break": "the new words of a change are not stored",
    "file": "crates/domain/src/amendment.rs",
    "old": "    pub now: String,",
    "new": "    #[serde(skip)]\n    pub now: String,",
    "run": "cargo test -p domain --lib amendment",
    "tests": [
      "an_amendment_survives_the_way_through_json",
      "the_json_has_the_names_of_the_planning_doc"
    ]
  },
  {
    "break": "a field that nobody knows is read over",
    "file": "crates/domain/src/amendment.rs",
    "old": "#[serde(deny_unknown_fields)]\npub struct ProposedChange {",
    "new": "pub struct ProposedChange {",
    "run": "cargo test -p domain --lib amendment",
    "tests": [
      "a_field_that_nobody_knows_is_refused"
    ]
  }
]
```

## Phase 4: The Director writes the change
### Design decisions
- What a mark is stands in one place, `crates/domain/src/amendment.rs:entry_mark`. The reader of a plan in `decomposer` (`items.rs:read_entry`) and the reader of the answer in `agents` both ask it, because `agents` does not depend on `decomposer`.
- The reader refuses what the numbered plan shows in front of the words, in any part: `[22]`, `-`, `2.` or `[22] -`: `crates/agents/src/auditor/direction.rs:mark_of`. The refusal names exactly what it found, says to leave it out and to begin with the words, and that loopr keeps the number and the mark itself. `apply` would take a text that begins with `[22]`.
- `AuditedPlan.from_doc` says whether the plan takes changes. It is `Plan.doc.is_some()`.
- For a goal, the tool has no `proof` either, and the description of `question` says that there is no `changes`. The system prompt asks for `changes` whatever the plan is, and keeping its text was the rule. Without a word about it, the Director of such a Plan would be told of a field that it does not have.
- A `design` without changes drops its `proof`, and its stored form is the one of today. Empty `changes` and an empty `proof` are not written.
- The new texts and the proof are shown whole in `loopr show`, `summary.md` and the trace, without the limit of 2,000 characters that other texts have: `crates/loopr/src/summary/audit.rs:answered`. Somebody decides about these words, and a table of a plan can be longer.
- The new prompt file is `agents/director/answer.pmt`, with the pair for `direction.pmt`. A diff against the frozen prompt of the trial shows the two named sentences and nothing else.
### Deviations
- `agents/director/history.pmt` shows the changes and the proof of an earlier `design`. The doc does not name it. The Director is asked again when its answer is void, and its old `question` can speak of a change that it would not see. The file keeps its name, because Phase 2 of this branch made it and no release has it. Without a change, the message has the same bytes.
- A text that begins with its number in brackets is refused. The doc speaks of the two marks only.
### Tradeoffs
- The stall still has the cause and the question alone, and not the changes. The doc puts them into the stall in Phase 6, with `was` and the reason why the change waits. Until then `loopr show` and the summary have them.
- `ShownDirection.changes` has the number and the new text, without `was`: `summary/audit.rs` gets the audits and the Works and not the plan. `ShownPlan` gets the amendments with `was` in Phase 6.
- The fixture is the recorded answer alone, and not the whole row of the audit, which has 74 KB of scripts and output that say nothing about the answer.
### Open questions
- `apply` inside the three tries would be better, and it is cheap. Today a change to a parent with bullets, to a heading, to a paragraph above a list, a table that becomes two items, or an open fence counts as an answer, and Phase 6 would stall the Plan with the fault although the Director could correct it in the next try. `loopr` can give `ask_director` a function for it, in the place of `AuditedPlan.from_doc`, so that `agents` needs no new dependency. `Fault` has a sentence for each case already. Phase 6 still has to ask `apply` again when it applies the change.
- The prompt does not say that a paragraph right above a list cannot be changed, which Phase 3 refuses. Its words were not to be changed any further.
### Tests proven to fail

```bite
[
  {
    "break": "an answer without changes cannot be read",
    "file": "crates/domain/src/direction.rs",
    "old": "#[serde(default, skip_serializing_if = \"Vec::is_empty\")]",
    "new": "#[serde(skip_serializing_if = \"Vec::is_empty\")]",
    "run": "cargo test -p domain --lib direction",
    "tests": [
      "a_question_from_before_the_changes_is_read_and_stays_as_it_was"
    ]
  },
  {
    "break": "the proof is not stored",
    "file": "crates/domain/src/direction.rs",
    "old": "#[serde(default, skip_serializing_if = \"String::is_empty\")]",
    "new": "#[serde(skip)]",
    "run": "cargo test -p domain --lib direction",
    "tests": [
      "an_answer_keeps_its_changes_and_its_proof"
    ]
  },
  {
    "break": "a mark needs no blank behind it",
    "file": "crates/domain/src/amendment.rs",
    "old": "(rest.is_empty() || rest.starts_with(char::is_whitespace)).then_some(mark)",
    "new": "(rest.is_empty() || !rest.is_empty()).then_some(mark)",
    "run": "cargo test -p domain --lib amendment",
    "tests": [
      "only_a_mark_with_a_blank_behind_it_begins_an_entry"
    ]
  },
  {
    "break": "a number that the plan does not have is taken",
    "file": "crates/agents/src/auditor/direction.rs",
    "old": "if !(1..=items.len()).contains(item) {",
    "new": "if items.is_empty() {",
    "run": "cargo test -p agents --lib auditor::direction",
    "tests": [
      "a_change_that_cannot_be_one_is_asked_for_again_with_the_reason"
    ]
  },
  {
    "break": "one item can get two texts",
    "file": "crates/agents/src/auditor/direction.rs",
    "old": "if !named.insert(*item) && twice.insert(*item) {",
    "new": "if !named.insert(*item) && !twice.insert(*item) {",
    "run": "cargo test -p agents --lib auditor::direction",
    "tests": [
      "a_change_that_cannot_be_one_is_asked_for_again_with_the_reason"
    ]
  },
  {
    "break": "an empty text is taken",
    "file": "crates/agents/src/auditor/direction.rs",
    "old": "} else if text.is_empty() {",
    "new": "} else if text.len() == usize::MAX {",
    "run": "cargo test -p agents --lib auditor::direction",
    "tests": [
      "a_change_that_cannot_be_one_is_asked_for_again_with_the_reason"
    ]
  },
  {
    "break": "changes need no proof",
    "file": "crates/agents/src/auditor/direction.rs",
    "old": "Ok(changes) if changes.is_empty() => String::new(),",
    "new": "Ok(_) => String::new(),",
    "run": "cargo test -p agents --lib auditor::direction",
    "tests": [
      "a_change_that_cannot_be_one_is_asked_for_again_with_the_reason",
      "each_answer_is_read_and_names_what_was_open"
    ]
  },
  {
    "break": "a mark in front of the words is taken",
    "file": "crates/agents/src/auditor/direction.rs",
    "old": "(!mark.is_empty()).then_some(mark)",
    "new": "(!mark.is_empty()).then_some(mark).filter(|_| false)",
    "run": "cargo test -p agents --lib auditor::direction",
    "tests": [
      "a_change_that_cannot_be_one_is_asked_for_again_with_the_reason"
    ]
  },
  {
    "break": "a link is read as the number of the item",
    "file": "crates/agents/src/auditor/direction.rs",
    "old": "numbered.filter(|rest| rest.starts_with(char::is_whitespace))",
    "new": "numbered.filter(|rest| !rest.is_empty())",
    "run": "cargo test -p agents --lib auditor::direction",
    "tests": [
      "each_answer_is_read_and_names_what_was_open"
    ]
  },
  {
    "break": "every plan takes changes",
    "file": "crates/agents/src/auditor/direction.rs",
    "old": "tool(plan.from_doc)",
    "new": "tool(true)",
    "run": "cargo test -p agents --lib auditor::direction",
    "tests": [
      "only_for_a_planning_doc_the_tool_takes_changes"
    ]
  },
  {
    "break": "the changes for a goal are read",
    "file": "crates/agents/src/auditor/direction.rs",
    "old": "if plan.from_doc { &input[\"changes\"] } else { &Value::Null }",
    "new": "if !plan.numbered.is_empty() { &input[\"changes\"] } else { &Value::Null }",
    "run": "cargo test -p agents --lib auditor::direction",
    "tests": [
      "only_for_a_planning_doc_the_tool_takes_changes"
    ]
  },
  {
    "break": "no Plan is from a planning doc",
    "file": "crates/loopr/src/daemon/runner/audit/reviewers.rs",
    "old": "from_doc: plan.doc.is_some(),",
    "new": "from_doc: false,",
    "run": "cargo test -p loopr --lib runner::audit::reviewers",
    "tests": [
      "the_audited_plan_says_whether_it_is_a_planning_doc"
    ]
  },
  {
    "break": "the prompt loses what becomes of a change",
    "file": "crates/context/prompts/agents/director/answer.pmt",
    "old": "A change which touches no promise is checked and applied, and any other waits for the operator.",
    "new": "The work stops until the plan is changed.",
    "run": "cargo test -p context --lib director::direction",
    "tests": [
      "the_rules_ask_for_the_cause_first_and_for_the_neighbouring_inputs"
    ]
  },
  {
    "break": "the Director does not see its earlier changes",
    "file": "crates/context/src/director/direction.rs",
    "old": "shown.changes = changes.collect();",
    "new": "shown.changes = changes.take(0).collect();",
    "run": "cargo test -p context --lib director::direction",
    "tests": [
      "a_question_and_the_end_are_among_the_earlier_answers"
    ]
  },
  {
    "break": "a copy of the old prompt is not reported",
    "file": "crates/context/src/loader.rs",
    "old": "(\"agents/director/direction.pmt\", Some(\"agents/director/answer.pmt\"))",
    "new": "(\"agents/director/direction.pmt\", Some(\"agents/director/gone.pmt\"))",
    "run": "cargo test -p context --lib loader",
    "tests": [
      "retired_prompt_is_reported_and_not_read"
    ]
  },
  {
    "break": "a long new text is cut",
    "file": "crates/loopr/src/summary/audit.rs",
    "old": "text: whole(&change.text),",
    "new": "text: several_lines(&change.text, TEXT_CHARS),",
    "run": "cargo test -p loopr --lib summary::audit",
    "tests": [
      "a_new_text_for_the_plan_is_shown_whole_with_its_proof"
    ]
  },
  {
    "break": "the trace leaves out the new texts",
    "file": "crates/loopr/src/logs/trace/events.rs",
    "old": "answer[\"changes\"].as_array()",
    "new": "answer[\"change\"].as_array()",
    "run": "cargo test -p loopr --lib logs::trace",
    "tests": [
      "the_stages_that_change_the_answers_of_the_director_show_them"
    ]
  },
  {
    "break": "the wire drops the new texts",
    "file": "crates/ipc/src/audit.rs",
    "old": "    pub changes: Vec<ProposedChange>,",
    "new": "    #[serde(skip)]\n    pub changes: Vec<ProposedChange>,",
    "run": "cargo test -p ipc --lib",
    "tests": [
      "record_result_plan_roundtrip"
    ]
  }
]
```

## Phase 5: The check of a change, and Codex as a choice
### Design decisions
- `auditor/amendment.rs:ask` gets the checkouts of the audit as a future. The jail of Codex needs them, and a Claude model does not. So in the default nobody builds the merged branch for a question, and with Codex only after a `keeps` of the first one.
- `all_keep` is the one place that says yes. It asks `AuditConfig::checkers` who has to answer, so an empty list and a missing reviewer are no yes.
- The cost has a job of its own, `ReviewerJob::Amendment`. With `Confirmation`, an answer about a change would overwrite the outcome of the answers about findings, which `questions.rs` reads.
- One loop asks a model until its answer counts, and one asks Codex: `opinion.rs:until_it_counts` and `codex/opinion.rs:until_it_counts`. The question about a finding and the one about a change share them, so the tries, the money and the login are handled in one place.
- `audit.max-amendments` is an `Option`. `Config::amendment_limit` has to know whether the target has named it. The daemon settles it once at its start, and `DaemonContext.audit_config` has the number.
- `DEFAULT_MAX_AMENDMENTS` was 0 in the first commit of the phase, as ordered. The trial passed with 30 of 30 tries, so it is 1. A value above 0 is refused only when the Director's model would check.
- `NotAsked` is for money that does not last for the first question, and for a Codex behind a model that objects. Phase 6 can tell them apart from a doubt: only a `Changes` is one.
### Deviations
- `ask` returns `Result<Vec<ReviewerCheck>, AuditorEnd>` and not the bare list. The Plan can leave its audit during the question, and the daemon can refuse a call. Neither is an answer.
- "The words of both" are the two entries of the list. `AmendmentCheck::Keeps` of Phase 3 has no words.
- The third row of the table of rounds is `Due::after_a_change`, and nothing but tests calls it. The round after a change exists from Phase 6 on, with `Audit.due`. What that row says about the money of the first reviewer (a look of its own for every goal) is in the criteria of Phase 6.
- `time-limit-secs` has to be at least twice `timeout-secs` without Codex. The doc asks for a check and names no number. It is the rule of today with one look in the place of three.
- `config::audit_without_codex`, a helper for tests, is gone: the default is what it made.
- The new `keeps-riki` is dropped before the first paid call, as the doc allows: I found no change to `[22]` that I would defend against `[13]`. The doc has the five ways that I went through.
- Another case, `keeps-design`, has its place and its rule. The doc does not name it. Without it the only change that keeps the goals would be one example input of a test, so the trial would not show whether the checker says `keeps` about a changed design. It makes the trial harder to pass and not easier. The five tries of Codex are about it too.
- `docs/roles-and-states.md` and `CONTEXT.md` said that Codex looks at the whole branch. They are not in the doc's list.
### Tradeoffs
- The criterion "a test fails if `codex` is started or its login is read" is three tests together. `a_keeps_of_the_replacement_alone_lets_a_change_through` fails when anybody but the Claude model has an entry, and Codex gets its entry before its login is read. `each_goal_has_its_own_audit_and_the_rest_is_in_groups` does the same for the audit of a daemon. `a_plan_whose_audit_can_lose_codex_starts_with_a_warning` has the default reviewers and a login that is missing, which would be a warning if anybody read it.
- The prompts are the words of Phase 0, byte for byte in the message and in the rules, without the last paragraph for a model of loopr. Better words would have to be measured against the old result.
- An earlier test of this file pinned that the answers share the limit of the look: `an_answer_of_the_replacement_counts_against_its_own_limit`. It is now `an_answer_of_the_replacement_has_a_limit_of_its_own_beside_its_look`, with the opposite claim.
### Open questions
- A target whose `primary` tier is another model than `claude-sonnet-5-6` gets the default of 1 too, and a warning at every start of the daemon. The doc orders the warning and not a 0. Is a warning enough for a checker that nobody has measured?
- What the look of `audit.replacement` at a whole branch costs beside its $2.50, and its answers about findings beside their $1.00, is still not measured. Phase 8 can record it.
### Tests proven to fail

```bite
[
  {
    "break": "the message leaves out the new words",
    "file": "crates/context/src/amendment.rs",
    "old": "now: Block::fenced(&change.now),",
    "new": "now: Block::fenced(&change.was),",
    "run": "cargo test -p context --lib amendment",
    "tests": [
      "it_shows_both_texts_of_each_item_and_what_is_protected"
    ]
  },
  {
    "break": "doubt is a yes",
    "file": "crates/context/prompts/agents/auditor/promises.pmt",
    "old": "When you are in doubt, answer `changes`.",
    "new": "When you are in doubt, answer `keeps`.",
    "run": "cargo test -p context --lib amendment",
    "tests": [
      "the_rules_say_that_doubt_is_no_yes_and_how_a_program_answers"
    ]
  },
  {
    "break": "nobody can say keeps",
    "file": "crates/agents/src/auditor/amendment.rs",
    "old": "        true => AmendmentCheck::Keeps,\n",
    "new": "        true => AmendmentCheck::NoAnswer { why: String::new() },\n",
    "run": "cargo test -p agents --lib auditor::amendment",
    "tests": [
      "a_keeps_of_the_replacement_alone_lets_a_change_through"
    ]
  },
  {
    "break": "the numbers of a changes get lost",
    "file": "crates/agents/src/auditor/amendment.rs",
    "old": "items: items.into_iter().collect(),",
    "new": "items: items.into_iter().take(0).collect(),",
    "run": "cargo test -p agents --lib auditor::amendment",
    "tests": [
      "a_changes_has_its_numbers_and_its_words"
    ]
  },
  {
    "break": "a number that is no protected item is taken",
    "file": "crates/agents/src/auditor/amendment.rs",
    "old": "match item.filter(|item| protected.contains(item)) {",
    "new": "match item.filter(|item| *item < usize::MAX || protected.is_empty()) {",
    "run": "cargo test -p agents --lib auditor::amendment",
    "tests": [
      "an_answer_that_cannot_be_read_is_asked_for_once_more",
      "without_an_answer_that_counts_nothing_goes_through"
    ]
  },
  {
    "break": "an empty list is a yes",
    "file": "crates/agents/src/auditor/amendment.rs",
    "old": "nobody_objects && config.checkers().into_iter().all(has_answered)",
    "new": "nobody_objects || config.checkers().into_iter().all(has_answered)",
    "run": "cargo test -p agents --lib auditor::amendment",
    "tests": [
      "an_empty_list_and_a_missing_reviewer_are_no_yes"
    ]
  },
  {
    "break": "the check spends the money of the next round",
    "file": "crates/agents/src/auditor/amendment.rs",
    "old": "config.allowance_with_a_question_micros(others)",
    "new": "config.allowance_micros(2, others)",
    "run": "cargo test -p agents --lib auditor::amendment",
    "tests": [
      "the_check_has_the_money_for_answers_and_leaves_the_next_round"
    ]
  },
  {
    "break": "a Plan that has left its audit does not end the question",
    "file": "crates/agents/src/auditor/amendment.rs",
    "old": "        AuditorEnd::Ended => Ok(()),\n",
    "new": "        AuditorEnd::Ended | AuditorEnd::PlanLeft => Ok(()),\n",
    "run": "cargo test -p agents --lib auditor::amendment",
    "tests": [
      "nobody_is_asked_when_the_plan_has_left_its_audit"
    ]
  },
  {
    "break": "the form of the answer is lost for Codex",
    "file": "crates/agents/src/auditor/codex/amendment.rs",
    "old": "let schema = answer_schema().to_string();",
    "new": "let schema = answer_schema()[\"required\"].to_string();",
    "run": "cargo test -p agents --lib auditor::codex::amendment",
    "tests": [
      "two_keeps_let_a_change_through"
    ]
  },
  {
    "break": "Codex is asked whatever the first one says",
    "file": "crates/agents/src/auditor/amendment.rs",
    "old": "let second = if says_keeps {",
    "new": "let second = if says_keeps || !checks.is_empty() {",
    "run": "cargo test -p agents --lib auditor::codex::amendment",
    "tests": [
      "one_changes_keeps_a_change_out_with_the_words_of_both"
    ]
  },
  {
    "break": "a failed Codex counts as a yes",
    "file": "crates/agents/src/auditor/amendment.rs",
    "old": "check.unwrap_or_else(|| no_answer(audit, CODEX))",
    "new": "check.unwrap_or(AmendmentCheck::Keeps)",
    "run": "cargo test -p agents --lib auditor::codex::amendment",
    "tests": [
      "without_an_answer_of_codex_that_counts_a_change_stays_out"
    ]
  },
  {
    "break": "Codex is not told what is wrong",
    "file": "crates/agents/src/auditor/codex/opinion.rs",
    "old": ".then(|| (conversation, ask_again(&why)));",
    "new": ".then(|| (conversation, ask_again(\"\")));",
    "run": "cargo test -p agents --lib auditor::codex::amendment",
    "tests": [
      "a_wrong_number_goes_back_to_codex"
    ]
  },
  {
    "break": "its look counts against the limit for answers",
    "file": "crates/agents/src/auditor/config.rs",
    "old": "let answers = spent_on(audit, model, ReviewerJob::is_answer);\n        allowance.min(audit.spent_micros() - answers",
    "new": "let answers = spent_on(audit, model, ReviewerJob::is_answer);\n        allowance.min(audit.spent_micros() - answers - spent_on(audit, model, ReviewerJob::is_look)",
    "run": "cargo test -p agents --lib auditor::round",
    "tests": [
      "an_answer_of_the_replacement_has_a_limit_of_its_own_beside_its_look"
    ]
  },
  {
    "break": "the check of a change is no answer",
    "file": "crates/domain/src/audit.rs",
    "old": "matches!(self, Self::Confirmation | Self::Amendment)",
    "new": "matches!(self, Self::Confirmation)",
    "run": "cargo test -p agents --lib auditor::round",
    "tests": [
      "the_answers_and_the_check_of_a_change_share_their_limit"
    ]
  },
  {
    "break": "without Codex nobody looks at the branch",
    "file": "crates/agents/src/auditor/round.rs",
    "old": "let branch = !branch_was_audited(audit);",
    "new": "let branch = config.has_codex() && !branch_was_audited(audit);",
    "run": "cargo test -p agents --lib auditor::round",
    "tests": [
      "in_the_first_round_the_replacement_looks_at_the_branch_and_each_goal_has_its_look",
      "after_a_repair_the_replacement_looks_at_the_last_change_and_only_what_was_broken_has_its_look",
      "after_a_change_to_the_plan_everything_is_due_and_a_missing_look_at_the_branch_stalls"
    ]
  },
  {
    "break": "after a change the look at the branch may be missing",
    "file": "crates/agents/src/auditor/round/conclusion.rs",
    "old": "if branch_is_needed && !branch_was_seen {",
    "new": "if branch_is_needed && is_later && !branch_was_seen {",
    "run": "cargo test -p agents --lib auditor::round",
    "tests": [
      "after_a_change_to_the_plan_a_missing_look_at_the_branch_stalls",
      "after_a_change_to_the_plan_everything_is_due_and_a_missing_look_at_the_branch_stalls"
    ]
  },
  {
    "break": "the product switches Codex on",
    "file": "crates/loopr/src/config.rs",
    "old": "  reviewers: [advisor]\n",
    "new": "  reviewers: [advisor, codex]\n",
    "run": "cargo test -p loopr --lib config::tests",
    "tests": [
      "codex_is_off_until_the_config_names_it"
    ]
  },
  {
    "break": "the Director may check its own change",
    "file": "crates/loopr/src/config.rs",
    "old": "if is_the_director && named.is_some_and(|limit| limit > 0) {",
    "new": "if is_the_director && named.is_some_and(|limit| limit > 1) {",
    "run": "cargo test -p loopr --lib config::tests",
    "tests": [
      "the_limit_of_changes_to_a_plan_needs_another_model_than_the_directors"
    ]
  },
  {
    "break": "nobody hears of a checker that was not measured",
    "file": "crates/loopr/src/config.rs",
    "old": "let is_measured = changes == 0 ||",
    "new": "let is_measured = changes <= 1 ||",
    "run": "cargo test -p loopr --lib config::tests",
    "tests": [
      "a_checker_that_was_never_measured_brings_a_warning"
    ]
  },
  {
    "break": "the daemon starts although nobody else checks",
    "file": "crates/loopr/src/daemon.rs",
    "old": "    let amendments = config.amendment_limit()?;\n",
    "new": "    let amendments = crate::config::Config::default().amendment_limit()?;\n",
    "run": "cargo test -p loopr --lib daemon::startup",
    "tests": [
      "build_context_rejects_changes_to_a_plan_that_nobody_else_checks"
    ]
  },
  {
    "break": "the settled limit is not handed on",
    "file": "crates/loopr/src/daemon.rs",
    "old": "max_amendments: Some(amendments.changes),",
    "new": "max_amendments: Some(amendments.changes).filter(|n| *n > 99),",
    "run": "cargo test -p loopr --lib daemon::startup",
    "tests": [
      "the_daemon_has_the_settled_limit_of_changes_to_a_plan"
    ]
  },
  {
    "break": "without the key every change waits",
    "file": "crates/agents/src/auditor/config.rs",
    "old": "pub const DEFAULT_MAX_AMENDMENTS: u32 = 1;",
    "new": "pub const DEFAULT_MAX_AMENDMENTS: u32 = 0;",
    "run": "cargo test -p loopr --lib config::tests",
    "tests": [
      "without_a_key_loopr_may_apply_one_change_to_a_plan"
    ]
  }
]
```
