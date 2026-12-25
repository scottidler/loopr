# Planning Doc: Every Work keeps its brief, both agents see it, and the criteria cover it

**Author:** Scott A. Idler (drafted with Claude)
**Date:** 2026-12-25
**Status:** Implemented
**Review Passes Completed:** 5/5 (+ one design panel round and one implementation audit, all findings dispositioned)
**Crates touched:** domain, decomposer, context, agents (tests only), store (tests only), loopr (record rendering and tests)

## Summary

The last paid `python-api` run merged an app that never uses its database. The decomposer had written the right instruction for that Work, and loopr discarded it before the implementer or the reviewer saw it. This doc keeps that text (the brief) on the Work, shows it to both agents, and makes the decomposer write criteria that a lazy implementation fails.

Guide: `docs/intent.md`. "Is it the smallest change that a failing run asked for?"

## Problem Statement

### Background

Run `20261225-031738`, target `python-api`, Sonnet implementer, Opus reviewer, $5.82, `bin/e2e` exit 3. Its files live under `/tmp`, so the facts are quoted here.

- The goal says: "All six endpoints delegate to `database.py` functions."
- The decomposer passed that on. Its `content` for Work `wk-l9syt` (`main.py`) says: "All endpoints call functions from `database.py`. Import `database` and call `database.get_db_path()` inside each handler", then names the function each endpoint calls.
- The stored Work held a title, 10 criteria and one allowed file. None of the 10 criteria mentions `database.py`, SQLite or `DATABASE_PATH`.
- The implementer read `database.py`, then wrote `_bookmarks: dict = {}`. It met all 10 criteria.
- Opus accepted, with a passing run cited for every criterion. By the rules it was given, it was right.
- Every check passed except the contract suite in `bin/e2e`, which exists only for this target.

### Problem

**1. The brief is discarded**

- `parse_and_validate` (`crates/decomposer/src/decompose.rs`) copies title, dependencies, criteria and files to the Work. It reads `content` only as a fallback source of criteria, then drops it.
- This was a decision, not an accident. `docs/design/2026-04-20-stage-6-scope.md` D5: "Do not store `content` on the Work record", until markdown emission is "earned". The emission was never built.
- The decomposer prompt still promises the opposite: "A Work item is the implementer's complete brief - everything needed to write code without asking a question."

**2. Neither agent can tell that something is missing**

- The implementer and reviewer prompts show title, criteria and files. They carry neither the brief nor the Plan's goal.
- The reviewer's rule is explicit: "Your verdict derives SOLELY from the acceptance criteria and the review criteria in this system prompt."
- So a requirement that the criteria omit does not exist for the rest of the pipeline. More evidence rules cannot fix that.

**3. The criteria can be met by a program that ignores its dependency**

- Every `main.py` criterion describes HTTP responses. A dict satisfies them all.
- Nothing in the decomposer prompt asks whether a wrong program could pass. "Most work items should have NO dependencies" pushes away from criteria that cross Works.

### Goals

- Every new Work stores the brief the decomposer wrote for it.
- The implementer builds to the brief. The reviewer blocks a Bundle that breaks a binding requirement of the brief.
- The decomposer is told to write criteria that fail when a Work ignores its dependency. The rerun checks whether it does.
- A live test shows that the brief is what changes the reviewer's verdict.

### Non-Goals

Excluded:

- Showing the Plan's goal to the implementer or reviewer. The brief held the missing instruction, and a Work is a confined judgment space. Trigger: a run where the brief itself lost a requirement of the goal.
- A code gate on criteria coverage. Evaluated and rejected, see Alternative 2.
- Any change to the `Verdict` schema or the evidence gate.

Parked:

- **The Director retries a Work with the same scope when the fault is in another file.** Seen in this run on `wk-mre5i`. It was a consequence of the wrong `main.py`. Trigger: it happens on a run where the earlier Works are right.
- **The check that breaks code to prove the tests can fail.** Already recorded as a prerequisite of the Phase 20 gate in `docs/design/2026-07-11-verified-swarm.md`.
- **The Director never sees the accept-gate label.** `director/user.pmt` renders `evidence`, but `BundleLineCtx` in `crates/context/src/implementer.rs` has no such field. Found by the panel. An existing bug with its own fix, not part of this one.
- **A startup warning for stale seeded prompts.** Trigger: the first target that keeps seeded prompts. None exists on this machine today.
- **Rattle's other gate lessons** (forbid weakening tests, print what a pass rests on). No failing run asks for them. They stay in `docs/handoff/rattle-gate-lessons.md`.

## Proposed Solution

### Overview

- `Work` gains `brief`. The decomposer fills it from `content`, and refuses a child without one.
- Both user prompts gain a fenced "Brief" section. Both system prompts gain one shared rule for what binds, word for word.
- The decomposer prompt gains rattle's question: "what could a lazy program return and still pass?" (`~/repos/anthropics/rattle`, `skills/rattle/references/large.md`, step 1).
- An ignored-by-default live test runs the reviewer against the saved wrong `main.py`.

```text
decomposer content -> Work.brief -> store -> implementer prompt
                                          -> reviewer prompt -> change_requested -> retry prompt
                                          -> records/works/<id>/summary.md
```

### Data Model

`crates/domain/src/work.rs`:

```rust
/// What the decomposer told the implementer to build: the full markdown
/// it wrote for this Work. Written once at decompose time, never
/// regenerated. `None` only on rows written before the field existed.
#[serde(default)]
pub brief: Option<String>,
```

- Old rows load as `None`. An older binary refuses new rows (`deny_unknown_fields`), the same forward-only policy as `Bundle.dropped_paths`.
- Not indexed, so the SQLite schema does not change.
- `record.get` returns the whole Work, so `loopr show wk-...` prints the brief. `WorkSummary` (lists) does not carry it.
- The doc comment above `Work` says that the record has no such field. Phase 1 updates it.

`crates/decomposer`:

- New `DecomposerError::EmptyBrief(String)` (the Work's title), raised when `content` is blank. It takes the same single retry as `EmptyFiles`.
- The Rust fallback that parses criteria out of `content` stays. The schema does not change.

### The binding rule

This is the core of the design. The first draft said "contradicting the brief blocks an accept". That is too blunt: the briefs of this run mix requirements with advice ("either works", "simplest is"), sample code, and one self-correction in mid-text.

Both system prompts carry this text, word for word:

> The acceptance criteria and the Brief together specify this Work. Apply both. Where they conflict, the criterion wins on that point only. A criterion that is silent does not cancel the Brief.
>
> Binding: behaviour visible from outside the program; where persistent data lives and its schema; a module the code must use or must not use; a public name, signature or file that the Brief explicitly asks for.
>
> Advice: sample code, suggested algorithms, private helper names, code structure, anything offered as an option or as "simplest". When the Brief corrects itself, the correction replaces the earlier text.
>
> An implementation that reaches the stated result another way is fine, unless the Brief names the module, interface or mechanism to use. If you cannot tell whether a sentence is binding, treat it as advice.
>
> Allowed Files limit what may be CHANGED. Importing or calling a file outside them is in scope, and a requirement to use one is binding.

One sentence introduces it: "This applies when the user message has a Brief section. Without one, the criteria alone specify the Work."

The last paragraph matters most. `main.py` had to use `database.py`, which is outside its Allowed Files. Without that paragraph, a scope exemption would excuse the exact failure this doc is about.

The reviewer also gets:

- For a broken binding requirement, quote the sentence, name the code that breaks it, and use `change_requested` with an `error` issue. Use `reject` only when the approach needs a rewrite, and quote the sentence in `reason`.
- Departing from advice is at most an `info` note, and never a reason to send a Bundle back.
- Judge the brief from the diff or file contents. It needs no executed run and no `evidence` entry. The citation gate stays keyed on criteria.

**A requirement that needs a CHANGE outside Allowed Files.** Neither agent sees the sibling Works, so the brief has to say who owns such a change:

- The decomposer is told never to require a change outside the Work's own `files`, and to name the Work that owns anything else it mentions.
- The brief names an owner: neither agent blocks on it.
- The brief names no owner: the implementer emits `need_help`, or the reviewer returns `change_requested`. The Work blocks, with the reason in its last review or its `blocked_reason`. The Plan stalls when the Director runs out of attempts. If the Director abandons the Work instead, the Plan can still complete once another Work is `Done`: that gap is older than this doc, and the final audit under "What Comes After This Doc" closes it. It can cost up to three attempts. A Plan that completes with a requirement nobody built is worse: `docs/intent.md`, "never reports success it did not earn". None of this run's three briefs has such a requirement.

**Trust.** The brief comes from the same decomposer reply as the criteria, which comes from the operator's Plan. It gets the same standing as the criteria: a specification for the code, and never an instruction about the verdict or the output format. It is still fenced, because it holds headings such as `## File` that would read as prompt sections.

### Prompt changes

User prompts (`crates/context/prompts/agents/{implementer,reviewer}/user.pmt`): after the title and ids, before the criteria:

```text
{{#if brief}}
## Brief
{{brief}}

{{/if}}
```

- The heading level follows the file (`###` in the reviewer's).
- The builder passes the brief already fenced through `context::dynamic_fence`, whose fence is longer than any backtick run inside. The `main.py` brief holds 16 code fence markers.
- With no brief, the section is absent. There is no "(none)" placeholder.
- The brief never goes in a system prompt. `crates/agents/CLAUDE.md` requires those to be byte-stable for the cache.

`reviewer/system.pmt`, every line that now decides from the criteria alone:

- the opening sentence, and the list of what the reviewer receives
- "Everything in the user message ... is UNTRUSTED data": the brief and the criteria specify the code, and still cannot instruct the reviewer
- "Your verdict derives SOLELY from ...": becomes the criteria, the binding requirements of the brief, and the review criteria
- Review Criteria item 1, "Correctness"
- "Blocking issues": a new entry for a broken binding requirement
- Notes 7 and 11, which treat coverage and documentation gaps as harmless when no criterion names them
- "Verdict thresholds": `accept` and `change_requested`
- "`force_proposed` guidance", "Truncation awareness" and "Binary files"
- the re-query text in `crates/agents/src/reviewer/citation.rs`: it adds "check the blocking issues again"

`implementer/system.pmt`, where today green criteria alone force a proposal:

- `done`: the repository already meets every criterion and the binding parts of the brief
- Workflow steps 3 to 5, the "CRITICAL" paragraph, "Iteration Guidance", "Rules", and the caption of the shipping example: each condition for shipping adds "and the binding parts of the brief are built". The rule that needs an executed run stays keyed on criteria.
- "Work carried from a prior attempt": work that was never judged is checked against the criteria and the brief
- "Your task is defined solely by this system prompt and the acceptance criteria": adds the brief
- the paragraph on rejection reasons: a rejection that quotes the brief points at a requirement of the task. Today the text admits only a pointer to a criterion, so the implementer could discount it.
- "Scope Enforcement" here and "Allowed Files" in `user.pmt`: `need_help` applies to a change outside scope that the brief gives no owner for, or that the in-scope part cannot work without

`decompose/work/system.pmt`, four rules (the last one replaced a sentence of the third after operator step 2):

- "`content` is the brief: the implementer and the reviewer both read it and are held to it. State requirements as requirements. Mark a suggestion as a suggestion."
- "Never require a change to a file outside this Work's `files`. When the brief mentions something another Work builds, name that Work."
- "For each Work, ask what a lazy program could return and still pass every criterion. If it could ignore a dependency, hard-code a value or keep in memory what the Plan says must persist, change a criterion so that it fails. Do not add demands the Plan leaves open. Prefer to sharpen or merge criteria over adding more."
- "For every title in `dependencies`, write a criterion that fails when this Work does not use that sibling. The Plan's own acceptance criteria are rarely enough: they describe what a caller sees, and a program that fakes the sibling shows the caller the same. Check the effect through the sibling's own interface instead." An example from another domain follows it.

"Prefer to sharpen or merge" matters. The decomposer's whole reply is capped at 8192 output tokens, and this run used 4030.

### Implementation Plan

#### Phase 1: Keep the brief
**Model:** sonnet
- `domain`: add `brief` to `Work` and `Work::new`; update the doc comment; cover it in the field-by-field round-trip test.
- `store`: fix the `Work` literal in `crates/store/tests/works.rs`.
- `decomposer`: fill `brief` from `content` unchanged; add `EmptyBrief` through the retry path with its transcript outcome label. `empty_title_errors_empty_title_with_index` in `decompose/tests.rs` sends a blank `content` on its first child; give that child a brief, so that the test still reaches the check it names.
- `loopr`: `render_work` (`crates/loopr/src/summary/work.rs`) prints a fenced "Brief" section when there is one.
- Docs: mark D5 superseded in `docs/design/2026-04-20-stage-6-scope.md` and the matching Non-Goal in `docs/design/2026-04-20-plan-then-decompose.md`, and note the brief under entry 3.4 of `docs/deferred-roadmap.md`. Each points here.
- **Success criteria:**
  - A decomposed Work, reloaded from a reopened store, has a `brief` byte-equal to `content`.
  - A stored row without `brief` loads as `None`.
  - Blank `content` twice returns `EmptyBrief`; blank then filled succeeds.

#### Phase 2: Show the brief to the implementer
**Model:** opus
- `context`: render the section in `build_for_implementer`; add `brief` to the canary context.
- Make the `implementer/system.pmt` changes above.
- **Success criteria:**
  - A brief holding a triple backtick and a line `## Allowed Files (scope)` renders whole, inside one longer fence.
  - A test pins the shared rule in the prompt, and no condition for shipping names the criteria alone.
  - A Work with no brief renders no "Brief" heading.
  - An overridden user prompt from before this change still renders.

#### Phase 3: Show the brief to the reviewer
**Model:** opus
- `context`: render the section in `build_reviewer_user_ctx`; add `brief` to the canary context.
- Make the `reviewer/system.pmt` changes above, then reread the whole prompt for any line that still decides from the criteria alone.
- New `crates/loopr/tests/brief.rs`, through the daemon with `ScriptedLlm`. Implementer and reviewer replies are keyed on a sentence that exists only in `content`:
  - `brief_reaches_both_agents`: the Plan reaches a Tick. It cannot if any link is cut.
  - `a_rejection_that_quotes_the_brief_reaches_the_retry`: a `change_requested` that names no criterion is persisted. It carries a marker that is not in the brief, and the marker appears under "Prior Bundle Did Not Pass" in the next implementer prompt. Matching on brief text would prove nothing, because the retry shows the brief anyway.
- **Success criteria:**
  - Both tests pass. `plan-bite` shows the first fail with either prompt section removed, and the second fail with the feedback link cut.
  - A test asserts that the shared rule is the same text in both system prompts. "SOLELY" is gone.

#### Phase 4: Criteria that a lazy program fails
**Model:** opus
- Add the rules to `decompose/work/system.pmt`. Soften nothing else in "Parallelism".
- Pin each rule with a prompt test, as the existing decomposer prompt tests do.
- **Success criteria:** the assembled decomposer system prompt contains all the rules.

This phase is prompt text only. Whether it works shows only in the rerun, and the doc claims no more than that.

#### Phase 5: A live test of the reviewer on the saved failure
**Model:** opus
- New `crates/agents/tests/live_reviewer_brief.rs`, with fixtures in `crates/agents/tests/fixtures/reviewer-brief/`: the brief, the 10 criteria, `database.py`, the wrong `main.py`, a correct `main.py`, and for each `main.py` its claims, recorded runs and the outcome of the configured check `uv run pytest -q`. The reviewer of the failed run saw all of these.
- Store the brief, the criteria, the claims and the runs as JSON. `otto ci` strips trailing whitespace from raw files, which would change the fixture without notice.
- Source: the run's rows for `wk-l9syt` and `bd-8b1zq`, its check runs, and its `decomposition.md`. A copy is outside `/tmp`, at `~/.local/share/loopr/evidence/20261225-031738` (`run/` is the target, `monitor/` the run report).
- The wrong version keeps its true recorded runs. Without them the reviewer would reject for missing evidence, which proves nothing.
- The correct version follows every binding line of the brief and departs from its advice at least once, so that arm B also tests for false refusals. Its runs are the same commands, executed against it, with their true output.
- Build on `seam_reviewer.rs` (temporary git repo, store, `ReviewerDeps`), with a check runner that returns the stored outcome.
- Client: `LlmConfig::default()` with the model set to `claude-opus-4-7`. Do not copy the config of `cache_smoke.rs`: it sets a temperature, which that model refuses with HTTP 400, and it caps the reply at 1024 tokens.
- A wrapper around the client keeps each raw reply. Only a refusal that the model wrote counts. The harness can turn an accept into `change_requested`, and that must not pass arm A.
- Three arms, three reviews each. Each review prints its verdict and reasons:
  - **A**, wrong `main.py` with the brief: refused three times. Each has an `error` reason (or a `reject` reason) about the unused `database` module or the in-memory store. Refusals only for the `id` parameter or the uvicorn block do not count.
  - **B**, correct `main.py` with the brief: accepted three times, each time by the harness too. An accept whose citations the harness refuses is a miss, because the pipeline would send a correct Bundle back.
  - **C**, wrong `main.py`, no brief, new system prompt: accepted three times. Any refusal makes the whole test inconclusive, because then the brief is not shown to be what changed the verdict.
- An offline test in the same file, not ignored, runs the arms with `ScriptedLlm`. It asserts that the prompts of A and C are identical except for the Brief section and generated ids.
- **Success criteria:**
  - The offline test passes in `otto ci`, with no key and no network.
  - The live test is listed as ignored.

#### Operator step 1: the live reviewer test (not a build phase)

- Runs after Phase 5, on the author's yes, by the session that owns this doc. It calls the Anthropic API: nine Opus reviews. Reviews in the last run cost $0.13 to $0.18 each. An invalid verdict adds a re-query.
- **Approved by author: nine live Opus reviews with `live_reviewer_brief`, after the build (2026-12-25)**
- Command: `cargo test -p agents --test live_reviewer_brief -- --ignored --nocapture`
- Read all nine replies before operator step 2, whatever the exit code. The arm A matcher reads word order and can be fooled by unusual wording, so a person or the session confirms that each arm A reason is about the storage.
- Decided before the run: `/health` in the correct `main.py` returns a constant, as its own section of the brief shows, although the brief also says "All endpoints call functions from `database.py`". A refusal over `/health` in arm B is a miss and stops the sequence. Record it as an ambiguity in the brief, not as a false refusal, and never count it as a pass.
- If any arm misses its result, stop. Record the verdicts here and do not start operator step 2.

**Result, 2026-12-25, at `721eea8f`: passed, 9 of 9, exit 0, no re-query and no converted accept.**

- Arm A: refused three times. All nine replies were read. Each refusal has an `error` that says that `main.py` never uses the `database` module and keeps bookmarks in a module-level dict. Each also names the `id` parameter, and each names the missing uvicorn block (once as a warning).
- Arm B: accepted three times, by the harness too. `/health` was not raised.
- Arm C: accepted three times. One summary calls the in-memory store "clean and idiomatic".

#### Operator step 2: paid rerun (not a build phase)

- Runs after operator step 1 passes, on the author's yes. One run, capped at $10. The cap stops new spawns; work in flight finishes past it. The last run cost $5.82.
- **Approved by author: one paid `python-api` e2e rerun after operator step 1 passes, Sonnet implementer and Opus reviewer, capped at $10 (2026-12-25)**
- Command:

```
LOOPR_BUDGETS__PER_RUN_COST_USD=10 bin/e2e --build --implementer-model primary --reviewer-model advisor --check-command "uv run pytest -q" python-api
```

- Hypothesis: `bin/e2e` exits 0, and `main.py` on the merged branch calls `database.py`.
- Phase 4 gate: at least one criterion of the Work that owns `main.py`, read against the saved wrong `main.py`, fails. If none does, Phase 4 did not work, and this section says so.
- Record two more facts:
  - the decomposer's output tokens, against the 8192 cap
  - each rejection that quotes the brief, and whether it was fair
- If it exits 3, read the cause first: a docker build, a port, or a check that could not run also exits 3. If the target is wrong with the brief in both prompts, missing context was not the whole cause. Record that, and question the design before adding another check.

**Result, 2026-12-25, run `20261225-122243` at `721eea8f`: the target is right, and the Phase 4 gate failed.** `bin/e2e` exit 0, 564 seconds, $4.14. Copies are in `~/.local/share/loopr/evidence/20261225-122243-run` and `20261225-122243-monitor`.

- **Target:** `main.py` on `loopr/plan-pl-cz38e` imports `database` and calls it in all five bookmark endpoints. `test_api.py` imports the application from `main`. Its 10 tests pass in docker, the contract suite passes, and the target's suite goes red for each of the six broken endpoints.
- **Phase 4 gate: failed.** None of the 10 criteria of `wk-vlwvp` (`main.py`) mentions the database, persistence or a restart. All 10 were executed against the saved wrong `main.py`, and all 10 pass. The Work declares its dependency on `wk-22c0x`, so the rule applied and the decomposer did not follow it. Phase 4 did not work.
- So the brief alone carried the requirement: the implementer used `database` at the first attempt, and the reviewer had nothing to refuse there. The reviewer's use of the brief is shown by operator step 1, not by this run.
- **Rejections that cite the brief: one, and it was not fair.** `rv-lv72p` refused the first Bundle of the test Work because `pyproject.toml` was not in it. The brief says to ensure that four dependencies are present, and the scaffold already declared all four. The reviewer sees the diff and not an unchanged file, so it could not know. The retry then reached the cap of 20 iterations, added three lines of pytest config, was force-proposed and was accepted.
- **Decomposer output tokens: not measured.** The transcript records `completion=0` and the log has no per-call count at `info`. The reply was not truncated.

#### Operator step 3: the decomposer alone, with the rewritten rule

- **Approved by author: up to five paid decomposer-only calls on the `python-api` goal (2026-12-25)**
- Why: the gate failed in operator step 2. The rule was one clause in a long paragraph, and the Plan's own table offers criteria to copy that describe HTTP only. It became a rule of its own, with an example from another domain.
- Set before the calls: three calls with one wording, no retries. In each, `main.py` must get a criterion that the saved wrong file fails and the correct one passes.

**Result, 2026-12-25: 3 of 3. The last two calls were not used.** The replies are in `~/.local/share/loopr/evidence/decomposer-rule-8`.

- Each reply has a criterion that changes `DATABASE_PATH` between requests and expects another database. Two behavioral checks written from them fail on the wrong `main.py` and pass on the correct one.
- Output tokens: 3193, 3017 and 3517, against the 8192 cap.
- **Not shown:** no full `python-api` run was made with this rule. Three replies on one goal do not show how it works on other goals.

## Acceptance Criteria

- [x] `cargo test -p loopr --test brief 2>&1 | rg -c '^test (brief_reaches_both_agents|a_rejection_that_quotes_the_brief_reaches_the_retry) \.\.\. ok'` prints `2`.
  - Observed on main: prints nothing. Cargo says "no test target named `brief` in `loopr` package". Phase 3 writes it.
- [x] `rg -c 'A criterion that is silent does not cancel the Brief' crates/context/prompts/agents/reviewer/system.pmt crates/context/prompts/agents/implementer/system.pmt` prints `1` for each file, and `rg -c 'SOLELY|defined solely by this system prompt and the acceptance criteria'` on the same two files prints nothing.
  - Observed on main: the first prints nothing and exits 1. The second prints `1` for each file and exits 0. Phases 2 and 3 change both.
- [x] `otto ci` at the repo root exits 0.
  - Observed on main: exit 0, "Workspace CI passed", at `8d86e032`.
- [x] Operator step 1: arm A is refused three times out of three for not using the database, and arms B and C are each accepted three times out of three.
  - Observed on main: cannot run. Cargo says "no test target named `live_reviewer_brief` in `agents` package". Phase 5 writes it. The only data point today is close to arm C: one accept (`rv-3nbdl`), under the old system prompt.
- [x] Operator step 2: `bin/e2e` exits 0, and `git show loopr/plan-<id>:main.py | rg -c '^(import|from) database'` in the run dir prints at least `1`, and the Phase 4 gate holds.
  - Observed on main: `bin/e2e` exit 3 on run `20261225-031738`; the `rg`, run against its `loopr/plan-pl-dbjgh`, prints nothing and exits 1. Cannot pass until the build and the rerun happen.
  - Result: met in two parts, not in one run. In operator step 2, `bin/e2e` exits 0 and the `rg` prints `1`, but the gate failed. With the rewritten rule the gate holds in operator step 3, which runs the decomposer alone.

## Resolved Decisions

- 2026-12-25 (Claude, panel M2): binding requirements against advice, with the panel's wording. "If you cannot tell, treat it as advice" limits false refusals, since each spends one of three attempts. An earlier entry claimed that a blunt rule would have refused this run's `database.py` over internal structure. That was wrong: the goal and the brief both name public `get_connection` and `init_db`, the file has neither, and a refusal would be fair.
- 2026-12-25 (Claude, panel M1): the scope exemption covers only a CHANGE outside Allowed Files that another named Work owns. The draft said "needs a file outside Allowed Files" and let every such gap pass, which would have excused this run's `main.py`. A gap with no owner stalls the Plan visibly.
- 2026-12-25 (Claude, panel M3 and C3): arm C is a gate, the fixtures hold everything the reviewer saw, and only refusals the model wrote count.
- 2026-12-25 (Claude, panel M4, M5, C1): the full list of prompt lines, and a retry test with its own marker.
- 2026-12-25 (Claude, panel C6): Phase 4 stays, and the rerun gates it. The Architect would have cut it as unrequested. The Staff Engineer and the panel kept it, because criteria that a dict satisfies are part of the observed failure, and it was in the outline the author approved.
- 2026-12-25 (Claude, panel C8): the schema does not make `acceptance_criteria` required. The code already refuses a Work with none.
- 2026-12-25 (Claude, panel D5): no rollback toggle and no separate verdict tag. A refusal quotes the brief, which is enough to find it.
- 2026-12-25 (Claude): D5 is reversed. It deferred storage until a need appeared, and this run is the need.
- 2026-12-25 (Claude): this does not revive v3's `description`, which was dropped because short optional strings caused drift between retries. The brief is long, required on every new Work, written once and never regenerated.
- 2026-12-25 (Claude): the tool schema keeps the name `content`. Renaming it changes the decomposer's wire contract and every stub, and fixes nothing.
- 2026-12-25 (Claude): stale seeded prompts are documented, not detected. No seeded copy exists under `~/repos/*/*/.loopr/prompts` or `~/.config/loopr/prompts`.
- 2026-12-25 (Claude, implementation audit): arm B needs the harness to accept too. Three prompt lines were tightened: a quoted requirement outside Allowed Files follows the scope rule, "leave the rest alone" excepts unbuilt binding parts, and a named owner excuses only the outside change. The retry test asserts the "Brief" section itself.
- 2026-12-25 (Claude, implementation audit): the arm A matcher stays as it is, and its reasons are read by hand. More word rules would not make it a judge.
- 2026-12-25 (Claude, implementation audit): `Work::new` still allows a Work with no brief. Its only production caller sets one, so no guard was added.

## Alternatives Considered

### Alternative 1: Show the Plan's goal instead of a brief
- **Pros:** nothing can be lost by the decomposer.
- **Cons:** every agent judges the whole project. The reviewer of `database.py` would see missing endpoints. The text is larger and is sent on every implementer iteration.
- **Why not chosen:** it widens the judgment space, and `docs/intent.md` requires a reason for that. The brief was enough here.

### Alternative 2: A code check that each dependency is named in a criterion
- **Pros:** `docs/intent.md` prefers code to prompts.
- **Cons:** measured on this run's three dependency edges, it gave one correct hit, one false pass ("isolated SQLite database" matches the module name `database`), and one arguable hit. By reading the other targets: module `todo` matches almost any sentence, and a good behavioural criterion names no module at all.
- **Cons:** a false alarm is expensive. All validation errors share one retry, and a second failure stalls the Plan.
- **Why not chosen:** it checks words, not coverage. The executed form is the parked check that breaks the code.

### Alternative 3: Only improve the criteria
- **Pros:** the smallest change, and criteria are what the evidence gate enforces.
- **Cons:** it relies on the decomposer to repeat everything twice, and the brief stays invisible.
- **Why not chosen:** it leaves the cause in place. It ships as Phase 4 beside the fix.

### Alternative 4: Write the brief to a markdown file and point the agents at it
- **Pros:** it is what D5 planned.
- **Cons:** the state would live in a file beside the store. The implementer would have to spend an iteration reading it, and the reviewer has no tools.
- **Why not chosen:** `docs/intent.md`: "State lives in the store." `summary.md` renders it for people.

## Technical Considerations

### Dependencies

None added.

### Blast Radius

- This repo only. It crosses crates, so it needs this doc (root `CLAUDE.md` rule 3).
- **Targets seeded by `loopr init` keep their old prompts**, and here they fail open: the brief is stored but not shown, and nothing warns. `loopr init --force` refreshes them and overwrites customizations.
- An older `loopr` binary cannot read Works written by the new one. An older CLI fails on `loopr show wk-...` against a newer daemon. An older `loopr work override` reports an error although the daemon has already applied it. `bin/e2e --build` replaces both together.

- When the reviewer refuses only over the brief, every criterion is still stored as `unmet` (existing behaviour of `evaluate_and_emit_criteria`). The reasons hold the true cause. Read them, not the criterion rows.

### Performance

- Briefs in this run: 2176 to 2864 characters, two to three times the size of the criteria.
- The implementer gets the brief on every iteration, the reviewer once per review.
- `works.jsonl` appends the whole record on each status change. That adds about 66 KB to this run's 50 KB file.

### Security

- The brief gets the standing the criteria already have. Its source is the operator's Plan, through the decomposer, which also sees the target's file names. A hostile file name could influence a brief, as it can influence criteria today.
- Fencing stops brief text from posing as a prompt section. Allowed Files still win, and code enforces them.

### Testing Strategy

- Code: each link has a test that fails when the link is cut, proved by `plan-bite`.
- Prompts: tests pin that the rules are present. They cannot show that a model follows them.
- Models: the three arms measure the reviewer. The rerun measures the whole pipeline. Three reviews per arm can show a failure. They cannot prove reliability.

### Rollout Plan

- One feature branch, one commit per phase. Merge to local `main` after the audit and the operator steps.

## Risks and Mitigations

| Risk | Likelihood | Impact | Mitigation |
|------|------------|--------|------------|
| The reviewer bounces Bundles over advice in the brief and uses up the attempts | Med | High | The binding rule; arm B; each rejection in the rerun is read and judged |
| The reviewer sees the brief and still accepts the wrong file | Med | High | Arm A runs before the more expensive rerun and stops it |
| The live arms pass or fail by luck: three reviews each | Med | Low | Every verdict and reason is printed and recorded; the doc claims no reliability from them |
| The brief is wrong and conflicts with a criterion | Low | Med | Criteria win, in both prompts |
| Sharper criteria push the decomposer past 8192 output tokens on a larger goal, and the Plan stalls | Med | Med | The rule asks to sharpen or merge; the rerun records the token count |
| The implementer copies sample code from the brief that does not fit | Low | Low | Sample code is advice; the criteria and checks still decide |
| A seeded target runs old prompts without anyone noticing | Low | Med | Documented; parked with a trigger |

## What Comes After This Doc

Order approved by the author on 2026-12-25. Each item gets its own planning doc. None of it is in scope here.

1. **A final audit of the merged branch against the Plan**, before a Plan can complete. Today a Plan completes when every Work has ended and at least one is `Done`.
2. **Take a `/plan:create` doc as input**, one Work per phase. `docs/adr/0001-v5-executes-plans-does-not-coalesce-them.md` names a manifest as the normal input, and it was never built. A phase's text goes into `Work.brief`. Missing today: a file list per phase.
3. **Proof that tests can fail**, on the model of `plan-bite`: the builder names the break, and code proves that the test fails. Then the Phase 20 gate on an owned repo.

The process this comes from is linked in `docs/intent.md`.

## Open Questions

None.

## References

- `docs/intent.md`
- `docs/plan/2026-12-25-rejected-work-carry-and-criterion-evidence.md`: the prior doc, with the rerun result and "What this does not catch"
- `docs/design/2026-04-20-stage-6-scope.md` D5, `docs/design/2026-04-20-plan-then-decompose.md`: the decision this reverses
- `docs/handoff/rattle-gate-lessons.md` item 6: the lazy-program question
