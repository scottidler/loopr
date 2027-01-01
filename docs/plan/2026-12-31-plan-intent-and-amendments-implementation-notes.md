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

### After the implementation audit
Ordered by Scott on 2027-01-01, for the findings M1 and M2 of `~/.cache/review-panel/runs/860a5779/synthesis.md`.
- What `section_of` says about an item is one of its rows now: `amendment/protected.rs:rows_of`. The finding asked for it in `is_free`. In `rows_of` it also counts as a promise that another item can repeat. So the guard cannot be behind the audit, whatever form a label has.
- Two other differences between the guard and the audit, both on the safe side and left as they are. The audit takes a title for a heading when an item stands above it, and the guard does not. The audit lets what is under "Alternative 2" out, and the guard protects it when a word above it promises something.
- A label in bold that goes on in the next line was seen by no rule of the guard, also where the audit binds nobody, such as "**Definition / of done**:". `labels` reads the words in bold over the whole item too.
- Promises under another name have a row of their own, `Promise`. The words were tried one by one on the ten docs in `tests/fixtures`, and on the headings, lead-ins and labels of 332 planning docs, those of this repo and of the other repos on this machine.
  - "requirement", "constraint", "objective", "invariant", "success metric", "definition of done", "done when" and "exit condition" count anywhere in a title or a label. In the fixtures they protect nothing more. In the other docs, all that they hit in headings is what it says. In long lead-ins they hit sentences about something else, such as "the constraint above makes ... knowable", so there only a label counts.
  - "verify" and "must" do not count anywhere. 43 items stand under a heading with "verify", nearly all under one such as "Phase 4: Verify workspace builds green" or "Phase 3: Deploy + verify", and each such heading would have protected all tasks below it. 43 stand under one with "must", most of them "Round 1: 3 must-fix", and 295 under a long lead-in with it. They count as the whole title, at its end ("The server must:"), and in "must have" and "must hold".
  - Left out: "verified" and "verification" inside a longer title (with them, 227 items stand under such a heading, for example "Phase 5: Release and verification"), "metric" alone (definitions and modules), and parts of words: "objectively" and "objective-c" are no promises.
- The protected items of the fixture plans before and after these words, without headings: claude 45 of 124, riki 54 of 190, second-brain 53 of 166, eratosthenes 45 of 134, lokr 77 of 187, riki-git-output 48 of 126, whitespace 32 of 114. Every number is the same. `read_doc` refuses the other three, so all their items are protected.
- A goal whose label is in the item itself ("**Goal:** it is fast") is repeated only by an item with the label in it. The same words without the label are free, as before. That is for the check.
### After the focused review of Phase 3
Findings 1 and 4 of `~/.cache/review-panel/runs/2e83dcff/staff-engineer.md`.
- Finding 1, a goal that becomes a non-goal under a label of seven words, is the class of M1, and the fix of M1 closes its first half: the audit's reading is a row, so the item is the author's. On the code before that fix, its test fails for the goal and for the decision.
- The second half is new. `Standing` has `is_non_goal` beside the section, because both are `Section::Rules`. So no change turns one into the other, also none of the author: that is a new plan, as for every other row.
- Finding 4: `apply` refuses a new underline of `=` or `-` outside a fence (`amendment.rs:underlined`). An item that has one already can keep it. Three or more `-` were refused before, as words that differ, because loopr ends a paragraph there. They have the new fault now.
- Two tests of the guard did not prove what the audit's reading adds: the rules for bold words and for lead-ins had each of their cases too. They have a case now that only one rule knows.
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
    "old": "rows.extend(lead_ins.flat_map(promised_by_a_lead_in));",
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
  },
  {
    "break": "what the audit binds does not count for the guard",
    "file": "crates/decomposer/src/amendment/protected.rs",
    "old": "rows.extend(self.section_of(item).map(row_of));",
    "new": "rows.extend(self.section_of(item).filter(|_| false).map(row_of));",
    "run": "cargo test -p decomposer --lib amendment::protected",
    "tests": [
      "whatever_the_audit_binds_is_protected"
    ]
  },
  {
    "break": "words in bold end with their line",
    "file": "crates/decomposer/src/amendment/protected.rs",
    "old": "replace(\"__\", \"**\").replace('\\n', \" \")",
    "new": "replace(\"__\", \"**\").lines().next().unwrap_or_default().to_string()",
    "run": "cargo test -p decomposer --lib amendment::protected",
    "tests": [
      "a_label_that_goes_on_in_the_next_line_is_protected"
    ]
  },
  {
    "break": "only the words that the audit knows name a promise",
    "file": "crates/decomposer/src/amendment/protected.rs",
    "old": "    has_phrase(text, ANYWHERE)\n",
    "new": "    has_phrase(text, &[&[\"goal\"]])\n",
    "run": "cargo test -p decomposer --lib amendment::protected",
    "tests": [
      "a_promise_under_another_name_is_protected"
    ]
  },
  {
    "break": "verify counts wherever it stands",
    "file": "crates/decomposer/src/amendment/protected.rs",
    "old": "ALONE.iter().any(|phrase| words == *phrase)",
    "new": "ALONE.iter().any(|phrase| has_phrase(text, &[phrase]))",
    "run": "cargo test -p decomposer --lib amendment::protected",
    "tests": [
      "a_design_that_only_has_such_a_word_in_it_stays_free"
    ]
  },
  {
    "break": "a goal and a non-goal are one thing",
    "file": "crates/decomposer/src/amendment/protected.rs",
    "old": "is_non_goal: is_non_goal(item, &self.doc.items),",
    "new": "is_non_goal: false && is_non_goal(item, &self.doc.items),",
    "run": "cargo test -p decomposer --lib amendment::tests",
    "tests": [
      "what_binds_under_a_long_label_is_the_authors_and_stays_what_it_is"
    ]
  },
  {
    "break": "an underlined heading is taken",
    "file": "crates/decomposer/src/amendment.rs",
    "old": "if !keep && underlined(&words) > underlined(&item.text) {",
    "new": "if false && underlined(&words) > underlined(&item.text) {",
    "run": "cargo test -p decomposer --lib amendment::tests",
    "tests": [
      "a_text_that_underlines_a_heading_is_refused"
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
### After the implementation audit: the answer of a reviewer
- A `changes` about an item that is not protected is an objection: `crates/agents/src/auditor/amendment.rs:read`. Before, it was asked for again, and the model had to say `keeps` or to blame another item. The question, the rules and the schema are the measured ones, byte by byte. What counts of an answer is wider than in the trial, and only towards `changes`. The saved records of the trial have no answer that was refused for such a number.
- `read` gets the number of items and not the protected ones, and `check_with_codex` needs them no more.
- The item that the change is about can be named too. The reviewer then says that the item itself promised something.
### After the implementation audit: a config that counts on Codex
- `audit.codex-program` is an `Option` now, as `codex-home` was. So loopr can tell a file that names it from the default, also when it names the word `codex`: `crates/agents/src/auditor/config.rs:codex_key_without_codex`. The start of the daemon writes the warning in `build_context`, beside the one about `max-amendments`.
- A config with no `codex-*` key gets no warning. Nothing in it says that somebody counts on Codex. The Blast Radius names that case.
### After the focused review of Phase 5
Finding 2 of `~/.cache/review-panel/runs/2e83dcff/staff-engineer.md`: `{"answer": "keeps", "items": [], "why": "This drops a required backup."}` was a yes.
- `read` refuses each field that the schema does not have, at the top and in an entry, and the reviewer is asked again: `crates/agents/src/auditor/amendment.rs:unknown_fields`. Codex goes through the same `read`. The tool stays without `strict`, because the schema is part of the measured question.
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
    "old": "items: broken.into_iter().collect(),",
    "new": "items: broken.into_iter().take(0).collect(),",
    "run": "cargo test -p agents --lib auditor::amendment",
    "tests": [
      "a_changes_has_its_numbers_and_its_words"
    ]
  },
  {
    "break": "a number that the plan does not have is taken",
    "file": "crates/agents/src/auditor/amendment.rs",
    "old": "match item.filter(|item| (1..=items).contains(item)) {",
    "new": "match item.filter(|item| *item < usize::MAX || items == 0) {",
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
    "old": "config.allowance_with_a_question_micros(audit, others)",
    "new": "(config.allowance_with_a_question_micros(audit, others) + 3_000_000)",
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
    "old": "} else if says_keeps {",
    "new": "} else if says_keeps || !checks.is_empty() {",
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
    "old": "if (is_later || after_a_change) && !branch_was_seen {",
    "new": "if (is_later || (after_a_change && false)) && !branch_was_seen {",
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
  },
  {
    "break": "only a protected item can be named in an objection",
    "file": "crates/agents/src/auditor/amendment.rs",
    "old": "match item.filter(|item| (1..=items).contains(item)) {",
    "new": "match item.filter(|item| (1..=items).contains(item) && [1, 3].contains(item)) {",
    "run": "cargo test -p agents --lib auditor::amendment",
    "tests": [
      "a_changes_about_an_item_that_is_not_protected_is_an_objection"
    ]
  },
  {
    "break": "a key of Codex without Codex is not seen",
    "file": "crates/agents/src/auditor/config.rs",
    "old": "(\"audit.codex-home\", self.codex_home.is_some()),",
    "new": "(\"audit.codex-home\", false),",
    "run": "cargo test -p loopr --lib a_codex_key",
    "tests": [
      "a_codex_key_in_the_file_is_seen_when_codex_is_off"
    ]
  },
  {
    "break": "the daemon keeps the warning to itself",
    "file": "crates/loopr/src/daemon.rs",
    "old": "for warning in [amendments.warning, config.audit.codex_key_without_codex()]",
    "new": "for warning in [amendments.warning, config.audit.codex_key_without_codex().filter(|_| false)]",
    "run": "cargo test -p loopr --lib a_codex_key",
    "tests": [
      "a_codex_key_without_codex_brings_a_warning_at_the_start"
    ]
  },
  {
    "break": "a doubt in a field of its own is read over",
    "file": "crates/agents/src/auditor/amendment.rs",
    "old": "let mut wrong = unknown_fields(answer, &[\"answer\", \"items\"], \"the answer\");",
    "new": "let mut wrong = unknown_fields(answer, &[\"answer\", \"items\", \"why\"], \"the answer\");",
    "run": "cargo test -p agents --lib auditor::amendment",
    "tests": [
      "an_answer_that_cannot_be_read_is_asked_for_once_more",
      "without_an_answer_that_counts_nothing_goes_through"
    ]
  }
]
```

## Phase 6: Apply the change and go on
### Design decisions
- `next_step` gets the Plan and decides every row by itself, `apply` and `protected` included, because both are pure: `crates/loopr/src/daemon/runner/audit/step.rs:with_a_change`. The daemon only asks the reviewers and writes (`audit/amend.rs`). So a restart between two writes needs no case of its own.
- One step, `Step::Amend`, with `waits`. A change that waits is saved first, and the next step finds it and stalls with the words of a revival.
- After a check without a full yes, `amend.rs:check` stalls the Plan itself. The next step would ask for a missing answer again at once, and that is for a revival.
- The answer is turned into a text three times: in the tries of the Director (`reviewers.rs:try_change`), when the step is decided, and under both locks. In the step also for an amendment that is saved already: a newer loopr can read a plan in another way, and then the Plan stalls with the fault and does not pay for a check each time.
- The write also needs a Plan that is still `Auditing`. An operator who stalls or abandons the Plan during the check gets no new text. After a revival it is checked again.
- `Applied.doc` is the `SourceDoc` of the new text, so the words of a step in `Plan.doc` cannot stay behind the text. `decomposer` has read it anyway.
- `Audit.due` is an `Option` in the record, and `Audit::due()` reads an old row from `follows`. Nobody reads the field itself.
- "Since the last look" is since the last round with the outcome `Reviewed` (`repeat.rs:changed_items`). A skipped round has seen no change.
- A changed item is a sentence of its own kind, `SentenceKind::Amended`, unless it is a goal or a non-goal. It comes right after the goals and has a conversation of its own, because the money can end in between.
- `summary/amendment.rs` has the words for the state of a change. The stall, the summary, `loopr show` and the trace take them from there.
### Deviations
- The type of `Audit.due` is `AuditDue` and not `Due`. `agents::auditor::Due` is there already and means what is left to do in a round.
- A change that only the limit has stopped is looked at again when the limit is higher. The doc names only a missing answer and missing money as such an exception. `audit.max-repairs` works the same way today, and the stall would say something false otherwise.
- "Every item whose finding the change has closed" is the same set as the changed items: a change closes the findings about the items that it names, and no others. So there is no second list.
- The Intent and observations do not become sentences when the author changes them. They bind nobody, and a finding on the Intent is refused.
- A finding that a change has closed says so in the earlier round of `loopr show` and the summary. The doc does not ask for it. Without it, a blocking finding just ends there.
- `loopr show <plan-id>` has the background items with the words of today, with the mark "changed since the build". The records keep the old ones.
- The telemetry cookbook and `docs/roles-and-states.md` have lines about the new events and about the check. They are not in the doc's list.
### Tradeoffs
- The commands `plan amend --accept` and `--doc` stand in the stall before Phase 7 adds them. The order of the two phases is the doc's, and both are in one release.
- The names of the tests that a review asked back are read out of the reason of the failed attempt (`agents::tests_asked_back`), with the words in one place in `reviewer/fix.rs`. A field in the record would be cleaner, and would be one more field for one line of a stall.
- The summary does not know the tip of the branch, so after a repair by hand it can say that a change waits until something else is written. `loopr show` and the trace know it.
- After a change, a round with `audit.enabled: false` can still be `SKIPPED`, when nothing blocks any more. The switch is the user's, and the record says it. (Closed by the implementation audit, see below.)
### Open questions
- After a change, the Director of a later question sees the findings of the earlier rounds beside the new text, and nothing in its message says that the plan was changed in between, but for its own earlier answer. The prompt was measured, so I did not touch it. Does it need a line?
- No test has Codex switched on in the whole way through a daemon. `agents` tests the check with Codex, and the whole way runs with the default.
### After the live test: the money of a change
- `AuditConfig::limit_usd` is the one reader of `max-cost-usd` and `change-cost-usd`, and every limit takes the audit instead of its round: `crates/agents/src/auditor/config.rs`. So a new limit cannot forget the changes.
- The number of changes is `Audit.amendments` of the last round and not that of the Plan. They are the same wherever money is asked for, because a newer change begins another round before anything else.
- The check of a change does not count the $5 that the change would bring: nobody knows yet whether it is applied. An earlier change counts.
- The summary of a Plan reads no cap. It has the words of the stall, which name the sum and both keys.
- `without_a_look_of_its_own_at_each_goal_and_at_the_changed_table_the_plan_stalls` uses up $15 and not $10 now, so its scripted report is twice as long.
- The break about the text of the Plan names `take`, where Phase 7 had moved that line.
### After the live test: the words of a stall
- The findings that an answer names are read out of its cause, its question and its proof: `crates/loopr/src/daemon/runner/audit/step/named.rs`. The stall of Part A named "finding 1 of audit 1" in its question, so the question is read too, which the doc does not ask for. They follow the words of the Director, and the ones that the list of the open findings has are left out.
- The Director sees each finding as "finding N of audit M". Without M it is taken for one of the last round, and the stall prints the round that it took. A wrong guess is seen by its text.
- "The plan was changed before round N" is said in every stall about a finding since, and not only in the one of round N: `step.rs:words_of_the_last_change`. It names the items and who wrote the words, and `loopr show` has the texts.
- That no repair removes a test is said with the change that waits, and after a change. When the stall names the tests already, it is said once.
- The live run of Part C had both, a change that loopr had applied and another one that waits, and its stall had the sentence twice. It is there once now.
### After the implementation audit: a round that looks at nothing
- After a change that no reviewed round has seen, no round is skipped: `crates/loopr/src/daemon/runner/audit/step.rs:next_step`. With `audit.enabled: false` the Plan stalls before the round is saved, so `plan amend` is not refused for an unfinished audit.
- "Seen" is the number of changes that the last `Reviewed` round knew (`repeat.rs:changes_seen`), for the step and for the changed items alike. It was the number of the last round of any outcome. So a round that was skipped after the change does not count either, and an old row like that does not complete a Plan.
- A round after a blocked one looks at the branch also with the switch off, as before. That look counts, so the Plan does not stall there.
- The test of that row said that a skipped round after the change completes the Plan. It says the opposite now.
### After the implementation audit: a repair with the old words
- The Work of a repair is made under `git_lock` and `runners`, from the Plan that is read there: `crates/loopr/src/daemon/runner/audit.rs:order_repair`. Before, its brief came from the Plan as the step had read it, and only the audit and the tip were compared. Now the status and the number of applied changes are compared too, as for a change (`amend.rs:save`).
- The files of the audited commit are listed under the locks now. That is one `git` call without the network, and a commit does not change.
### After the implementation audit: a write that fails halfway
- "The plan has its old words" stands only where nothing was written: `crates/loopr/src/daemon/runner/audit/amend.rs:save`. After a write that failed, the stall and the answer of `plan amend` take their words from `words_of_a_failed_write`: a restart can bring the change.
- It is not repaired. loopr could compare the file with the index after the error, as `works_only_in_the_file` does for Works. The index has just refused a write then, so it would say the same again.
### After the focused review of Phase 6: what was said, and what it cost
Findings 2 and 6 of `~/.cache/review-panel/runs/9964e2bf/staff-engineer.md` (6 is finding 3 of the review of Phase 5). Both had a failing test first.
- An answer is in `Audit.change_checks` in the same write as its cost: `crates/agents/src/auditor/amendment.rs:Proposal::keep`, called where the reply is read. The notes above say that a restart between two writes needs no case of its own. That was wrong for this one: the objection was in no record until the locks were free.
- An entry names the answer of the Director and the number of changes. Only `keeps` and `changes` are kept. One that gave no answer is asked again after a revival, and one that gave an answer before it is not.
- After the answers the money is counted again, in `crates/loopr/src/daemon/runner/audit/amend.rs:ask`, with the limit from before the change. Why such a change waits is read off its answers (`summary/amendment.rs:why_it_waits`): only the money keeps one back that everybody agrees to.
- `--accept` applies it at once: the author may spend what loopr may not.
### After the focused review of Phase 6: an answer about the old plan
Finding 1 of `~/.cache/review-panel/runs/9964e2bf/staff-engineer.md`, with a failing test first: the Plan completed with a defect that only the old words allowed.
- After a change, a finding that is taken over loses an opinion that released it: `crates/loopr/src/daemon/runner/audit/repeat.rs:run`. It is asked about like a new one, and when nobody answers, the Plan stalls and names it. The record does not say which item a quote was from, so every such opinion goes, and not only those about a changed item.
### After the focused review of Phase 6: the goals that only the guard knows
Finding 3 of `~/.cache/review-panel/runs/9964e2bf/staff-engineer.md`, with a failing test first.
- `decomposer::amendment::goals` gives the items with the row `Goal`, and `repeat.rs:sentences` adds the ones that the audit does not have, as `SentenceKind::Rule`. So `conclude_round` asks for a look of its own at each.
- Only in the round after a change. What binds in a first round stays what `section_of` knows: to widen it is another decision, for every Plan.
- It costs nothing on the ten docs in `tests/fixtures`: in the seven that can be changed, both know the same goals. A promise under another name, such as "Constraints", is protected and is no goal, so it is not added.
### After the focused review of Phase 6: a dismissal beside the next round
Finding 4 of `~/.cache/review-panel/runs/9964e2bf/staff-engineer.md`, with a failing test first. The race is older than this branch: `begin` has never held the lock of `audit.dismiss`, and the findings were taken over the same way at `f62aabbe`.
- The next round is saved under `DaemonContext::runners`, after the last audit was read again: `crates/loopr/src/daemon/runner/audit.rs:begin`. When it has changed, the step is decided anew. The round itself reads the findings of the one before after that, so nothing else had to change.
### After the focused review of Phase 6: two wrong words to a person
Findings 7 and 8 of `~/.cache/review-panel/runs/9964e2bf/staff-engineer.md`, each with a failing test first.
- An earlier round says that a change has closed a finding only when a change between the two rounds names its item: `crates/loopr/src/summary/audit.rs:in_the_next_round`. It was read off the number of changes and off the missing repetition, and a round that has just begun has none.
- On a Plan that has ended, no change waits: `crates/domain/src/plan.rs:standing_of`. That is `Complete` as well as `Abandoned` and `Superseded`. The doc promised it for an abandoned Plan, and only the command held to it.
### After the focused review of Phase 6: three tests that showed less than their names
All in `crates/loopr/tests/amendment.rs`. None of them had hidden a defect.
- The three changes that `apply` refuses have three faults now, and the stall has the last one alone. They were the same change three times.
- The change of the author comes before the dismissal, and both go through their commands. The test wrote the change into the store after the dismissal.
- The round that a restart goes on with has its finished look at the branch and its look at the first goal, and the test counts the conversations that are left. It was an empty round before.
### Tests proven to fail

```bite
[
  {
    "break": "a row from before the field always has everything due",
    "file": "crates/domain/src/audit.rs",
    "old": "Some(_) => AuditDue::Broken,",
    "new": "Some(_) => AuditDue::All,",
    "run": "cargo test -p domain --lib audit",
    "tests": [
      "what_is_due_is_stored_apart_from_the_commit_before"
    ]
  },
  {
    "break": "a change waits although the branch has moved",
    "file": "crates/domain/src/plan.rs",
    "old": "if tip.is_some() && tip != amendment.tip.as_deref() {",
    "new": "if false {",
    "run": "cargo test -p domain --lib amendment",
    "tests": [
      "a_change_waits_only_while_everything_is_as_it_was"
    ]
  },
  {
    "break": "an old row of a Plan cannot be read",
    "file": "crates/domain/src/plan.rs",
    "old": "    #[serde(default)]\n    pub amendments: Vec<Amendment>,",
    "new": "    pub amendments: Vec<Amendment>,",
    "run": "cargo test -p domain --lib amendment",
    "tests": [
      "a_plan_from_before_the_changes_reads_as_one_without"
    ]
  },
  {
    "break": "a changed item keeps the kind that it had",
    "file": "crates/decomposer/src/binding.rs",
    "old": "amended.iter_mut().for_each(|s| s.kind = SentenceKind::Amended);",
    "new": "amended.iter_mut().for_each(|s| s.unseen = None);",
    "run": "cargo test -p decomposer --lib binding",
    "tests": [
      "a_changed_item_binds_whatever_it_is"
    ]
  },
  {
    "break": "an Intent is no promise of the author",
    "file": "crates/decomposer/src/section.rs",
    "old": "    words.iter().any(|w| w == INTENT_WORD) && words.iter().all(is_known)",
    "new": "    words.iter().any(|w| w == INTENT_WORD) && words.iter().all(is_known) && words.len() > 1",
    "run": "cargo test -p decomposer --lib intent",
    "tests": [
      "the_intent_of_the_template_is_read_binds_nobody_and_is_the_authors"
    ]
  },
  {
    "break": "the titles of the steps are those of the old text",
    "file": "crates/decomposer/src/amendment.rs",
    "old": "doc: after.doc.source(repo),",
    "new": "doc: before.doc.source(repo),",
    "run": "cargo test -p decomposer --lib amendment",
    "tests": [
      "the_new_doc_has_the_new_words_of_an_operator_step"
    ]
  },
  {
    "break": "nobody asks whether the plan takes a change",
    "file": "crates/agents/src/auditor/direction.rs",
    "old": "    if !changes.is_empty() {\n        try_change",
    "new": "    if changes.len() > 99 {\n        try_change",
    "run": "cargo test -p agents --lib auditor",
    "tests": [
      "a_change_that_the_plan_cannot_take_is_asked_for_again"
    ]
  },
  {
    "break": "after a change the look at the whole branch is enough",
    "file": "crates/agents/src/auditor/round/conclusion.rs",
    "old": "if after_a_change && !only_at_once.is_empty() {",
    "new": "if false && !only_at_once.is_empty() {",
    "run": "cargo test -p agents --lib auditor",
    "tests": [
      "after_a_change_each_goal_and_each_changed_item_needs_a_look_of_its_own",
      "the_round_after_a_change_is_worth_as_much_as_a_first_one"
    ]
  },
  {
    "break": "the changed items share a conversation",
    "file": "crates/agents/src/auditor.rs",
    "old": "let goes_alone = matches!(sentence.kind, SentenceKind::Rule | SentenceKind::Amended);",
    "new": "let goes_alone = matches!(sentence.kind, SentenceKind::Rule);",
    "run": "cargo test -p agents --lib auditor",
    "tests": [
      "rules_are_alone_and_others_are_in_groups_of_one_kind"
    ]
  },
  {
    "break": "the names of the tests are not found again",
    "file": "crates/agents/src/reviewer/fix.rs",
    "old": "let after = reason.split(GONE[0]).skip(1);",
    "new": "let after = reason.split(GONE[0]).skip(2);",
    "run": "cargo test -p agents --lib reviewer::fix",
    "tests": [
      "the_tests_are_read_from_the_words_of_the_issues"
    ]
  },
  {
    "break": "row 1: the fault is not said",
    "file": "crates/loopr/src/daemon/runner/audit/step.rs",
    "old": "        indented(proof),\n        indented(fault)",
    "new": "        indented(proof),\n        indented(proof)",
    "run": "cargo test -p loopr --lib step::tests",
    "tests": [
      "change_row_1_one_that_the_plan_cannot_take_stalls_with_the_fault"
    ]
  },
  {
    "break": "row 2: a protected item does not wait",
    "file": "crates/loopr/src/daemon/runner/audit/step.rs",
    "old": "let waits = !amendment.protected.is_empty() || none_is_left",
    "new": "let waits = none_is_left",
    "run": "cargo test -p loopr --lib step::tests",
    "tests": [
      "change_row_2_one_of_a_protected_item_is_saved_and_waits"
    ]
  },
  {
    "break": "row 3: the limit does not count",
    "file": "crates/loopr/src/daemon/runner/audit/step.rs",
    "old": "by_loopr.count() >= config.max_amendments.unwrap_or_default() as usize;",
    "new": "by_loopr.count() > 99 + config.max_amendments.unwrap_or_default() as usize;",
    "run": "cargo test -p loopr --lib step::tests",
    "tests": [
      "change_row_3_without_a_change_that_is_left_it_waits"
    ]
  },
  {
    "break": "row 4: an objection is asked for again",
    "file": "crates/loopr/src/daemon/runner/audit/step.rs",
    "old": "|| none_is_left || amendment.has_an_objection();",
    "new": "|| none_is_left;",
    "run": "cargo test -p loopr --lib step::tests",
    "tests": [
      "change_row_4_an_objection_stays_and_a_missing_answer_is_asked_for_again"
    ]
  },
  {
    "break": "row 5: every change waits",
    "file": "crates/loopr/src/daemon/runner/audit/step.rs",
    "old": "let none_is_left = by_loopr",
    "new": "let none_is_left = config.max_repairs > 0 || by_loopr",
    "run": "cargo test -p loopr --lib step::tests",
    "tests": [
      "change_row_5_one_that_nobody_has_to_decide_about_is_checked"
    ]
  },
  {
    "break": "an answer without a change is taken for one",
    "file": "crates/loopr/src/daemon/runner/audit/step.rs",
    "old": "    if changes.is_empty() {\n        return None;\n    }\n    // Also when",
    "new": "    // Also when",
    "run": "cargo test -p loopr --lib step::tests",
    "tests": [
      "an_answer_without_a_change_is_a_question_also_for_a_doc"
    ]
  },
  {
    "break": "the plan can complete on an audit of the old words",
    "file": "crates/loopr/src/daemon/runner/audit/step.rs",
    "old": "    if has_an_unseen_change {",
    "new": "if false {",
    "run": "cargo test -p loopr --lib step::tests",
    "tests": [
      "after_a_change_of_the_plan_comes_another_round_before_anything_else"
    ]
  },
  {
    "break": "the stall does not name the tests",
    "file": "crates/loopr/src/daemon/runner/audit/step.rs",
    "old": "if !is_given_up || tests.is_empty() || changes.is_empty() {",
    "new": "if is_given_up || tests.is_empty() || changes.is_empty() {",
    "run": "cargo test -p loopr --lib step::tests",
    "tests": [
      "the_stall_names_a_test_that_can_hold_the_code_to_the_old_words"
    ]
  },
  {
    "break": "every change since the start counts as new",
    "file": "crates/loopr/src/daemon/runner/audit/repeat.rs",
    "old": "reviewed.map_or(0, |a| a.amendments)",
    "new": "reviewed.map_or(0, |_| 0)",
    "run": "cargo test -p loopr --lib repeat::tests",
    "tests": [
      "only_what_changed_since_the_last_look_is_a_changed_item"
    ]
  },
  {
    "break": "after a change only the goals and what was broken are due",
    "file": "crates/loopr/src/daemon/runner/audit/repeat.rs",
    "old": "if audit.due() == AuditDue::Broken {",
    "new": "if audit.follows.is_some() {",
    "run": "cargo test -p loopr --lib repeat::tests",
    "tests": [
      "after_a_change_everything_that_binds_is_due_and_the_changed_item_too"
    ]
  },
  {
    "break": "a finding about a changed item is taken over",
    "file": "crates/loopr/src/daemon/runner/audit/repeat.rs",
    "old": "finding.proof.is_some() && finding.sentence.is_none_or(|item| !changed.contains(&item))",
    "new": "finding.proof.is_some() && finding.sentence.is_none_or(|item| item < 99 || !changed.contains(&item))",
    "run": "cargo test -p loopr --lib repeat::tests",
    "tests": [
      "the_proof_of_a_finding_about_a_changed_item_is_not_taken_over"
    ]
  },
  {
    "break": "a plan takes every change",
    "file": "crates/loopr/src/daemon/runner/audit/reviewers.rs",
    "old": "applied.map(drop).map_err(|fault| fault.to_string())",
    "new": "applied.map(drop).or(Ok(()))",
    "run": "cargo test -p loopr --lib reviewers::tests",
    "tests": [
      "only_a_planning_doc_takes_a_change"
    ]
  },
  {
    "break": "the oldest change comes first",
    "file": "crates/loopr/src/summary/amendment.rs",
    "old": "plan.amendments.iter().enumerate().rev();",
    "new": "plan.amendments.iter().enumerate();",
    "run": "cargo test -p loopr --lib summary::amendment",
    "tests": [
      "the_newest_change_comes_first_and_each_says_what_became_of_it",
      "without_the_audits_only_an_applied_change_has_a_state"
    ]
  },
  {
    "break": "a missing answer reads as the limit",
    "file": "crates/loopr/src/summary/amendment.rs",
    "old": "    if !amendment.checks.is_empty() {\n        return \"not",
    "new": "    if amendment.checks.len() > 99 {\n        return \"not",
    "run": "cargo test -p loopr --lib summary::amendment",
    "tests": [
      "why_it_waits_follows_from_what_was_said"
    ]
  },
  {
    "break": "the summary has the new words alone",
    "file": "crates/loopr/src/summary/amendment.rs",
    "old": "edit(&change.was, &change.now)",
    "new": "edit(&change.now, &change.now)",
    "run": "cargo test -p loopr --lib summary::amendment",
    "tests": [
      "the_summary_has_the_old_and_the_new_words"
    ]
  },
  {
    "break": "a copy is shown with its old words",
    "file": "crates/loopr/src/summary/amendment.rs",
    "old": "format!(\"{} (changed since the build)\", change.now)",
    "new": "format!(\"{} (changed since the build)\", change.was)",
    "run": "cargo test -p loopr --lib summary::amendment",
    "tests": [
      "a_copy_of_the_plan_is_shown_with_the_words_of_today"
    ]
  },
  {
    "break": "all changes but the oldest are left out",
    "file": "crates/loopr/src/size.rs",
    "old": "in_the_plan.drain(..total - 1);",
    "new": "in_the_plan.truncate(1);",
    "run": "cargo test -p loopr --lib size::tests",
    "tests": [
      "old_changes_to_the_plan_are_left_out_first"
    ]
  },
  {
    "break": "the changes do not count for the size",
    "file": "crates/loopr/src/size.rs",
    "old": "    let mut plan = plan.clone();\n",
    "new": "    let mut plan = plan.clone();\n    plan.amendments.clear();\n",
    "run": "cargo test -p loopr --lib size::tests",
    "tests": [
      "the_changes_of_a_plan_count_for_its_size"
    ]
  },
  {
    "break": "the trace shows nothing of a change",
    "file": "crates/loopr/src/logs/trace/events.rs",
    "old": "data[\"stage\"] == \"amend-plan\"",
    "new": "data[\"stage\"] == \"amend\"",
    "run": "cargo test -p loopr --lib logs::trace",
    "tests": [
      "a_change_to_the_plan_stands_under_its_stage"
    ]
  },
  {
    "break": "nobody says why a finding was not looked for again",
    "file": "crates/loopr/src/summary/audit.rs",
    "old": "let is_closed = is_changed && finding.proof.is_some()",
    "new": "let is_closed = false && is_changed && finding.proof.is_some()",
    "run": "cargo test -p loopr --lib summary::audit",
    "tests": [
      "a_finding_that_a_change_of_the_plan_has_closed_says_so"
    ]
  },
  {
    "break": "an applied change does not reach the text of the Plan",
    "file": "crates/loopr/src/daemon/runner/audit/amend.rs",
    "old": "    plan.goal = applied.text;\n",
    "new": "",
    "run": "cargo test -p loopr --test amendment",
    "tests": [
      "a_task_that_is_the_cause_gets_new_words_and_the_plan_completes"
    ]
  },
  {
    "break": "a change is checked whatever the limit and the item are",
    "file": "crates/loopr/src/daemon/runner/audit/amend.rs",
    "old": "pub(super) async fn wait(&self, amendment: Amendment) -> Result<Option<Ended>, String> {",
    "new": "pub(super) async fn wait(&self, amendment: Amendment) -> Result<Option<Ended>, String> {\n        if self.plan.amendments.is_empty() {\n            return self.check(amendment).await;\n        }",
    "run": "cargo test -p loopr --test amendment",
    "tests": [
      "with_a_limit_of_0_and_for_a_goal_the_plan_stalls_and_nobody_is_asked"
    ]
  },
  {
    "break": "the answers of the reviewers are not saved",
    "file": "crates/loopr/src/daemon/runner/audit/amend.rs",
    "old": "        amendment.checks = checks;\n",
    "new": "",
    "run": "cargo test -p loopr --test amendment",
    "tests": [
      "an_objection_stays_and_a_missing_answer_is_asked_for_after_a_revival"
    ]
  },
  {
    "break": "the Director is not told that the plan cannot take a change",
    "file": "crates/loopr/src/daemon/runner/audit/direct.rs",
    "old": "let asking = Box::pin(ask_director(&audited, &mut audit, &history, try_change, &deps));",
    "new": "let takes_all: TryChange<'_> = &|_| Ok(());\n    let asking = Box::pin(ask_director(&audited, &mut audit, &history, try_change.map(|_| takes_all), &deps));",
    "run": "cargo test -p loopr --test amendment",
    "tests": [
      "a_change_that_the_plan_cannot_take_goes_back_to_the_director"
    ]
  },
  {
    "break": "a change is saved although its finding is gone",
    "file": "crates/loopr/src/daemon/runner/audit/amend.rs",
    "old": "if !is_as_seen || plan.status",
    "new": "if plan.status",
    "run": "cargo test -p loopr --test amendment",
    "tests": [
      "a_change_is_dropped_when_its_finding_is_dismissed_during_the_check"
    ]
  },
  {
    "break": "the plan completes on an audit of the old words",
    "file": "crates/loopr/src/daemon/runner/audit/step.rs",
    "old": "    if has_an_unseen_change {",
    "new": "if false {",
    "run": "cargo test -p loopr --test amendment",
    "tests": [
      "a_change_of_the_author_and_then_a_dismissal_lead_to_another_round"
    ]
  },
  {
    "break": "the proofs about a changed item run again",
    "file": "crates/loopr/src/daemon/runner/audit/reviewers.rs",
    "old": "repeat::run(audit, last, &changed, &checkouts)",
    "new": "repeat::run(audit, last, &[], &checkouts)",
    "run": "cargo test -p loopr --test amendment",
    "tests": [
      "a_restart_goes_on_with_all_that_is_due_and_with_the_proofs_of_the_round_before"
    ]
  },
  {
    "break": "the round after a change is concluded like any other",
    "file": "crates/loopr/src/daemon/runner/audit/reviewers.rs",
    "old": "false => Due::after_a_change(audit, config, others),",
    "new": "false => Due::of(audit, config, others),",
    "run": "cargo test -p loopr --test amendment",
    "tests": [
      "without_a_look_of_its_own_at_each_goal_and_at_the_changed_table_the_plan_stalls"
    ]
  },
  {
    "break": "the stall after a repair says nothing about the change",
    "file": "crates/loopr/src/daemon/runner/audit/step.rs",
    "old": "let gone = tests_of_the_old_words(plan, audits, works);",
    "new": "let gone: Option<String> = None;",
    "run": "cargo test -p loopr --test amendment",
    "tests": [
      "a_repair_after_a_change_cannot_remove_a_test_and_the_stall_names_both"
    ]
  },
  {
    "break": "an applied change brings no money",
    "file": "crates/agents/src/auditor/config.rs",
    "old": "self.max_cost_usd + audit.amendments as f64 * self.change_cost_usd",
    "new": "self.max_cost_usd + 0.0 * self.change_cost_usd",
    "run": "cargo test -p loopr --lib config::tests",
    "tests": [
      "each_applied_change_brings_money_for_its_round"
    ]
  },
  {
    "break": "the round after a change has the money of a Plan without one",
    "file": "crates/agents/src/auditor/config.rs",
    "old": "micros(self.limit_usd(audit) - kept)",
    "new": "micros(self.max_cost_usd - kept)",
    "run": "cargo test -p loopr --test amendment",
    "tests": [
      "a_change_brings_the_money_for_its_round_and_for_what_follows"
    ]
  },
  {
    "break": "the next round after a change is not paid",
    "file": "crates/agents/src/auditor/config.rs",
    "old": "micros(self.limit_usd(audit)).saturating_sub(spent)",
    "new": "micros(self.max_cost_usd).saturating_sub(spent)",
    "run": "cargo test -p loopr --lib step::tests",
    "tests": [
      "a_change_to_the_plan_pays_for_a_repair_after_it"
    ]
  },
  {
    "break": "the check of a change does not know of an earlier one",
    "file": "crates/agents/src/auditor/config.rs",
    "old": "micros(self.limit_usd(audit) - self.next_round_cost_usd)",
    "new": "micros(self.max_cost_usd - self.next_round_cost_usd)",
    "run": "cargo test -p agents --lib auditor::amendment",
    "tests": [
      "the_check_has_the_money_for_answers_and_leaves_the_next_round"
    ]
  },
  {
    "break": "the findings of an answer are not read",
    "file": "crates/loopr/src/daemon/runner/audit/step/named.rs",
    "old": "let lines: String = all.iter().filter_map(text).collect();",
    "new": "let lines: String = all.iter().skip(99).filter_map(text).collect();",
    "run": "cargo test -p loopr --lib step::",
    "tests": [
      "the_stall_has_the_text_of_each_finding_that_the_answer_names"
    ]
  },
  {
    "break": "every finding is one of the last round",
    "file": "crates/loopr/src/daemon/runner/audit/step/named.rs",
    "old": ".or_else(|| round_before(&tokens[..at]))\n            .unwrap_or(last);",
    "new": ".or_else(|| round_before(&tokens[..at]))\n            .map_or(last, |_| last);",
    "run": "cargo test -p loopr --lib step::",
    "tests": [
      "a_finding_is_found_in_the_ways_that_the_director_names_one"
    ]
  },
  {
    "break": "the stall does not say that the plan was changed",
    "file": "crates/loopr/src/daemon/runner/audit/step.rs",
    "old": "let newest = plan.applied_amendments().take(last.amendments).last()?;",
    "new": "let newest = plan.applied_amendments().take(last.amendments).nth(99)?;",
    "run": "cargo test -p loopr --lib step::",
    "tests": [
      "the_stall_of_a_round_after_a_change_says_that_the_plan_was_changed"
    ]
  },
  {
    "break": "the stall says twice what to do about a test",
    "file": "crates/loopr/src/daemon/runner/audit/step.rs",
    "old": "let is_said = gone.is_some() || why.contains(NO_TEST_IS_REMOVED);",
    "new": "let is_said = gone.is_some();",
    "run": "cargo test -p loopr --lib step::",
    "tests": [
      "a_stall_with_a_second_change_says_once_that_no_repair_removes_a_test"
    ]
  },
  {
    "break": "a change that nobody has seen does not stop a skipped round",
    "file": "crates/loopr/src/daemon/runner/audit/step.rs",
    "old": "if has_an_unseen_change && nobody_would_look(audits, last, config) {",
    "new": "if false && has_an_unseen_change && nobody_would_look(audits, last, config) {",
    "run": "cargo test -p loopr --lib runner::audit",
    "tests": [
      "a_change_that_nobody_has_seen_stalls_when_the_audit_is_switched_off",
      "without_the_audit_a_plan_with_new_words_does_not_complete"
    ]
  },
  {
    "break": "a skipped round has seen the change",
    "file": "crates/loopr/src/daemon/runner/audit/repeat.rs",
    "old": "let reviewed = audits.iter().rfind(|a| a.outcome == Some(AuditOutcome::Reviewed));",
    "new": "let reviewed = audits.iter().rfind(|a| a.outcome.is_some());",
    "run": "cargo test -p loopr --lib runner::audit",
    "tests": [
      "after_a_change_of_the_plan_comes_another_round_before_anything_else",
      "only_what_changed_since_the_last_look_is_a_changed_item"
    ]
  },
  {
    "break": "a repair is ordered although the plan has new words",
    "file": "crates/loopr/src/daemon/runner/audit.rs",
    "old": "&& changes(&now) == changes(plan);",
    "new": "&& changes(&now) >= changes(plan);",
    "run": "cargo test -p loopr --lib runner::audit",
    "tests": [
      "a_repair_is_not_ordered_for_a_plan_that_has_changed_since"
    ]
  },
  {
    "break": "a repair is ordered for a stalled Plan",
    "file": "crates/loopr/src/daemon/runner/audit.rs",
    "old": "&& now.status == PlanStatus::Auditing && changes",
    "new": "&& changes",
    "run": "cargo test -p loopr --lib runner::audit",
    "tests": [
      "a_repair_is_not_ordered_for_a_plan_that_has_changed_since"
    ]
  },
  {
    "break": "a write that failed is called undone in the stall",
    "file": "crates/loopr/src/daemon/runner/audit/amend.rs",
    "old": "            Err(e) => Err(format!(\n                \"the change to the plan could not be saved, or only halfway",
    "new": "            Err(e) if !e.to_string().is_empty() => Err(failed(e.to_string())),\n            Err(e) => Err(format!(\n                \"the change to the plan could not be saved, or only halfway",
    "run": "cargo test -p loopr --lib runner::audit",
    "tests": [
      "a_change_that_was_saved_halfway_is_not_called_gone"
    ]
  },
  {
    "break": "an answer is not saved with its cost",
    "file": "crates/loopr/src/daemon/runner/audit/direct.rs",
    "old": "stored.change_checks = audit.change_checks.clone();",
    "new": "",
    "run": "cargo test -p loopr --test amendment",
    "tests": [
      "an_objection_survives_a_restart_and_nobody_is_asked_again"
    ]
  },
  {
    "break": "whoever has answered is asked again",
    "file": "crates/agents/src/auditor/amendment.rs",
    "old": "        (Some(check), _) => check,\n",
    "new": "        (Some(check), Err(_)) => check,\n        (Some(_), Ok(assembled)) => check_with_a_model(plan, &assembled, proposal, audit, &of_the_model).await?,\n",
    "run": "cargo test -p agents --lib auditor::amendment",
    "tests": [
      "an_answer_that_is_in_the_audit_is_not_asked_for_again"
    ]
  },
  {
    "break": "the money is not counted again after the answers",
    "file": "crates/loopr/src/daemon/runner/audit/amend.rs",
    "old": "let is_through = is_paid && all_keep(&checks, &self.ctx.audit_config);",
    "new": "let is_through = (is_paid || true) && all_keep(&checks, &self.ctx.audit_config);",
    "run": "cargo test -p loopr --test amendment",
    "tests": [
      "a_keeps_that_leaves_too_little_for_the_next_round_applies_nothing"
    ]
  },
  {
    "break": "an opinion about the old plan still releases a finding",
    "file": "crates/loopr/src/daemon/runner/audit/repeat.rs",
    "old": "finding.opinion.take_if(|opinion| !opinion.demanded);",
    "new": "finding.opinion.take_if(|_| false);",
    "run": "cargo test -p loopr --test amendment",
    "tests": [
      "a_finding_that_was_released_is_asked_about_again_after_a_change"
    ]
  },
  {
    "break": "the round after a change has only the goals that the audit knows",
    "file": "crates/loopr/src/daemon/runner/audit/repeat.rs",
    "old": "add_goals(&mut all, &plan.goal, &goals(&plan.goal, &doc.repo));",
    "new": "add_goals(&mut all, &plan.goal, &goals(&plan.goal, &doc.repo)[..0]);",
    "run": "cargo test -p loopr --lib repeat::tests",
    "tests": [
      "after_a_change_every_goal_that_the_guard_knows_is_due"
    ]
  },
  {
    "break": "a round begins beside a dismissal",
    "file": "crates/loopr/src/daemon/runner/audit.rs",
    "old": "    let _dismissals = ctx.runners.lock().await;\n    if let Some(last) = earlier.last() {",
    "new": "    if let Some(last) = earlier.last().filter(|_| false) {",
    "run": "cargo test -p loopr --lib runner::audit",
    "tests": [
      "a_dismissal_that_is_taken_is_in_the_round_that_begins"
    ]
  },
  {
    "break": "any change closes every finding",
    "file": "crates/loopr/src/summary/audit.rs",
    "old": "let is_closed = is_changed && finding.proof.is_some() && next.follows.is_some();",
    "new": "let is_closed = (is_changed || next.amendments > audit.amendments) && finding.proof.is_some() && next.follows.is_some();",
    "run": "cargo test -p loopr --lib summary::audit",
    "tests": [
      "a_finding_that_a_change_of_the_plan_has_closed_says_so"
    ]
  },
  {
    "break": "a change waits on a Plan that has ended",
    "file": "crates/domain/src/plan.rs",
    "old": "if self.status.is_terminal() {\n            return void(\"the Plan has ended\");",
    "new": "if false {\n            return void(\"the Plan has ended\");",
    "run": "cargo test -p domain --lib amendment",
    "tests": [
      "a_change_waits_only_while_everything_is_as_it_was"
    ]
  },
  {
    "break": "the stall has the first fault of the Director's changes",
    "file": "crates/agents/src/auditor/direction.rs",
    "old": "                wrong = why;",
    "new": "                if wrong.is_empty() {\n                    wrong = why;\n                }",
    "run": "cargo test -p loopr --test amendment",
    "tests": [
      "a_change_that_the_plan_cannot_take_goes_back_to_the_director"
    ]
  },
  {
    "break": "a round that goes on forgets who has looked",
    "file": "crates/loopr/src/daemon/runner/audit/reviewers.rs",
    "old": "if audit.sentences.is_empty() {",
    "new": "if audit.sentences.len() < 99 {",
    "run": "cargo test -p loopr --test amendment",
    "tests": [
      "a_restart_goes_on_with_all_that_is_due_and_with_the_proofs_of_the_round_before"
    ]
  },
  {
    "break": "a write that failed is an error without what to do",
    "file": "crates/loopr/src/transport/handler/amend.rs",
    "old": "                    words_of_a_failed_write(&id)\n",
    "new": "                    String::new()\n",
    "run": "cargo test -p loopr --lib transport::handler::tests::amend",
    "tests": [
      "a_write_that_fails_halfway_says_that_a_restart_can_bring_the_change"
    ]
  }
]
```

## Phase 7: Scott's answer
### Design decisions
- One write for both: `crates/loopr/src/daemon/runner/audit/amend.rs:write` has the entry in `Plan.amendments`, the log line and the event, and `put_into` the words of an answer of the Director. The step of Phase 6 and `plan.amend` both call them.
- The handler holds `git_lock` and `runners` from its first read to the write, so there is nothing to compare again: `crates/loopr/src/transport/handler/amend.rs:amend`. It asks no model, so the locks are held briefly.
- The write is under `Role::Director`, the role of the operator's overrides. The status of the Plan does not change.
- A doc of the author has no audit, so its entry replaces none. With the key of Phase 6, the audit and the direction, a second doc would have taken the place of the first one: `audit/amend.rs:write`.
- A second `--accept` is known by the audit of the applied entry: only one of the last audit answers "applied already". After another round, there is "no change that waits".
- The refusals are in one order: a Plan from a goal, an open Work, the status, the last audit. An open Work says more than the status of a Plan that has one.
- A doc is a new Plan by the kind of `Fault`. The answer names the first item that differs, because the fault of a renamed phase names the item under the heading: `handler/amend.rs:first_difference`.
- The answer says that something is not taken over when the text that `apply` made is not the author's doc, but for line endings and the end of the file.
- `plan amend --doc` begins a relative path where `plan create --doc` does, and reads it with the same function: `crates/loopr/src/doc.rs:text_of`.
### Deviations
- A stalled Plan without any audit is refused. The doc names only an unfinished one. Without an audit nothing was built to the end, which is the non-goal "a change before the final audit".
- The answer has `notes` and `changed` beside the numbers of the items. The doc names no fields.
- A change of the author writes the stage `amend-plan` in the trace too, without a model call under it.
### Tradeoffs
- `--accept` also applies a change that waits only for want of an answer or of money. Refusing it would leave the author to type the same words into a doc.
- A doc is measured with `size::why_too_big` only for `--doc`. The entry that waits was saved already, and `size::fit` cuts what an answer cannot hold.
### Open questions
- The client gives up after `transport.client-request-secs`, and `plan.amend` waits for `git_lock`, which a validation after a merge of another Plan can hold for longer. The daemon still carries the command out. A second `--accept` then says that the change is applied already, and a second `--doc` that there is nothing to change.
### After the live test
Scott's order of 2026-12-31: the command waits for the daemon. It answers the open question above.
- `crates/loopr/src/transport.rs:ipc_call_that_waits` is the one way without a limit, and only `plan amend` uses it. The connection and the handshake keep `client-request-secs`, so a daemon that hangs before it has the order still ends the command.
- The notice comes after one second, on stderr. Stdout has the answer alone.
- A daemon that ends in an orderly way answers a command that still waits, before its drain of the connections, that the plan was not changed: `handler/amend.rs:amend`. One that was killed closes the socket, and the command then cannot know whether the change was applied. It says to run the command again, which tells.
- Ctrl-C does not take the order back. The daemon has it, and `handle_client` finishes an order without its client.
### After the implementation audit: the number of a change
- `--accept` takes the number of the change that the author has read. It is the place in `Plan.amendments`, counted from 1, as `loopr show` and the summary had it already: `crates/domain/src/plan.rs:number_of`. An audit id would have been a second name for the same change, and two answers about one audit would share it.
- An entry is replaced only by one of the same answer, when its reviewers are asked again. Its words are the same then, so its number never means other words.
- A change that is applied already answers `changed: false`, whichever round it came from. Before, only one of the last audit did. When another one waits, the answer names it.
- The params of `plan.amend` have `accept` as a number now. No release has the method, so the protocol version stays.
### After the focused review of Phase 7: two copies of the same text
Finding 5 of `~/.cache/review-panel/runs/9964e2bf/staff-engineer.md`, with a failing test first: the second doc brought the old words of the first one's goal back.
- The order has `after`, the number of the newest applied change that the copy has: `crates/ipc/src/method.rs:PlanAmendParams`. The daemon refuses any other number: `crates/loopr/src/transport/handler/amend.rs:why_outdated`.
- The author gives the number, and the command does not read it from the daemon by itself. A number that the command reads when it starts is the one of today, also for a file from before the last change. It would only catch two commands that wait at the same time.
- Without any applied change nothing is asked for, so the first `--doc` has the form that it had.
- `between` comes first. The same command after a lost answer finds no difference and says so, as the words for Ctrl-C promise.
### Tests proven to fail

```bite
[
  {
    "break": "a second accept says that it has changed something",
    "file": "crates/loopr/src/transport/handler/amend.rs",
    "old": "changed: false,",
    "new": "changed: true,",
    "run": "cargo test -p loopr --lib transport::handler::tests::amend",
    "tests": ["accept_applies_the_change_that_waits_and_starts_nothing"]
  },
  {
    "break": "a void change is taken for one that waits",
    "file": "crates/loopr/src/transport/handler/amend.rs",
    "old": "    match standing(named) {\n        AmendmentStanding::Waiting => {}",
    "new": "    match standing(named) {\n        AmendmentStanding::Waiting => {}\n        AmendmentStanding::Void(_) => {}",
    "run": "cargo test -p loopr --lib transport::handler::tests::amend",
    "tests": ["accept_without_a_change_that_waits_is_refused_and_says_why"]
  },
  {
    "break": "a second doc takes the place of the first one",
    "file": "crates/loopr/src/daemon/runner/audit/amend.rs",
    "old": "amendment.audit.is_some() && (&a.audit, a.direction) == its_answer",
    "new": "(&a.audit, a.direction) == its_answer",
    "run": "cargo test -p loopr --lib transport::handler::tests::amend",
    "tests": ["a_doc_with_a_changed_goal_is_applied_as_the_change_of_the_author"]
  },
  {
    "break": "a doc with another number of items is not called a new Plan",
    "file": "crates/loopr/src/transport/handler/amend.rs",
    "old": "Fault::OtherCount { .. } => format!(\"{fault}. {new_plan}\"),",
    "new": "Fault::OtherCount { .. } => fault.to_string(),",
    "run": "cargo test -p loopr --lib transport::handler::tests::amend",
    "tests": ["a_doc_that_is_a_new_plan_is_refused_and_changes_nothing"]
  },
  {
    "break": "the answer does not say what is not taken over",
    "file": "crates/loopr/src/transport/handler/amend.rs",
    "old": "if unix(&applied.text) != unix(text) {",
    "new": "if unix(&applied.text) == unix(text) {",
    "run": "cargo test -p loopr --lib transport::handler::tests::amend",
    "tests": ["what_is_no_word_is_not_taken_over_and_the_answer_says_so"]
  },
  {
    "break": "a record of any size is saved",
    "file": "crates/loopr/src/transport/handler/amend.rs",
    "old": "size::why_too_big(&whole)",
    "new": "size::why_too_big(&whole).filter(|_| false)",
    "run": "cargo test -p loopr --lib transport::handler::tests::amend",
    "tests": ["a_doc_that_makes_the_record_too_big_is_refused"]
  },
  {
    "break": "a Plan with an open Work is changed",
    "file": "crates/loopr/src/transport/handler/amend.rs",
    "old": "find(|w| !w.status.is_terminal())",
    "new": "find(|w| !w.status.is_terminal() && w.title.is_empty())",
    "run": "cargo test -p loopr --lib transport::handler::tests::amend",
    "tests": ["a_plan_that_cannot_take_a_change_refuses_both_forms_with_the_reason"]
  },
  {
    "break": "an empty reason is taken",
    "file": "crates/loopr/src/transport/handler/amend.rs",
    "old": "if reason.is_empty() {",
    "new": "if reason.len() > ipc::MAX_DOC_BYTES {",
    "run": "cargo test -p loopr --lib transport::handler::tests::amend",
    "tests": ["the_daemon_takes_one_of_the_two_forms_and_a_reason_only_with_a_doc"]
  },
  {
    "break": "the command takes a doc without a reason",
    "file": "crates/loopr/src/cli.rs",
    "old": "group = \"how\", requires = \"reason\")]",
    "new": "group = \"how\")]",
    "run": "cargo test -p loopr --lib cli::tests",
    "tests": ["an_amendment_is_accepted_or_brought_as_a_doc_with_a_reason"]
  },
  {
    "break": "an accepted change counts as one that loopr has applied",
    "file": "crates/loopr/src/transport/handler/amend.rs",
    "old": "amendment.applied_by = Some(AppliedBy::Author);",
    "new": "amendment.applied_by = Some(AppliedBy::Loopr);",
    "run": "cargo test -p loopr --test amendment",
    "tests": ["the_author_accepts_the_change_that_waits_and_the_plan_completes"]
  },
  {
    "break": "the command gives up after client-request-secs",
    "file": "crates/loopr/src/transport/client.rs",
    "old": "self.request_impl(method.into(), params, None).await",
    "new": "self.request_impl(method.into(), params, Some(self.timeouts.request)).await",
    "run": "cargo test -p loopr --test amendment",
    "tests": ["the_command_waits_for_a_merge_and_then_has_the_result"]
  },
  {
    "break": "after Ctrl-C nobody says what becomes of the change",
    "file": "crates/loopr/src/transport.rs",
    "old": "LooprError::Interrupted(self.interrupted.clone())",
    "new": "LooprError::Interrupted(String::new())",
    "run": "cargo test -p loopr --test amendment",
    "tests": ["after_ctrl_c_the_command_says_that_the_change_may_still_be_applied"]
  },
  {
    "break": "a daemon that ends lets the command wait for the merge",
    "file": "crates/loopr/src/transport/handler/amend.rs",
    "old": "() = shutdown.wait() => {",
    "new": "() = shutdown.wait(), if false => {",
    "run": "cargo test -p loopr --test amendment",
    "tests": ["a_daemon_that_ends_says_so_to_a_command_that_waits"]
  },
  {
    "break": "the error of a lost daemon does not say what to do",
    "file": "crates/loopr/src/transport.rs",
    "old": "LooprError::ClientIo(format!(\"{why}. {}\", self.no_answer))",
    "new": "LooprError::ClientIo(why)",
    "run": "cargo test -p loopr --lib transport::tests",
    "tests": ["an_order_without_a_limit_ends_with_the_daemon"]
  },
  {
    "break": "the answer after a failed write does not say that a restart can bring the change",
    "file": "crates/loopr/src/daemon/runner/audit/amend.rs",
    "old": "The file of the store can have the change all the same, and then \\\n         a restart of the daemon brings it.",
    "new": "",
    "run": "cargo test -p loopr --lib transport::handler::tests::amend",
    "tests": [
      "a_write_that_fails_halfway_says_that_a_restart_can_bring_the_change"
    ]
  },
  {
    "break": "accept applies whatever waits",
    "file": "crates/loopr/src/transport/handler/amend.rs",
    "old": "let named = number.checked_sub(1).and_then(|at| plan.amendments.get(at));",
    "new": "let named = plan.amendments.iter().rfind(|a| waits(a)).or(number.checked_sub(1).and_then(|at| plan.amendments.get(at)));",
    "run": "cargo test -p loopr --lib transport::handler::tests::amend",
    "tests": [
      "accept_applies_only_the_change_with_the_number_that_the_author_has_read"
    ]
  },
  {
    "break": "the stall prints the number of another change",
    "file": "crates/domain/src/plan.rs",
    "old": "at.unwrap_or(self.amendments.len()) + 1",
    "new": "at.unwrap_or(self.amendments.len()) + 2",
    "run": "cargo test -p loopr --lib step::",
    "tests": [
      "change_row_2_one_of_a_protected_item_is_saved_and_waits",
      "a_stall_with_a_second_change_says_once_that_no_repair_removes_a_test"
    ]
  },
  {
    "break": "an older copy takes the newest change back",
    "file": "crates/loopr/src/transport/handler/amend.rs",
    "old": "    if newest == after {\n        return None;",
    "new": "    if newest == after || true {\n        return None;",
    "run": "cargo test -p loopr --lib transport::handler::tests::amend",
    "tests": [
      "two_docs_from_the_same_text_cannot_undo_each_other"
    ]
  },
  {
    "break": "the stall does not print the number for a copy",
    "file": "crates/loopr/src/summary/amendment.rs",
    "old": "        .newest_applied()\n",
    "new": "        .newest_applied()\n        .filter(|_| false)\n",
    "run": "cargo test -p loopr --lib step::",
    "tests": [
      "the_stall_of_a_round_after_a_change_says_that_the_plan_was_changed"
    ]
  }
]
```

## Phase 8: The live test
### Design decisions
- `Store::open` makes the index of every kind of record again, and not that of the Works alone: `crates/store/src/store.rs:rebuild_indexes`. Found in the first rehearsal, before any paid call. Setting the store back removed the SQLite file, and the daemon then saw no audit of the Plan and began round 1 again. The file is a cache and in no git, so every clone of a target has the same fault, and a Plan there loses its count of repairs and the money that its audits have spent. It is older than this branch.
- Part A begins with the first row of round 3 that is finished. Three later rows have `directions: []` too, but the Director's cost is in two of them already, and it would be there twice.
- Setting the store back cuts the end off two log files and deletes `taskstore.db`. So the daemon reads a moment that was there, and no row is written by hand.
- The jail of the recorded run without Codex: its program and its login are not in it, and the installed loopr is an empty file there.
- Two fixed shares of $8.50 and not one ledger for both parts: nothing has to be read or locked by two daemons, and the sum cannot pass the cap.
- `judge.py` decides both rules by code and was frozen with the other files. The reading of the stall is mine, and the doc quotes both texts.
### Deviations
- The fix of `Store::open` is before the commit with the preparation and not between it and the results. The rehearsal found it, so both paid runs are on the fixed binary, and the preparation names its commit.
- Answer A puts "The push runs with `-c color.remote=false`" into Phase 3 and names no item. I chose `[51]`, the task that adds `browser_message`.
- Answer A also says which functions and tests go. No item names them, so the doc of Part B leaves that out.
### Tradeoffs
- The rule of Part B holds as soon as round 4 begins, and the rehearsal without a model met it. I kept the rule as the doc had it and recorded the end of the round beside it.
- I did not accept the change of Part A to go on. The rule was met, each part runs once, and Part B has the way after a change.
### Open questions
- `audit.max-cost-usd` of $10 does not hold a change that needs new code on a plan like `riki`. Round 4 cost $4.08, more than the $3.00 that `next-round-cost-usd` keeps. Before it, $3.65 were spent in Part A and $3.62 in Part B. Should the default go up, or a change get money of its own, or the stall say before `--accept` that no repair can be paid afterwards?
- The Director's change to `[51]` says that tests are removed, and a repair after a change may remove none. Should the prompt of the Director say so, or the stall of a change that waits? I touched neither: the prompt was measured.
- Eight of the 15 blocking findings of round 4 are one missing option. The conversations of the first reviewer do not know what the others have found, and each proves it again. That is so in every audit, and it costs money each time. Should a later conversation see the findings of the earlier ones?
- loopr has still never applied a change by itself with paid models. The one recorded case touches a goal in 6 of 6 answers. Is the trial of the check enough for a default of 1, or should a case that touches no promise run live first?
- The stall of a round after a change does not say that the plan was changed. `loopr show` and the summary do.
### Part C
#### Design decisions
- The target is the run `whitespace-run-20261226-160305` and not the one that the evidence of `keeps-design` was built on. It has the numbers of the goals in its Works and a background, so less is made by hand. The same two hidden tests fail on it.
- The failed repair is code and not only words. Both attempts were built, and each of the two refusals says what I measured: `hand/prove.sh` and `hand/proof.txt` in `~/.local/share/loopr/evidence/whitespace-amended-20261231`.
- `c1` ends at a `repair`. loopr could order two of them, and no change would have followed.
- One cap for both runs: `start.sh` gives `c2` what `c1` has left of $15.
#### Deviations
- The doc lets the second run begin when the Director's own answer touches a promise. I wrote before the first paid call that it begins after every `c1` without a change that loopr applied. The answer was `repair`, so the narrow words would have left Part C without a result.
- The fix of the sentence that stood twice in the stall is in Phase 6, where that text belongs.
#### Tradeoffs
- The rule holds when round 2 begins, and the rehearsal with a scripted `keeps` met it. I kept it as the doc has it. The results say how the round ended.
- I did not run a third time with the $10.64 that are left. Each run starts once, and another one would have been a search for a better result.
#### Open questions
- No Director has written a change that loopr could apply by itself, in any paid run so far: a goal in 6 of 6 answers of `riki`, `repair` in `c1`, and 29 items with a goal and four decisions in `c2`. Is the default of 1 still worth its check and its $5?
- A `design` answer ends the run also for the findings that it does not claim. In `c2` the Director said that ten findings only need a repair, and two repairs were left. Should loopr order that repair before it stalls?
- 65 findings are 17 defects, and 15 were 5 in Part B. The round costs about $4 each time, most of it for proofs of what is known. Should a later conversation see what the earlier ones have found? It is older than this plan, and the doc leaves it.
- A stall with 65 findings and 29 changed items has 55,578 characters. Should it group the findings by their sentence?
### After the implementation audit
- C6 and C7 are words in the doc. The Blast Radius has the config that started before and does not now, and the one that warns. The Summary, the criterion and the Resolved Decisions say that Part C passed with a stored answer, and the line under Parts A and B says from when it is.
- The live test was not run again after the fix round. Its rules are about the steps (the check is asked, the change is applied, a round begins), and `cargo test -p loopr --test amendment` has each of them with scripted models on the fixed code.
### Tests proven to fail

```bite
[
  {
    "break": "the index of Bundle is not made again at the open",
    "file": "crates/store/src/store.rs",
    "old": "    inner.rebuild_indexes::<Bundle>().await?;\n",
    "new": "",
    "run": "cargo test -p store --test reopen",
    "tests": [
      "every_record_is_found_by_its_parent_after_the_cache_was_deleted"
    ]
  },
  {
    "break": "the index of CheckRun is not made again at the open",
    "file": "crates/store/src/store.rs",
    "old": "    inner.rebuild_indexes::<CheckRun>().await?;\n",
    "new": "",
    "run": "cargo test -p store --test reopen",
    "tests": [
      "every_record_is_found_by_its_parent_after_the_cache_was_deleted"
    ]
  },
  {
    "break": "the index of Review is not made again at the open",
    "file": "crates/store/src/store.rs",
    "old": "    inner.rebuild_indexes::<Review>().await?;\n",
    "new": "",
    "run": "cargo test -p store --test reopen",
    "tests": [
      "every_record_is_found_by_its_parent_after_the_cache_was_deleted"
    ]
  },
  {
    "break": "the index of Tick is not made again at the open",
    "file": "crates/store/src/store.rs",
    "old": "    inner.rebuild_indexes::<Tick>().await?;\n",
    "new": "",
    "run": "cargo test -p store --test reopen",
    "tests": [
      "every_record_is_found_by_its_parent_after_the_cache_was_deleted"
    ]
  },
  {
    "break": "the index of Audit is not made again at the open",
    "file": "crates/store/src/store.rs",
    "old": "    inner.rebuild_indexes::<Audit>().await?;\n",
    "new": "",
    "run": "cargo test -p store --test reopen",
    "tests": [
      "every_record_is_found_by_its_parent_after_the_cache_was_deleted"
    ]
  },
  {
    "break": "the index of OperatorNote is not made again at the open",
    "file": "crates/store/src/store.rs",
    "old": "    inner.rebuild_indexes::<OperatorNote>().await?;\n",
    "new": "",
    "run": "cargo test -p store --test reopen",
    "tests": [
      "every_record_is_found_by_its_parent_after_the_cache_was_deleted"
    ]
  }
]
```
