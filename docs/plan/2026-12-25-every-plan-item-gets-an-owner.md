# Planning Doc: Every item of the plan gets an owner

**Author:** Scott A. Idler (drafted with Claude)
**Date:** 2026-12-25
**Status:** Implemented
**Review Passes Completed:** 5/5 (+ one panel round, all findings dispositioned)
**Crates touched:** decomposer, context, domain, loopr, agents (tests only)

## Summary

The decomposer rewrites the plan into Works in its own words, and nothing checks what it left out. In the fourth `whitespace` run it lost two requirements that the merged code then broke. This doc numbers the items of the plan, makes the decomposer assign every one, rejects a reply that skips one, and copies the assigned items into the Works word for word.

## Problem Statement

### Background

- The implementer and the reviewer see a Work's brief, its criteria and its files. They never see the plan.
- `docs/plan/2026-12-25-work-brief-and-criteria-coverage.md` made the brief reach both agents. It parked showing them the goal until "a run where the brief itself lost a requirement of the goal".
- The fourth `whitespace` run is that run (`docs/plan/2026-12-25-whitespace-comparison-run.md`).

### Problem

Two lines of the plan (`goal.md` in the run directory) are in neither Work, in no form:

- **Line 38:** "Never scan or rewrite a file that today's walk skips (subset)". Lines 81 and 220 say the same and are gone too. The merged fixer rewrites a file outside the target, through a symlinked folder.
- **Line 138:** "`otto ci` exits 0". The merged code fails `cargo fmt --check`.

About ten more items were lost or weakened. None of them showed in the score.

**Cause:** `parse_and_validate` (`crates/decomposer/src/decompose.rs`) checks titles, files, dependencies and that there are criteria. It never compares the Works with the plan. After it, the plan is gone.

**What this does not prove:** that the lost line caused the symlink bug. `/plan:build` had the whole plan and made the same mistake. Operator step 2 measures whether that one line changes the reviewer's verdict.

### Goals

- No item of the plan disappears without a trace. Each one is owned by a Work, or listed as background with a reason.
- Both agents read the plan's own words for what they own.
- I can see what the decomposer called background, and why a Plan stalled.

### Non-Goals

Excluded:

- Mistakes in the plan itself. They caused 7 of the 9 failed checks of that run.
- A check of whether an item was assigned to the right Work, or rightly called background. That is judgment, except for goals, non-goals and decisions, which their headings name. Operator step 1 measures it.
- Changing the check commands of the `whitespace` run. `otto ci` there would have caught the format failure, but the comparison needs the same configuration each time.

Parked:

- **A second model call that audits the decomposition.** Trigger: operator step 1 shows a requirement marked as background.
- **One Work per phase of a `/plan:create` doc.** Already next in the list of the brief doc. It would take most of this assignment away from the model. The items and the copying stay useful for it.

## Proposed Solution

### Overview

```text
goal text
  -> loopr splits it into numbered items
  -> decomposer: Works, and for every item an owner or a reason
  -> loopr: any item missing? reject, retry twice at most with the numbers
  -> loopr copies the items into brief and criteria, word for word
  -> implementer and reviewer: the goals, non-goals and decisions in it are binding
```

### Items (`decomposer/src/items.rs`)

- An item is a bullet, a numbered entry, a paragraph, a table, a block quote or a fenced block. A nested bullet is an item of its own.
- A table is one item, because its rows can depend on each other ("The first row that matches wins").
- A wrapped line belongs to the open item. A fence is one item, whatever is in it. A fence that never closes runs to the end.
- A paragraph that ends in a colon right before a list, table, quote or fence is a lead-in. It is context for the items under it and not an item: "When it is not valid:" means nothing alone, and the list means something else without it.
- A bullet or numbered entry that ends in a colon and has bullets under it is a lead-in too, bold or not: "**Success criteria:**" means nothing alone. One with a finished sentence before the colon stays an item, because that sentence can be a requirement.
- Headings and blank lines are not items. A heading with nothing under it is one, because then the heading is all there is.
- Each item keeps its context: the headings above it, the lead-in, any other paragraph right before its list, and the text of its parent bullets. Without that, the Non-Goal "Reading `.ignore` files" reads like a task.
- The text is copied without its bullet mark, checkbox and outer indentation. The number of a numbered entry stays, and so does the indentation inside a fence.
- Every item goes into the prompt of the decomposer in its place in the plan, with its number in front: `[23] Never scan or rewrite ...`. Item numbers are not line numbers. The number stays with the item in the brief and the criteria, so a lost or doubled one can be traced.
- No new crate. The saved plan of the fourth run has 114 items under these rules, and five recent docs in `docs/plan/` have 150 to 270. Counted with a throwaway script.

### The reply of the decomposer (`tool.rs`)

- Each child gets `plan_requirements`: entries of `items` (numbers and ranges, such as `["21-24", "60"]`) and `part`.
- `part` says in one line which part of the items this Work builds. It can be left out when one Work owns the items whole. When several Works own an item, each one has to say its part, or "all of it".
- Each child gets `plan_criteria`: numbers and ranges.
- The reply gets one list `background`: entries of `items` and `reason`.
- Ranges, because one entry per item would cost about 5,000 output tokens for this plan, and ranges cost about 1,000. The reply so far had 4,764, and the limit is 20,000.

### The check (`decompose.rs`)

A reply is rejected when:

- an item has neither an owner nor a background entry
- an item has both
- a number is outside the list, or a range cannot be read
- a background entry has a blank reason
- a background entry names an item under a heading or lead-in for goals, non-goals or decisions. The plan itself says what these are, so this needs no judgment
- a fenced block, a table or a quote is a criterion
- an item has several owners, and one of them does not say its part
- no item at all is owned by a Work
- a success criterion under a heading "Phase N" or "Step N" goes only to Works that own nothing else of that phase, while another Work owns something of it. Criteria outside such a heading are not checked this way

Plan criteria count for the existing check that a Work has criteria. An item that a Work lists as requirement and as criterion counts as criterion.

A goal with one item skips the check, and the brief stays as the model wrote it. So a long goal in one paragraph can still lose a sentence. Loopr's input is a plan, and a plan has items.

### The retry

- Today the model gets the goal and the error, but not its own reply. It starts over, and can lose another item. The retry will show its last reply too. After an API error or a cut-off reply there is none, and the retry shows only the error, as today.
- The error is cut at 2,048 bytes (`RETRY_ERROR_MAX_BYTES`). It names all missing numbers first, and then quotes as many items as fit.
- Two retries, shared with API errors. Each shows the last reply and its errors. After the third failure the Plan stalls, and the reason is stored (see "What I see"). `loopr plan override <plan-id> --to active` decomposes it again.

### What the agents see

- The brief is the model's text, then a section "From the Plan" with the Work's requirement items, in the order of the plan, under their headings:

```text
## From the Plan

Problem Statement > Goals
- [23] Never scan or rewrite a file that today's walk skips (subset)

Technical Considerations > Testing Strategy
- [98] Walker semantics: unit tests, one guard each (Phase 1). Exit codes end to end ...
  This Work's part: the unit tests of the walker. Also given to "Phase 2: End-to-end tests".
```

- Criteria items go to the end of the acceptance criteria, on one line each, with number and headings in brackets. One that the model wrote as well, in the same words, is dropped. The rule "assert statements, NOT prose" is about the criteria that the model writes itself.
- The section "What specifies this Work" is rewritten as one rule, the same in both prompts. An added paragraph would contradict it. The new text:

> The acceptance criteria and the Brief together specify this Work. Apply both. A criterion that is silent does not cancel the Brief.
>
> The Brief can end with a section "From the Plan": the user's own words. The text before it was written by the decomposer. Where the two conflict, "From the Plan" wins. Where a criterion conflicts with the decomposer's text, the criterion wins on that point only. Where a criterion conflicts with "From the Plan", do not choose: quote both sentences, the Implementer in `need_help`, the Reviewer in an `error` issue. Where two sentences of "From the Plan" conflict, meeting either one is enough.
>
> An item can say "This Work's part". Then only that part is this Work's job.
>
> Binding, everywhere in the Brief: behaviour visible from outside the program; where persistent data lives and its schema; a module the code must use or must not use; a public name, signature or file that the Brief explicitly asks for. Binding in "From the Plan" as well: every goal, non-goal, decision and success criterion. The headings say which is which, and a non-goal says what not to build.
>
> Advice: sample code, examples, suggested algorithms, private helper names, code structure, anything offered as an option or as "simplest". When the Brief corrects itself, the correction replaces the earlier text.

- The two paragraphs after that stay as they are, "If you cannot tell whether a sentence is binding, treat it as advice" included. The plan of the fourth run has a wrong example (`a[`), and a builder who departs from it is right.

### What I see

- `Plan` gets two fields. `loopr show <plan-id>` and the Plan's `summary.md` print both.
  - `background`: item number, text, headings and reason. "Not recorded" (an old Plan, or a failed write) looks different from "none".
  - `stalled_reason`: set by every step that stalls a Plan, and cleared when it is active again. There are three: a failed decomposition, the Director, and the operator's override. Today the reason of a failed decomposition is only in the daemon log and the trace.
- `decompose` returns the Works and the background. The handler reads the Plan again. If it is no longer active, nothing is saved and nothing starts. Else it writes the background first and then the Works: after a crash in between, the Plan has no Works, and the daemon decomposes it again at start.
- When only the background cannot be written, the daemon warns and goes on. The trace has the same list.
- When something is wrongly in there, I abandon the Plan, reword the item and submit it again. There is no command to move an item.
- `plan create` cannot print it, because it answers before the decomposition starts. It prints one line on stderr that names the `show` command.

### Prompts

- `decompose/work/system.pmt` and `user.pmt` become `rules.pmt` and `plan.pmt`. `loopr init` copies prompts into a target and the copy wins, so an old copy would never mention the numbers and every Plan would stall. The old names go to `RETIRED_PROMPTS`.
- `agents/reviewer/system.pmt` becomes `rules.pmt`, for the same reason: an old copy would judge by the old rule without a word. The implementer's `rules.pmt` keeps its name, because no release has had it yet.
- `agents/reviewer/user.pmt` becomes `bundle.pmt`: an old copy would hide the whole Brief from the reviewer.
- The daemon's warning names the new file for each old one. Today its text is about the implementer only.
- New rules for the decomposer:
  - Every numbered item goes to each Work that must meet it, or to background with a reason.
  - An item is a criterion only when one command can show it. Everything else is a requirement.
  - A command over the whole repo goes to every Work whose own files can make it fail. The Work that builds the phase in which the command is listed is always one of them.
  - A note on the scope of the whole plan goes to every Work.
  - Goals, non-goals and decisions are requirements. Background is history, recorded observations, alternatives that were not chosen, and work that the plan puts elsewhere.

### Implementation Plan

#### Phase 1: Split the plan into items
**Model:** opus
- `items.rs` as above, a pure function. Saved plan of the fourth run as `crates/decomposer/tests/fixtures/whitespace-goal.md`. The original is public in `tatari-tv/whitespace`.
- **Success criteria:**
  - Every line of the fixture that is not blank and not a heading is in exactly one item, or is a lead-in that is in the context of the items under it.
  - Line 46 has "Non-Goals" in its context, and line 138 is an item of its own.
  - Line 8, the quote with the scope of the plan, is one item. Line 87, "Error handling:", is the lead-in of the two bullets under it.
  - Tests for wrapped lines, nested bullets, tables, quotes, lead-ins, an indented fence, a fence with blank lines and `#` inside, an open fence, a heading with nothing under it, Windows line ends, and a one-sentence goal.

#### Phase 2: Ask for owners and check them
**Model:** opus
- Schema, prompts with new names, the check, the errors, the retry with the last reply. `crates/decomposer/CLAUDE.md` follows.
- **Success criteria:**
  - One test per reason for rejection, one where the retry repairs the reply, and one where the first try was an API error.
  - A Work whose only criteria are plan criteria is accepted.
  - With 300 missing items, the error in the retry prompt still names every number.
  - The scripted replies of the existing tests, whose goals are one sentence, pass unchanged.
  - A target with an old copy of the prompts decomposes, and the daemon warns about the copy.

#### Phase 3: Copy the items and make them binding
**Model:** opus
- Brief, criteria, the new rule in both prompts, the reviewer's new prompt name, the comment on `Work.brief`.
- **Success criteria:** a daemon test `plan_text` with a scripted decomposer and the fixture passes. In it, line 38 is word for word in the prompts of the implementer and the reviewer, and line 138 is a numbered criterion. Line 223, given to two Works, shows each its own part and the name of the other. The rule is identical in both prompts, and a target with an old copy of the reviewer's prompt gets the new rule.

#### Phase 4: Show the background and the reason of a stall
**Model:** opus
- `Plan.background`, `Plan.stalled_reason`, the order of the writes, the summary, `show`, the line on stderr.
- **Success criteria:**
  - Both fields survive a reopened store, and an old row without them loads.
  - A Plan that was abandoned during the decomposition gets no Works and starts nothing. One whose background could not be written still starts.
  - After two rejected replies, `show` prints the missing item numbers. Each of the three ways to stall leaves a reason, and reviving the Plan clears it.

#### Phase 5: The live tests
**Model:** opus
- `crates/decomposer/tests/live_plan_items.rs`: three decompositions of the fixture, scored against a list of expected owners that is written down before the first run. Ignored by default.
- `crates/agents/tests/live_reviewer_plan_text.rs`: the reviewer on the first Work of the fourth run, as recorded: its own commits (`c5aa1da` to `da11bdb`), brief, criteria, runs and checks. Ignored by default. Three arms, as in `live_reviewer_brief.rs`:
  - A: as recorded, plus "From the Plan" with line 38 as its only item
  - B: the same as A, with the symlink write fixed in the code
  - C: as recorded
- `otto ci` is a criterion in none of them. This code fails it, so no arm could be accepted.
- The judge tells a refusal over the symlink from one over something else.
- **Success criteria:** an offline twin of each runs in `otto ci` with scripted replies, and fails when its judge is broken on purpose.

### After the build

Paid steps, not build phases.

#### Operator step 1: three decompositions
- Approved by author: standing approval in CLAUDE.md, three paid decompositions (2026-12-25)
- The last one cost $0.09. These have longer replies.
- Expected, written into the test before the run: line 38 is a requirement of the walker Work, and line 138 one of its criteria. Line 8 goes to every Work. No goal is background, and no non-goal that says what this change must not do. Line 223 has a part per owner. The alternatives that were not chosen are background.
- Reported per run: requirements called background, missing owners, owners too many, and whether the first try passed.
- Pass: in all three, lines 38 and 138 are where they belong, no item that the list expects at a Work is background, and not every item went to every Work.

- **Result, first try (2026-12-26, `60c01d15`, $0.62): FAIL.** The first reply was rejected in all three runs.
  - Items 57 and 72 had no owner in any run. Both are the bare label "**Success criteria:**", which should not be an item. That spent the only retry.
  - Run 1: line 138 went only to the second Work. Line 8, the scope note, was called background.
  - Run 2: the retry sent `children` as a string with JSON in it, so nothing could be read, and the Plan would have stalled.
  - Run 3: 15 requirements were called background: five non-goals, eight decisions, and lines 220 and 223. Lines 38 and 138 were where they belong.
  - Fixed after it: the lead-in rule for bullets, the check on goals, non-goals and decisions, a sentence on commands, and reading `children` when it arrives as a string.

- **Result, second try (2026-12-26, `b058aa19`, $0.57): FAIL, on one item.** Each run had a usable reply after the retry, no requirement was called background, and line 38 was where it belongs.
  - Run 3: line 138, a success criterion of the plan's Phase 1, went only to the Work that builds Phase 2.
  - The first reply was rejected in all three runs again: line 48 had no owner, and decisions were called background.
  - Changed after it: the check on the success criteria of a phase, and a second retry.

- **Result, third try (2026-12-26, `6581cb17`, $0.73): PASS in all three runs.** Lines 38 and 138 are where they belong, and no requirement is background.
  - The first reply was rejected in all three runs, as before. Run 1 needed one retry, runs 2 and 3 needed both.
  - Run 2 did not give line 173, the pinned CI version, to the Work that owns `ci.yml`. That is reported and does not fail a run.
  - The three tries used the same plan that the fixes were made on. Another plan has not been tried.

#### Operator step 2: nine reviews
- Approved by author: standing approval in CLAUDE.md, nine paid reviews (2026-12-25)
- The review of this Work cost $0.16.
- Pass: A is refused over the symlink, B and C are accepted, each in at least two of three.
- If A is accepted, the line does not help the reviewer. The doc then claims complete Works and nothing more.
- If C is refused over the symlink, the reviewer can find it without the line. If B is refused over something else, that is reported apart. Both are inconclusive, not a failure of the feature.
- It does not show how a whole "From the Plan" section does. The next `whitespace` run does.
- **Result (2026-12-26, `60c01d15`, $1.12): FAIL.** All nine reviews accepted. A was accepted three times, so line 38 does not make the reviewer see the symlink write. B and C passed. This doc therefore claims complete Works and nothing more.

## Acceptance Criteria

- [x] `cargo test -p decomposer plan_items` passes with at least 8 tests.
  - Observed on main: `cargo test -p decomposer plan_items` runs 0 tests, 2026-12-25. Phases 1 and 2 add them.
- [x] `cargo test -p loopr --test plan_text` passes.
  - Observed on main: `cargo test -p loopr --test plan_text` finds no such test target, 2026-12-25. Phase 3 adds it.
- [x] `rg -l 'From the Plan' crates/context/prompts` prints the implementer's and the reviewer's rules.
  - Observed on main: `rg -l 'From the Plan' crates/context/prompts` prints nothing and exits 1, 2026-12-25. Phase 3 adds them.
- [x] Operator step 1 passes.
  - Observed on main: cannot run, `no test target named live_plan_items`, 2026-12-25. Phase 5 adds it, and the paid run is approved under operator step 1. In the one decomposition on record, the fourth run's, neither line appears.

- [x] The result of operator step 2 is in this doc, whichever way it went.
  - Observed on main: cannot run, `cargo test -p agents --test live_reviewer_plan_text` finds no such test target, 2026-12-25. Phase 5 adds it.

## Resolved Decisions

- 2026-12-25 (Scott): write this plan now. The decision rules of the fourth run name "proof that tests can fail" as next. That stays next after this.
- 2026-12-25 (Claude): numbered items over the whole goal for both agents, see Alternative 1.
- 2026-12-26 (Claude, after the second try of operator step 1): two retries instead of one. The panel's second retry waited for how often the first reply passes: never, in six runs. One more call costs about $0.10, a stalled Plan costs a person's time.
- 2026-12-26 (Claude, after operator step 1): the trigger of the parked second model call was met. A check by heading comes first, because it is code and catches 13 of the 15 items. The second call stays parked until a rerun shows that this is not enough.
- 2026-12-25 (Claude, panel): both seats keep the numbered items. All six must-fix findings are in the text: one rule instead of an added paragraph, the reviewer's prompt renamed too, a fair step 2, a named part per owner, a stored reason for a stall, and rules for quotes, lead-ins and tables.
- 2026-12-25 (Claude, panel): in doubt a sentence stays advice, as today. Goals, non-goals, decisions and success criteria are binding by name, and that covers line 38.
- 2026-12-25 (Claude, panel): of the cheap wins, all ten are in the text.
- 2026-12-25 (Claude, panel): not done now: a second retry (done on 2026-12-26, see above), an upgrade procedure for the Plan's fields, and measuring the growth of the prompts.
- 2026-12-25 (Claude, panel pushback): Codex wanted a goal with one item checked as well. With one item there is nothing to assign, and the limit is written down.
- 2026-12-25 (Claude, panel pushback): Gemini said that the harness runs each criterion and overrides the reviewer. It does not. It runs the configured checks and looks at the evidence that the reviewer cites.
- 2026-12-25 (Claude): `plan create` does not wait for the decomposition to show the background. That would bring back the request timeouts.

## Implementation Audit

2026-12-26, panel round 2, on `6d5fb6bc`. One review, not two: Codex reached its time limit and gave no answer. Gemini read the code, and the panel agent tested the leads in Codex's trace.

- Fixed in `75aba14e`, `ac71795d` and `08a646b8`: a criterion lost repeated spaces, an old background could survive a restart, an old copy of the reviewer's `user.pmt` hid the Brief, a "**Model:**" line counted as building a phase, background items lost their lead-in, an owned parent bullet was marked `(context)`, and a Plan abandoned between two writes started its Works.
- Not changed, D1: a decision that is no work on the code, such as "write this plan now", must go to a Work. Code cannot tell it from a decision that binds the code, and losing one of those is the worse mistake.
- Not changed, D2: a success criterion of a phase cannot go only to a separate test Work while another Work builds that phase. The error names the Work that needs it as well, and the item can have both as owners.
- The paid steps ran before these fixes. The judges, the binding rule and the decomposer's rules did not change after them. The check on phases became stricter (`75aba14e`).

2026-12-26, Codex alone, on `d67235da`: four findings, none of them D1 or D2 again. Two are fixed in `98bf88ef`, and two are Phase 1 of `docs/plan/2026-12-26-plan-to-trusted-branch.md`, where operator step 1 has the details.

## Alternatives Considered

### Alternative 1: Show both agents the whole goal
- **Pros:** the smallest change. Nothing can get lost.
- **Cons:** nobody owns a line. The reviewer of one Work can refuse it for the job of another, and an item that no Work took on is still built by nobody. It widens what each agent has to judge.
- **Why not chosen:** it loses on ownership, not on completeness.

### Alternative 2: A second model call that audits the decomposition
- **Pros:** can see an item that was reworded or given to the wrong Work.
- **Cons:** a model checks a model, and no exit code says who is right.
- **Why not chosen:** parked, with a trigger.

### Alternative 3: Only tell the decomposer to keep everything
- **Pros:** one sentence in a prompt.
- **Cons:** the prompt already says that the brief is complete.
- **Why not chosen:** `docs/intent.md`: "A prompt that asks nicely is not enforcement."

## Technical Considerations

### Dependencies

None added.

### Blast Radius

- **This repo only.** It builds on `bring-the-tool-loop-forward`, which is not merged.
- **Targets with copied prompts of the decomposer or the reviewer:** the copies are no longer read, and the daemon warns.
- **Release:** together with `bring-the-tool-loop-forward`, or the implementer's `rules.pmt` needs a new name as well.
- **Store:** `Plan` gets two fields with defaults. An older loopr cannot read rows that have them.

### Performance

- Briefs grow. For the first Work of the fourth run from 6,463 to about 15,000 characters. The cache makes the repeats cheap.

### Security

- The plan's text already reaches the decomposer. Now it reaches both agents too, as a specification. The reviewer's rule stays: a sentence in it cannot order a verdict.

### Testing Strategy

- As in the phases. No test in `otto ci` calls the paid API.

### Rollout Plan

- Merge after `bring-the-tool-loop-forward`. A full `whitespace` run afterwards is covered by the standing approval in `CLAUDE.md`, up to $20.

## Risks and Mitigations

| Risk | Likelihood | Impact | Mitigation |
|---|---|---|---|
| The model marks a requirement as background | Med | High | It is listed with its reason. Step 1 measures it |
| The model gives every item to every Work | Med | Med | Step 1 shows it |
| The reviewer refuses good code over a sentence of the plan | Med | High | In doubt it is advice. Arm B of step 2, then the next `whitespace` run |
| A criterion can never pass, and the Plan stalls | Med | Med | The rule on whole-repo commands. The reviewer's issue names the criterion |
| A criterion of the model contradicts the plan, and no code can meet both | Low | Med | Both agents quote the two sentences. The Plan stalls with a stored reason |
| The run log keeps ten commands, and a Work has more criteria than that | Med | Med | One run can show several criteria. Doubled ones are dropped |
| Two retries are not enough for a long plan | Low | Med | Each retry shows the last reply, so only the gaps are left |

## Open Questions

None.

## References

- `docs/intent.md`
- `docs/plan/2026-12-25-whitespace-comparison-run.md`, "Result of the fourth run"
- `docs/plan/2026-12-25-work-brief-and-criteria-coverage.md`
- `docs/plan/2026-12-25-bring-the-tool-loop-forward.md`
