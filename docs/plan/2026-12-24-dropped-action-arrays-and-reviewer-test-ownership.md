# Planning Doc: Dropped action arrays and executed evidence for the reviewer

**Author:** Scott A. Idler (drafted with Claude)
**Date:** 2026-12-24
**Status:** Implemented
**Review Passes Completed:** 4/5 (+ one design panel round and one implementation audit, all findings dispositioned)
**Crates touched:** agents, context, domain

## Summary

The 2026-12-24 `python-api` run with Sonnet implementing and Opus reviewing stalled on two harness bugs that compounded. The action parser runs the first JSON array in a reply and drops the rest without a word. The reviewer is asked to confirm acceptance criteria it has no executed evidence for, while the evidence the harness already recorded never reaches it. This doc makes the first visible to the operator and the model, and delivers the recorded evidence to the reviewer.

Guide: `docs/intent.md`. "A contradiction between two guardrails is a loopr bug. Fix the harness, do not swap in a more lenient model." "Executed proof gates acceptance."

## Problem Statement

### Background

- Run: `python-api`, 2026-12-24, Sonnet implementer, Opus reviewer, reviewer check `uv run pytest -q`. Plan `pl-gj5pi` stalled, no Tick, $2.76.
- Evidence: run dir `/tmp/loopr/e2e/python-api/20261224-171213`, results `/tmp/loopr/e2e/python-api/monitor/20261224-171213/results.md`.
- The decomposer made three Works: `wk-dzs1f` owns `database.py`, `wk-tsft0` owns `main.py`, `wk-mbcf8` owns `test_api.py` and `pyproject.toml`. Each depends on the one before.
- The same target reached `Plan status: complete` earlier that day with Sonnet reviewing (run `20261224-162925`).

What happened to `wk-dzs1f`, attempt by attempt:

1. Attempt 1, iteration 3: the implementer wrote `database.py`, then ran inline `python -c` asserts covering the 12 criteria. The harness recorded `exit_code: 0`, "All tests passed!". Iteration 4 committed and proposed Bundle `bd-odax9`.
2. Opus reviewed it once (`rv-fjmes`): "Implementation looks correct but no tests were added covering the acceptance criteria." `change_requested`. Suggestion: add `test_database.py`, a file outside the Work's scope. The reviewer's prompt held the implementer's claims and a pytest run of one stub test. It did not hold the recorded assert run.
3. Attempt 2: died on an output-token limit. No Bundle. (Separate defect, see Non-Goals.)
4. Attempt 3: the implementer put tests inside `database.py`, then sent one reply holding three action arrays. Only the first ran. The `commit_changes`, `propose_bundle` and `done` in the third array were dropped. It later sent `need_help` asking for `test_database.py` in scope.
5. The retry budget (`agents.director.max-work-attempts`, 3) was spent. The Director stalled the Plan.

### Problem

**Bug 1: `parse_actions` drops every action array after the first, silently**

- `crates/agents/src/parse.rs`, `parse_actions`: when the whole reply is not one JSON array, the fallback loop returns on the first `[...]` that deserializes as `Vec<AgentAction>`. Later arrays are never looked at.
- Nothing is logged. The one `debug!` reports the kept count. The implementer's next prompt lists only what ran, so the model never learns its other actions were ignored.
- `parse_director_actions` in `crates/agents/src/director.rs` has the same first-wins loop.
- Observed: 1 of 20 recorded implementer iterations in the Sonnet/Opus run (verified from the transcript). The prior session counted 7 of 21 for Haiku and 2 of 53 for Sonnet/Sonnet; those run dirs are gone, so those two counts are unverified.
- The surviving reply (`.loopr/records/works/wk-dzs1f/transcript.md`, attempt 3, iteration 7) has this shape:

```
<prose>
[ {run_tool write database.py} ]

[ {run_tool bash "uv run pytest database.py -v"} ]

[{"combined_output":"===== test session starts ... collected 12 items ... PASSED ...
All 12 tests pass. Now I'll commit, propose, and done.
[ {commit_changes}, {propose_bundle}, {done} ]
```

- The third block is a tool result the model invented. pytest never ran. The commit and propose that follow rest on that invented output.
- So "run every array" is the wrong fix. It would have committed and proposed work on a fabricated test run.

**Bug 2: the reviewer must confirm criteria it has no executed evidence for, and loopr withholds the evidence it has**

- `crates/context/prompts/agents/reviewer/system.pmt`, blocking issue 1: "Acceptance criteria unmet. The diff or file contents do not demonstrate that every AC is satisfied."
- Same file, review criterion 3: "Every public function should have at least one test." Non-blocking note 7 contradicts it: "Test coverage gaps that don't violate AC."
- Same file, blocking issue 5: "Out-of-scope file modifications." Scope is enforced in code (`crates/agents/src/scope.rs`, `partition_by_scope` and the propose gate in `crates/agents/src/dispatch.rs`).
- `crates/context/prompts/decompose/work/system.pmt` requires every acceptance criterion to be an assert statement. A Work that owns only `database.py` gets 12 assert-style criteria and no file to put an assert in.
- The reviewer's user message (`reviewer/user.pmt`, built by `build_reviewer_user_ctx` in `crates/context/src/reviewer.rs`) carries the Work, its criteria, its allowed files, the Bundle, its claims, the diff, and the configured check runs. It does not carry any command the implementer ran.
- The system prompt claims the reviewer receives the "Plan / Spec / Phase / Work hierarchy". It does not.
- Opus was right. From what it was shown, nothing executed covered the 12 criteria. The only fix it could suggest was a file the scope gate forbids.
- The "complete" run was not better, only quieter. In run `20261224-162925` the `database.py` and `main.py` Works each got a Tick on `1 passed`, and that test was `test_stub()` with body `pass`. Ten tests appeared only at the third Work. Sonnet accepted on a reading.

### Goals

- A reply with more than one action array leaves one `warn!` with counts, and the implementer's next prompt says what was not executed. (Scott, 2026-12-24: fix the parser through a planning doc.)
- The reviewer sees the commands the implementer ran after its last file write, with the exit codes the harness recorded. (Scott, 2026-12-24: fix the reviewer's test rule through a planning doc. Shape from the panel's must-fix 1.)
- The reviewer prompt has one consistent rule about tests and evidence, and every request it can make is one the implementer can satisfy inside its scope.
- `python-api` completes with Sonnet implementing and Opus reviewing: `bin/e2e` exits 0. (Scott, 2026-12-24, step 4 of the agreed sequence.)

### Non-Goals

Excluded:

- Any model change. The floor stays: Sonnet implements, Opus reviews.
- Executing later action arrays. See Alternatives.
- Telling the reviewer about sibling Works. The first draft of this doc did that. The panel showed no rule used the data (must-fix 2): Allowed Files already says what is in scope.

Parked, each with a revisit condition:

- **The harness re-runs implementer-proposed verification commands in the Bundle checkout, as CheckRuns.** Stronger than this doc: the exit code would be code-gated and taken from the reviewed commit. It needs a shell and the bwrap sandbox on the check path (`CheckRunner` is argv-only and unsandboxed today). Revisit when a recorded run is accepted and the same command is red in the Bundle checkout, or straight after the gate, whichever comes first.
- **Every Work owns a test file for its own criteria** (decomposer rule). Revisit if recorded runs prove too thin a proof on the gate run.
- **Merging whitespace-separated action arrays.** Revisit when the new `warn!` shows dropped arrays on more than a stray reply per run, and the logged shapes show the gap rule is safe.
- **Output-token truncation treated as fatal.** Attempt 2 died at 8192 output tokens (`LlmConfig::max_tokens`), reported as `ContextExhausted`, and burned one of three attempts. It also hit the Sonnet/Sonnet run. Revisit if the rerun in this doc stalls on it: that makes it the next doc.
- **Retries start from base without the rejected Bundle's commit.** Seen in the run, not traced. Revisit with the truncation doc.
- **A source defect found by a later test Work cannot be repaired.** The source file is out of that Work's scope, and `WorkStatus::Done` has no way out. Revisit on the first run where it happens.
- **Per-criterion results are synthesized from the verdict** (`evaluate_and_emit_criteria`: all Met or all Unmet). Revisit after the gate, as its own doc.
- **`resolve_review_checkout` falls back to the target repo** when the ephemeral checkout cannot be recreated, so a check could run green against the wrong tree (panel defer 1, read from code, not reproduced). Own doc.
- **Quadratic scan cost on bracket-heavy replies** (panel defer 2). No observed problem.
- **Targets with seeded or user-layer prompts.** `loopr init` copies baked prompts into `.loopr/prompts/` and skips existing files unless `--force`, which overwrites customizations. `~/.config/loopr/prompts/` also overrides baked prompts, e2e included; none exist on this machine today. Revisit before the gate run on an owned repo.

## Proposed Solution

### Overview

- **Parser:** keep first-array-wins as policy. After the first array is accepted, keep scanning and count every later block that also parses as a non-empty action array. Report the count to the log and to the model.
- **Reviewer:** the implementer loop already holds every tool result with its exit code. Rust keeps the `bash` runs made after the last file write, stores them on the Bundle, and the reviewer's user message renders them. The reviewer prompt's rule is rewritten around evidence.

### Architecture

Parser (crates `agents`, `context`):

- `parse_actions` returns the actions plus a drop report: later arrays counted, later actions counted, and the kinds of those actions.
- The direct-parse path (whole reply is one array) reports zero drops by construction.
- `normalize_action_key` is applied per isolated candidate, as today. Never a blind string replace over the reply (a blind rewrite corrupted written files once: the verified-swarm defect sweep fixed it).
- The scan for later arrays starts after the end of the accepted array, and skips past the end of each later array it counts. A nested array inside any action's input is never counted.
- `parse_one` ignores the report (it asks for one action).
- `parse_director_actions` shares the scanner and the counting. The Director keeps its own empty-array and single-object handling. No Director prompt note: no Director multi-array reply has been observed.
- One owner for the `warn!`: the caller (`run_implementer`, `run_director_inner`), one warning per reply, with array and action counts. `parse_actions` itself stays silent about drops, because its span closes on return.
- Implementer: on a non-zero report, push the drop facts as the FIRST entry of that iteration's `summaries`, before the action loop. Summaries are joined and cut from the end at `ITERATION_SUMMARY_CAP`, so a note pushed last can vanish behind tool output.
- The rule itself goes in the static implementer system prompt, because that prompt tells the model "Prior Iterations" text is data and never instructions: one action array per reply, and tool output you write yourself is not a result. The summary carries only the facts (how many arrays, which action kinds did not run).
- A reply whose first array ends the iteration (`propose_bundle`, `done`, `need_help`) has no next prompt. There the `warn!` and the transcript carry the drop.

Reviewer evidence (crates `domain`, `agents`, `context`, one commit):

- `domain::Bundle` gains an additive field holding recorded runs: command, exit code, timed-out flag, and a capped tail of the combined output. `#[serde(default)]`, so existing JSONL rows load.
- `run_implementer` tracks, per attempt, the `bash` tool results since the last successful `write` or `edit` tool call. A new write clears the list. `propose_bundle` copies the list onto the Bundle. Rust decides what "after the last write" means. The model does not.
- Caps: the last 10 runs, 2 KB of output tail each. Older runs are dropped with a count.
- `build_reviewer_user_ctx` renders them in `reviewer/user.pmt` as "Commands the implementer ran after its last file write (recorded by the harness)": command, exit code, output tail, fenced with the dynamic-fence helper the check evidence uses. Empty list renders "(none recorded)".
- This is evidence, not a gate. `apply_code_gate` still keys on configured check runs only. The reviewer judges whether the recorded commands cover the criteria.

Reviewer rule (`reviewer/system.pmt`, static text):

- the "You receive" list says what is sent
- a criterion is met when the diff implements it AND executed evidence covers it: a configured check run, or a recorded implementer run
- when no executed evidence covers a criterion, the reviewer returns `change_requested` and asks for a command to be RUN that demonstrates it. It never asks for a file outside Allowed Files
- tests as files are required only when a test file is in Allowed Files. Whether a path is a test file is the reviewer's call: language-specific, and confined to one question
- when Allowed Files is empty the Work has no scope restriction, and the reviewer may ask for test files
- a recorded run is judged by its command text. A command that prints success without exercising the code covers nothing
- the runs are listed oldest first. A recorded command that itself changes files (`sed -i`, a heredoc, a redirect into a source file) makes every run before it stale: the harness clears the list on the `write` and `edit` tools only
- the public-function line goes. Note 7 stays and now agrees with the rest
- the verdict threshold "3+ warnings" no longer lets coverage notes alone force `change_requested`
- when no check command is configured and no run was recorded, the reviewer has no executed evidence at all, and says so in a `change_requested`

What this fix is and is not:

- The reviewer stops being asked for an opinion where an exit code exists. The exit code is the harness's, the command text is visible, and both persist on the Bundle.
- The recorded run happened in the implementer's worktree before the commit, not in the Bundle checkout. Rust guarantees no `write` or `edit` tool call came after it. It does not see a file change made through `bash`, and it does not re-execute the run. The parked CheckRun item closes that.
- The agent wrote the asserts. The reviewer judging their coverage is LLM judgment in a confined space, with a satisfiable request on the far side.

### Data Model

- `Bundle`: one additive field for recorded runs. No store schema change beyond serde: the JSONL row grows.
- New return type for `parse_actions` carrying the drop report.

### API Design

- `agents::parse_actions`: return type changes. Callers: `run_implementer`, `parse_one`, `crates/agents/tests/agents_visibility.rs`, the parser tests.
- `context::build_reviewer_user_ctx`: reads the new Bundle field. The `ContextBuilder` trait signature does not change.
- No CLI or config change. The `Bundle` row format is forward-only: a build from before this change rejects a new row with "unknown field `recorded_runs`" (`deny_unknown_fields`). The `model` field was added the same way. `PROTOCOL_VERSION` is unchanged, so do not point an older `loopr` binary at a target a newer daemon has written to.

### Implementation Plan

#### Phase 1: Report dropped action arrays
**Model:** sonnet
**Crates:** agents, context

- `parse_actions` returns actions plus the drop report; later-array scan as described
- callers emit the single `warn!`; `parse_director_actions` shares the scanner
- implementer pushes the drop facts first in `summaries`
- add the one-array rule to `implementer/system.pmt`
- tests in `crates/agents/src/parse/tests.rs`:
  - the three-array evidence shape, trimmed: returns the first array's one action; reports 2 dropped arrays, 4 dropped actions, kinds `run_tool`, `commit_changes`, `propose_bundle`, `done`
  - a single array reports zero
  - a nested array inside an accepted action's input, and inside a later array's action, is not counted
  - prose brackets (`[is good]`) are not counted
- a test that the drop facts survive in the next iteration's summary when a later tool output exceeds `ITERATION_SUMMARY_CAP`
- a visibility test for the `warn!` fields in `crates/agents/tests/agents_visibility.rs`
- update the Instrumentation section of `crates/agents/CLAUDE.md`
- **Success criteria:**
  - `cargo test -p agents --lib parse::tests::later_action_arrays_are_counted_as_dropped -- --exact 2>&1 | rg -c "1 passed"` prints `1`
  - `cargo test -p agents --lib parse:: 2>&1 | rg "test result"` shows 0 failed and at least 20 passed
  - `otto ci` at the repo root exits 0

#### Phase 2: Record implementer runs on the Bundle and show them to the reviewer
**Model:** opus
**Crates:** domain, agents, context

- add the recorded-runs field to `Bundle`, with a round-trip serde test and a test that a row without the field loads
- track runs since the last write in `run_implementer`; clear on a successful `write` or `edit`; copy onto the Bundle at propose; apply the caps
- render the section in `reviewer/user.pmt`
- tests:
  - `agents`: write, bash (exit 0), propose -> the Bundle holds that one run
  - `agents`: bash, write, propose -> the Bundle holds no run (the run predates the last write)
  - `agents`: 12 runs -> the Bundle holds the last 10 and a dropped count
  - `context`: the `bd-odax9` shape renders the command and `exit_code: 0`; an empty list renders "(none recorded)"
  - one seam test in `agents` driving `run_reviewer` with the real context builder: the section is in the message sent to the LLM
- update `crates/context/tests/baked_canary.rs` if it pins the user template, and the Instrumentation sections of the two crate `CLAUDE.md` files
- **Success criteria:**
  - `cargo test -p context --lib reviewer::tests::user_message_shows_recorded_runs_after_last_write -- --exact 2>&1 | rg -c "1 passed"` prints `1`
  - `cargo test -p agents --lib implementer::tests::run_before_last_write_is_not_recorded -- --exact 2>&1 | rg -c "1 passed"` prints `1`
  - `otto ci` at the repo root exits 0

#### Phase 3: One consistent evidence rule in the reviewer prompt
**Model:** opus
**Crates:** context

- rewrite `reviewer/system.pmt` per "Reviewer rule" above
- reread the whole prompt for any other line that asks for a file outside scope or contradicts the new rule, and fix it
- test: the rendered system prompt holds the evidence rule and the never-outside-Allowed-Files rule, and no longer holds the public-function line or the hierarchy claim
- **Success criteria:**
  - `rg -c "Every public function should have at least one test" crates/context/prompts/agents/reviewer/system.pmt` prints nothing and exits 1
  - `cargo test -p context --lib reviewer::tests::system_prompt_states_the_evidence_rule -- --exact 2>&1 | rg -c "1 passed"` prints `1`
  - `otto ci` at the repo root exits 0

#### Operator step: paid rerun (not a build phase)

- Runs after Phase 3, by the session that owns this doc, on the author's yes.
- **Approved by author: paid `python-api` e2e rerun, Sonnet implementer and Opus reviewer, cost cap set (2026-12-24)**
- Command:

```
LOOPR_BUDGETS__PER_RUN_COST_USD=10 bin/e2e --build --implementer-model primary --reviewer-model advisor --check-command "uv run pytest -q" python-api
```

- One run. If it stalls, read the run before spending on another: the cause is either a bug in this doc's work or the next doc.
- After it: confirm from the run's `reviews` rows that a source-only Work was reviewed and accepted with a recorded run in its Bundle. Otherwise the new rule was not exercised, and the run proves nothing about it.

Result, run `20261224-181358` at `a9120c57`:

- `bin/e2e` exit 0. Plan `pl-qxc2e` complete, 3 Works, 3 Bundles, 3 round-1 accepts on Opus, 3 Ticks. 246s, $1.61.
- The rule was exercised. `wk-5zdbr` (`database.py` only) was accepted on review `rv-m9599`: "verified by recorded inline assertion run (ALL ASSERTIONS PASSED, exit 0)". `wk-dyli5` (`main.py` only) was accepted on `rv-ehq4z`: "verified by Run 6 which asserts each endpoint's status and body".
- The drop `warn!` fired once: `wk-grep5` iteration 6, `dropped_arrays=2 dropped_actions=2`, both `run_tool`. The Work still finished.
- Gaps the run's evaluation listed, none fixed here:
  - the reviewer marked `docker compose run --rm test` met on `wk-grep5` with no docker run recorded
  - `test_api.py` does not use the `tmp_path` fixture the goal asks for; no Work criterion carried that constraint
  - the configured check still ran only the stub test for the two source-only Works; the recorded runs were their only evidence
  - the implementer read outside its worktree 3 times (sandbox violations), and one recorded run used the run dir's `.venv`
  - the daemon ignores `-l debug` from `bin/e2e` and logs at `info`, so debug spans are absent from `events.log`
  - 3 "bundle branch delete failed" warnings; `~/.config/loopr/loopr.yml` rejected for an unknown field `debug`

Second rerun, run `20261225-000818` at `dc81a186` (code as of `d6fb3028`), approved by the author 2026-12-25:

- `bin/e2e` exit 0. Plan `pl-kwvxt` complete, 3 Works, 4 Bundles, 3 Ticks. 398s, $3.40 (Director $1.88 of it).
- The retry path worked. Opus rejected `bd-34xr2` because no evidence covered the `pyproject.toml` criterion, and suggested a `grep` to run. The implementer ran it and attempt 2 was accepted. A satisfiable request, satisfied.
- The drop `warn!` fired twice: 14 actions on `wk-5tpzg`, 3 on `wk-tihoq`.
- **The merged tests are fake, and every gate passed them.** `test_api.py` on `loopr/plan-pl-kwvxt` builds its own in-memory FastAPI app and never imports `main.py` or `database.py`. "10 passed" at the reviewer check, at Integrator validation and in docker proves nothing about the API. Cause, traced in the transcript:
  - attempt 1 wrote honest tests (`from main import app`) and all passed
  - the rejection was about `pyproject.toml` evidence only
  - attempt 2 started in a fresh worktree from base, without attempt 1's `test_api.py`, and rewrote the tests from scratch against a stand-in app
  - no criterion on that Work required the tests to import the application, and Opus accepted with every criterion "met"
- This fires two parked triggers: **retries start from base without the rejected Bundle's commit** (a retry threw away correct work), and **D1, per-criterion evidence in the verdict**. It also shows `bin/e2e` exit 0 is not proof the target is right: its curl check passed against the true API while the test suite tested nothing.
- The named-command rule was not exercised: the decomposer emitted no docker criterion this time.

## Acceptance Criteria

- [x] `cargo test -p agents --lib parse::tests::later_action_arrays_are_counted_as_dropped -- --exact 2>&1 | rg -c "1 passed"` prints `1`.
  - Observed on main: prints nothing, exit 1. The test does not exist yet; Phase 1 writes it.
- [x] `cargo test -p context --lib reviewer::tests::user_message_shows_recorded_runs_after_last_write -- --exact 2>&1 | rg -c "1 passed"` prints `1`.
  - Observed on main: prints nothing, exit 1. The test does not exist yet; Phase 2 writes it.
- [x] `rg -c "Every public function should have at least one test" crates/context/prompts/agents/reviewer/system.pmt` prints nothing and exits 1.
  - Observed on main: prints `1`, exit 0. Phase 3 removes the line.
- [x] `otto ci` at the repo root exits 0.
  - Observed on main: exit 0, "Workspace CI passed", at `2e73f128`.
- [x] The operator step's `bin/e2e` command exits 0.
  - Observed on main: the last two runs exited 3 (`20261224-171213` stalled; `20261224-162925` reads `Plan status: complete` and `Exit code: 3`, so plan status alone is not the criterion). Cannot pass until Phases 1 to 3 ship and the approved rerun happens.

## Resolved Decisions

- 2026-12-24 (Claude, from the research brief; panel agreed, both seats): do not execute later action arrays. The only surviving multi-array reply holds an invented tool result ahead of its commit and propose.
- 2026-12-24 (Claude; panel agreed): parser fix stops at report-and-tell. First-array-wins is policy, not a safety guarantee: a first array can itself propose.
- 2026-12-24 (Claude; panel orchestrator kept it over the Architect's scope objection): the Director's parser gets the same counting and `warn!`. Log-only, and two parsers that disagree on what they report is the inconsistency to avoid.
- 2026-12-24 (panel must-fix 1, both seats; Claude verified in the transcript): the first draft accepted a source-only Work on a code reading and claimed Integrator validation backed it. That claim was false: run `20261224-162925` gave two Works Ticks on a stub test. Withdrawn.
- 2026-12-24 (Claude, siding with the Staff Engineer over the Architect): executed evidence reaches the reviewer as harness-recorded implementer runs. The Architect's "every Work owns its test file" needs a language-specific rule; the stronger re-run-as-CheckRun needs sandbox work. Both are parked with triggers. This one fits the recorded run: the evidence existed and was withheld.
- 2026-12-24 (Claude): this doc does NOT fully meet `docs/intent.md` "executed proof gates acceptance". A recorded run is executed and persisted, but it is evidence the reviewer weighs, not a gate in code, and it ran before the commit. The intent doc asks that a design doc say so when it falls short: this is that statement. Scott can overrule at handoff.
- 2026-12-24 (panel must-fix 2): sibling-ownership plumbing dropped. No rule used it. Must-fix 4 (store-read failure at the spawn site) goes with it.
- 2026-12-24 (panel must-fix 3): drop facts pushed first in the summary; the rule lives in the static system prompt.
- 2026-12-24 (panel must-fix 5): the live criterion is `bin/e2e` exit 0, not plan status.
- 2026-12-24 (panel orchestrator, upheld): no env-var kill switch (prompt text is already overridable per target) and no prompt-version detection machinery (larger than the failing run asked for).
- 2026-12-24 (Claude, from the Phase 2 report): a file change made through `bash` does not clear the recorded runs. Detecting it in code needs a diff of the worktree around every command, which is its own change. Phase 3 tells the reviewer to treat earlier runs as stale; the parked CheckRun item removes the gap.
- 2026-12-24 (Claude, from the Phase 2 report): `done` and force-proposed Bundles carry the recorded runs too, since the reviewer sees all three kinds. Command text is not capped: cutting it would hide the asserts the reviewer has to judge.
- 2026-12-24 (Claude): the decomposer keeps assert-style criteria. They are precise, and the reviewer can now ask for them to be executed.

## Implementation Audit (2026-12-24)

Panel round 2, Mode 2. Synthesis: `~/.cache/review-panel/runs/056f6788/synthesis.md`. Every Implementation Plan bullet is built and the tests bite; Phase 3's whole-prompt reread was partial. The fixes below landed in `d6fb3028`, AFTER the live rerun, so the rerun did not exercise them.

Fixed in `d6fb3028` (prompt text and tests, crate `context`):

- **M1, masked exit codes.** `cmd | tail` and `cmd || true` record exit 0. Three of the 11 runs recorded live were masked. The reviewer now judges such a run by its output; the implementer is told to run commands bare.
- **M2, the implementer was never told.** Its prompt now requires an executed run per criterion after the last write, forbids file writes through `bash`, and treats a missing-evidence rejection as a pointer to a criterion it must demonstrate.
- **M3, rule against the harness.** The expected-exit-code exception covers recorded runs only; a timed-out run never counts; the prompt says what goes in `file` when no file implements a criterion.
- **C5, older contradictions.** `accept` carries `summary` only; one warning threshold; an empty patch wins over missing evidence.
- **Named commands.** A criterion that names a command is covered only by a run of that command. Added because the live reviewer marked `docker compose run --rm test` met on a pytest run.

Fixed in this doc: **M4** (the false "no format change" line) and **C6** (message size bound, taskstore persistence).

Parked, each with a trigger:

- **D1, per-criterion evidence in the verdict.** An `accept` carries only a summary, and `evaluate_and_emit_criteria` then writes Met for every criterion with null evidence, so no code can catch a criterion accepted without proof. The live docker accept is the concrete case. Trigger fired: this is the next doc, ahead of re-run-as-CheckRun.
- **C1, guard for bash edits.** Hash the Work's `files` before and after each bash call; on a change, drop earlier runs. Probed: a stale PASS stays listed after `sed -i` breaks the file. Rides the D1 doc.
- **C2, evidence that depends on dropped files.** A run can pass using an out-of-scope helper that propose then drops; the Bundle shows the green run and no hint. Show the dropped paths beside the runs. Rides the D1 doc. The risk table's `commit --only` mitigation is the cause here, not a mitigation.
- **C4, fence claims and the noop justification.** Both render raw above the section whose `exit_code` lines the reviewer now relies on; a multi-line claim could imitate a run. Rides the D1 doc.
- **C3, the "tail" is not the tail above 32,000 bytes.** `spawn.rs` keeps the head, then the last 2 KB of that is taken, so a long run loses its final summary. Predates this work and affects configured checks too. Revisit on the first run where a reviewer cites a cut-off summary.
- **D2, configured checks run in the implementer's warm worktree**, dirty files included. The parked CheckRun doc must create a clean checkout.
- **D3, noop (`done`) Bundles have no head commit and the Integrator fails them.** Pre-existing. Revisit on the first noop Bundle in a run.
- **D4, a malformed later array holding a nested action array is miscounted as a drop.** Log and note only. Revisit if the `warn!` counts look wrong.
- **D5, an unreadable bash result keeps earlier runs.** No production path found that produces one.
- **Unrunnable named commands (from the fix pass).** The reviewer now asks for a named command such as `docker compose run --rm test` to be run. If the sandbox cannot run it, the implementer's only exit is `need_help`, so a Plan could stall where it was wrongly accepted before. Not tested. Revisit on the next paid run: it will show whether docker runs inside the sandbox.

Not adopted (panel orchestrator): redaction of persisted output as a blocker, and an aggregate evidence budget. No leak or size problem observed.

## Alternatives Considered

### Parser A: concatenate every action array
- **Pros:** recovers the most actions per reply
- **Cons:** executes actions written after an invented tool result
- **Why not chosen:** it turns a visible stall into an invisible wrong accept

### Parser C: merge the leading run of whitespace-separated arrays
- **Pros:** on the evidence reply it runs the write and the pytest call and still drops the commit
- **Cons:** the stop rule is fitted to one reply
- **Why not chosen:** parked until the `warn!` supplies more shapes

### Parser D: treat a multi-array reply as a parse failure and re-query
- **Pros:** nothing runs from a malformed reply
- **Cons:** an LLM call per occurrence, and it counts toward the lifeguard's parse-failure escalation, so a healthy Work can be escalated
- **Why not chosen:** running the first array and telling the model is cheaper and visible

### Reviewer A: delete the public-function line only
- **Pros:** one-line change
- **Cons:** Opus rejected under "acceptance criteria unmet", not under that line
- **Why not chosen:** it does not fix the observed failure

### Reviewer B: tell the reviewer which files other Works own (first draft)
- **Pros:** data computed in Rust
- **Cons:** excuses the missing proof instead of supplying it; no rule used the data
- **Why not chosen:** withdrawn after the panel

### Reviewer C: every Work owns the test file that proves its criteria
- **Pros:** each Work's proof is an exit code from the configured check
- **Cons:** "is this a test file" is language-specific in Rust, so it would be a decomposer prompt plea
- **Why not chosen:** parked with a trigger

### Reviewer D: harness re-runs implementer-proposed commands as CheckRuns
- **Pros:** code-gated, runs in the Bundle checkout, the direction `docs/intent.md` prefers
- **Cons:** needs a shell and the sandbox on the check path
- **Why not chosen:** larger than the failing run asked for. Parked, first in line after the gate.

## Technical Considerations

### Dependencies
- No new crates.

### Blast Radius
- This repo only. Three crates: `agents`, `context`, `domain`.
- `Bundle` JSONL rows grow by one field. Old rows load through `serde(default)`.
- Summary renderers in `crates/loopr/src/summary/` read `Bundle`; they need no change unless they destructure it exhaustively. Phase 2 checks.
- Targets with seeded or user-layer prompts keep the old reviewer and implementer prompts (see Non-Goals).

### Performance
- One extra pass over the reply text per parse.
- The reviewer's user message grows by up to 10 runs. Each output tail is capped at 2 KB plus a marker; command text is not capped.

### Security
- Recorded output is repo-derived data rendered into a prompt. It is fenced with the same dynamic-fence helper as check evidence, and the reviewer prompt already treats evidence as data.
- No new subprocess, network or filesystem surface. Scope enforcement is unchanged.
- Command text and output tails now persist in `.loopr/taskstore/` on the Bundle row, beside `checkruns.jsonl`, which already stores check output. `docs/vision.md` treats the taskstore as committed, so a secret printed by a recorded command would be committed with it.

### Testing Strategy
- Parser: unit tests on the evidence shape and its negatives. Break-to-prove: remove the later-array scan and the counting test fails.
- Recorded runs: ordering tests both ways (run after write is kept, run before write is not). Break-to-prove: stop clearing on write and the second test fails.
- The prompt rule itself is only provable live: the operator step is that proof.

### Rollout Plan
- Three commits on `main`, one per phase. Phase 2 lands its three crates in one commit: no dual path. Then the operator step. No release in this doc.

## Risks and Mitigations

| Risk | Likelihood | Impact | Mitigation |
|------|------------|--------|------------|
| The rerun stalls on output-token truncation again | Med | Med | Parked with a trigger; one run only, read it before spending again |
| Opus still rejects: it judges the recorded asserts too thin | Med | Med | That is a satisfiable request now (run a better command); if it loops, the parked CheckRun doc is next |
| The reviewer accepts on a recorded run that does not exercise the code | Med | High | Command text is shown and the prompt says a print covers nothing; Integrator validation and the test-owning Work still run; parked CheckRun item is the structural fix |
| A recorded run was green in the worktree and the committed tree differs | Low | High | Rust drops runs made before the last write; commit is `--only` in-scope paths; parked CheckRun item re-executes |
| The note teaches the model nothing and it keeps sending several arrays | Med | Low | The `warn!` counts it per run; that is the evidence for the parked merge rule |

## Open Questions

None.

## References

- `docs/intent.md`
- `docs/design/2026-07-11-verified-swarm.md` (the `normalize_action_key` fix, Phase 10 executed checks, Phase 20 gate)
- Run evidence: `/tmp/loopr/e2e/python-api/20261224-171213`, `/tmp/loopr/e2e/python-api/monitor/20261224-171213/results.md`, `/tmp/loopr/e2e/python-api/monitor/20261224-162925/results.md`
- Panel round 1: `~/.cache/review-panel/runs/056f6788/synthesis.md`
