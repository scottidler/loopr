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
