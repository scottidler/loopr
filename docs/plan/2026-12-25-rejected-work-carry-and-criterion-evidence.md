# Planning Doc: Retries keep the rejected work, accepts name their evidence, exit 0 means the target is right

**Author:** Scott A. Idler (drafted with Claude)
**Date:** 2026-12-25
**Status:** Implemented
**Review Passes Completed:** 5/5 (+ one design panel round, all findings dispositioned)
**Crates touched:** worktree, domain, agents, context, loopr (plus `bin/e2e`, no crate)

## Summary

The second `python-api` rerun exited 0 and merged a test suite that never touches the application. Three gaps lined up: a retry threw away correct work, an accept named no evidence, and the e2e check could not tell a fake suite from an honest one. This doc closes each one, cheapest and most deterministic first.

Guide: `docs/intent.md`. "Executed proof gates acceptance." "Never reports success it did not earn."

## Problem Statement

### Background

- Run `20261225-000818`, target `python-api`, Sonnet implementer, Opus reviewer, $3.40, `bin/e2e` exit 0. Its files live under `/tmp`, which does not survive a reboot, so the facts this doc needs are quoted here.
- Prior doc: `docs/plan/2026-12-24-dropped-action-arrays-and-reviewer-test-ownership.md`. Its parked items "retries start from base" and "D1, per-criterion evidence" both fired their triggers in this run.

What happened to `wk-tihoq` (owns `test_api.py` and `pyproject.toml`):

1. Attempt 1 (Bundle `bd-34xr2`, head `3cc5dfec`) wrote honest tests: `from main import app`, 10 passed.
2. Opus returned `change_requested` for one reason: no evidence covered the `pyproject.toml` criterion.
3. Attempt 2 started in a fresh worktree on the same base `185fa936`. Its prompt held the review summary and one issue. It did not say that prior work existed.
4. Attempt 2 found only the scaffold's `test_stub()`. It never read `main.py`, and wrote tests against a stand-in FastAPI app defined inside `test_api.py`.
5. Opus accepted with all 12 criteria "met". "10 passed" at the reviewer check, at Integrator validation and in docker.

### Problem

**1. A retry discards the rejected commit, by a recorded decision that this run disproves**

- `spawn_implementer_for_work` (`crates/loopr/src/daemon/context.rs`) always bases the worktree on the target's HEAD. Nothing consults the prior Bundle.
- This is deliberate: `docs/design/2026-04-21-worktree-lifecycle.md` D8, "No branch reuse, no rebase, no commit preservation", repeated in `docs/vision.md` amendment a4. The pre-design brief gives the premise: "Rejected commits have zero value."
- The reason was a v4 failure. Retries kept rejected commits, the next implementer saw the work as "already done" and proposed an empty Bundle, forever (v4 `0ce1226`, inverted two hours later by `120c29b`).
- The premise is false for `change_requested`, which means "nearly right, fix this". The loop risk is true and needs its own guard.
- Adjacent defect: the retry's feedback comes from the latest `Rejected` Bundle, even when a newer Bundle failed at integration. That retry reads a stale reason.

**2. An accept carries no evidence, so code cannot check it**

- `Verdict::Accept` (`crates/domain/src/verdict.rs`) holds only `summary`. `evaluate_and_emit_criteria` (`crates/agents/src/reviewer.rs`) then writes Met with null evidence for every criterion.
- Measured in this run's `reviews.jsonl`: 3 accepts, 35 criteria marked met, 35 with null evidence.
- Three live cases of "met" with nothing behind it: a stub test (`20261224-162925`), a docker criterion with no docker run (`20261224-181358`), and this run.
- The reviewer prompt states the rule already. The model did not follow it, and nothing in code notices.
- The reviewer could not cite evidence precisely today. Its prompt shows criteria without ids and configured checks without numbers. Only recorded runs are numbered (`Run N`).

**3. `bin/e2e` exit 0 does not mean the target is right**

- The `python-api` step builds the image, runs the target's own suite, and curls three routes. A fake suite passes all of it.
- The API is wrong too, and the step missed it. The goal says `tags TEXT NOT NULL DEFAULT ''` and `BookmarkCreate.tags=""`. The merged code has a nullable `tags`, and a POST without tags returns null.

Both measured by hand on copies of the run's Plan branch. The honest suite is `test_api.py` from `3cc5dfec`; the application is identical in both columns.

| Mutant (route returns 500) | Merged fake suite | Honest suite |
|---|---|---|
| none (inert middleware) | exit 0, 10 passed | exit 0, 10 passed |
| `GET /health` | exit 0, 10 passed | exit 1, 1 failed |
| `POST /bookmarks` | exit 0, 10 passed | exit 1, 5 failed |
| `GET /bookmarks` | exit 0, 10 passed | exit 1, 1 failed |
| `GET /bookmarks/{id}` | exit 0, 10 passed | exit 1, 3 failed |
| `PUT /bookmarks/{id}` | exit 0, 10 passed | exit 1, 2 failed |
| `DELETE /bookmarks/{id}` | exit 0, 10 passed | exit 1, 2 failed |

A prototype contract suite written from the goal's "Contracts" section, run against the merged `main.py`: 8 passed, 2 failed (`tags` default, `tags` NOT NULL).

### Goals

Source for all three: the handoff `docs/handoff/retry-from-rejected-bundle-and-criterion-evidence.md`, which Scott passed on 2026-12-25 as the work to do.

- After `change_requested`, attempt N+1 starts with the rejected work in its worktree, on the current base. The same holds when the reviewer never reached a verdict.
- An `accept` persists only when every criterion names executed evidence that exists and passed. Code decides, not the prompt.
- `bin/e2e python-api` exits 0 only when the API meets the goal's contract and the target's own suite goes red for every broken route.

### Non-Goals

Excluded:

- Any model change. Sonnet implements, Opus reviews.
- Branch reuse or rebase across attempts. D1 (fresh worktree, fresh branch per attempt) stays.
- Claiming that evidence references catch fake tests. They do not. See "What this does not catch".

Parked, each with a trigger:

- **Mutation check inside loopr**: break a dependency's file before accepting a test Work. Strongest answer to fake tests, but it needs a clean checkout, a rule for what to break, and it proves nothing in a compiled language (any broken file turns the build red). Trigger: a mutant stays green on the next run, or before the Phase 20 gate on an owned repo, whichever is first.
- **Decomposer rule that a test Work's criteria name what the tests import.** Prompt text only. Same trigger.
- **Re-run recorded commands as CheckRuns in a clean checkout.** Trigger: a cited run passes and the same command is red in the Bundle checkout.
- **Masked exit codes in code** (`cmd | tail`, `|| true`). `pipefail` is not safe to force: `seq 1 200000 | head -1` exits 141 under it, `sh` is not always a shell that has it, and `|| true` stays masked anyway. The last run's recorded commands held no masked one, after the prompt fix. Trigger: a masked run is cited as evidence on an accept.
- **Carry after `IntegrationFailed`.** The diff conflicts or breaks validation on the tip, so carrying it needs its own rule. This doc gives that retry the integration failure as its feedback. Trigger: a Plan stalls on repeated integration failures.
- **An honest no-op cannot reach a Tick.** `done` builds a Bundle with no `head_commit`, and the Integrator fails it. Pre-existing. Trigger: the first no-op Bundle in a run.
- **Per-criterion status on `change_requested`.** Every criterion is still written Unmet. Trigger: something starts to read those rows.
- **Spawn reads the target HEAD without `git_lock`** while the Integrator may hold a merged, unvalidated HEAD. Read from code, not reproduced. A worktree could be based on a merge that is rolled back later. Pre-existing. The carry refuses to spread it (see `BaseRolledBack`). Trigger: its own doc, before a run with parallel Works on an owned repo.
- **Found by the panel, pre-existing, own fixes:** a crash between Bundle `Rejected` and Work `Blocked` can strand the Work; a failed prior-review count can repeat a round number; `git_diff_name_only` errors become an empty path list in the scope gate. Trigger: the first run that shows one.
- **Bite and contract checks for the other e2e targets.** Trigger: the next paid run of that target.

## Proposed Solution

### Overview

- **Carry**: a new worktree on the current base, with the rejected diff applied as uncommitted changes. Everything downstream keeps working because the base is still the tip.
- **Evidence**: `accept` gains one entry per criterion that cites runs or checks by number. Rust validates the citations, re-prompts, and finally converts a bad accept to `change_requested`.
- **e2e**: a per-target check script with two parts: a contract suite owned by the harness, and one mutant per route.

### Architecture

#### Carry (crates `worktree`, `loopr`, `agents`, `context`)

When to carry. One selection feeds both the carry and the feedback text:

- Take the Work's newest Bundle: highest attempt number, read from `branch_name` with `worktree::parse_branch`.
- What the retry gets depends on that one Bundle:

| Newest Bundle | Carry | Feedback |
|---|---|---|
| `Rejected`, latest Review `ChangeRequested` | yes | the review's issues |
| no Review (reviewer escalated, crashed, or a check could not run) | yes | "this work was never judged" |
| `Rejected`, latest Review `Reject` | no | the reject reason |
| `IntegrationFailed` | no | the failed validation CheckRun (command, exit code, excerpt), or "integration failed" with the recorded reason |
| no `head_commit` | no | whatever its Review says |

- `reject` starts clean because the reviewer prompt defines it as "the approach is wrong enough that iterating on it is wasted work". The typed verdict answers the "wrong approach" question. No new signal.
- An attempt that died without a Bundle (truncation, lifeguard) changes nothing: the newest Bundle is still the last one, so it is carried again.

How to carry. A new method on `Worktree`, separate from `create`:

- `git merge --squash --ff <rejected head>` inside the new worktree, then a mixed `git reset`. HEAD never moves. The changes end up unstaged and untracked, which is what `propose_bundle` already handles.
- Four settings are overridden on the command, each for a measured or known reason:
  - `--ff`: Scott's global `merge.ff=only` makes a squash merge exit 128 on an advanced base
  - `-c core.hooksPath=/dev/null`: a `post-merge` hook runs on a squash merge (measured). The resets pass it too
  - `-c rerere.enabled=false`: a conflict otherwise writes a rerere record into the target
  - `LC_ALL=C`: `git_cmd` sets it already
- The mixed reset is required. With the changes left staged, deleting a carried new file makes the later `commit --only` fail with "pathspec did not match".
- Outcomes are typed: `Carried { paths }`, `Conflict { paths }`, `AlreadyOnBase`, `BaseRolledBack`.
- `BaseRolledBack`: the rejected Bundle's `base_commit` is not an ancestor of the new base, so a sibling's merge was undone in between. Carrying would bring that sibling's changes back. Start clean.
- `AlreadyOnBase`: nothing to apply. The prompt says the prior work is already in the tree. If nothing is left to change, the implementer emits `need_help` and says so, which is visible. `done` would fail at integration.
- `Conflict`: `git reset --hard <base>` leaves the tree equal to the base (measured). The implementer starts clean and is told so.
- Any other git failure: reset to base, `warn!`, clean start, and the prompt says the prior work could not be restored.
- After every outcome except `Carried`, check that the tree is clean. If it is not, the Work goes `Blocked` with a reason. An implementer never starts in a half-merged tree.

Why a carry does not bring back the v4 loop:

- `Done` in `dispatch_action` (`crates/agents/src/dispatch.rs`) builds an empty Bundle whatever the worktree holds. New guard: `Done` returns `ActionResult::Error` that says to use `propose_bundle` when any of these holds:
  - the branch is ahead of its base
  - the Work declares a scope and an in-scope path is dirty
  - a carried path is still dirty (`Worktree` remembers what it carried)
- A Work with no declared scope is not judged on other dirty paths. Test artifacts would make an honest no-op impossible. An implementer that reverts the carry leaves a clean tree, so `done` works.
- `propose_bundle` commits in-scope dirty paths and diffs against the base. An unchanged carry therefore proposes the full diff, not an empty one.
- `force_propose` has no such check today: a clean tree at the iteration cap persists a Bundle with an empty diff, and that Bundle would become the newest one and hide the work. New rule: an empty net diff against the base escalates and writes no Bundle.
- `propose_bundle` compares commit ids only, so a commit plus its revert passes. It gets the same net-diff rule, as an `ActionResult::Error`.
- The run log is new for each attempt, so evidence has to be produced again.

What the implementer sees:

- User message, a new section beside "Prior Bundle Was Rejected". It holds facts only: the rejected Bundle's id, the carried paths, or the reason nothing was carried.
- System prompt, the rule: carried files are your starting point and are not committed yet. Read them. Change what the rejection names and leave the rest alone. Run the evidence for every criterion again. Then propose.
- `done` leaves the ship sequence. The prompt orders `commit_changes` + `propose_bundle` + `done` in four places, but `propose_bundle` already ends the attempt. `done` is redefined as "this Work needs no change at all".

#### Evidence on accept (crates `domain`, `agents`, `context`)

The reviewer must be able to cite, so the user message changes first:

- criteria render with their ids (`Criterion.id`, already minted by the decomposer)
- configured checks render as `Check N`, the way recorded runs already render as `Run N`

Then the verdict:

```json
{"kind": "accept",
 "summary": "one-line rationale",
 "evidence": [
   {"criterion": 1, "sources": [{"run": 2}]},
   {"criterion": 2, "sources": [{"check": 1}, {"run": 3}]}
 ]}
```

Validation in Rust. An accept is valid when all of these hold:

- every criterion of the Work has exactly one entry, and no entry names an unknown criterion
- every entry has at least one source
- every source exists in what was rendered to the reviewer
- every cited run or check has `exit_code` 0 and did not time out

When it is not valid:

- Red configured checks go first. `apply_code_gate` overrides the accept anyway, so validation is skipped and no re-prompt is spent. `call_llm_with_retry` receives the check outcomes as one ordered list, and `Check N` is rendered from that same list.
- Otherwise re-prompt inside `call_llm_with_retry`, naming each gap. The text says: cite a run that covers the criterion, or return `change_requested`. It shares the existing `max_requeries` budget. The schema hint for malformed replies changes too: it says today that accept needs only `summary`.
- When the budget is spent and any reply was an accept that failed validation, convert to `ChangeRequested`, even when the last reply was malformed. Only a budget spent entirely on malformed replies escalates, as today.
- The conversion writes one `error` issue per gap, not per criterion, so an unknown or duplicate entry still yields an issue. `file` holds the first of the Work's `files`, else the first of the Bundle's `paths`.
- Why convert and not escalate: an escalation writes no Review, so the retry would get no feedback.
- A Work with no criteria has nothing to cite. Unchanged.
- The rule has one home, `run_reviewer`, the only writer of Reviews. `decide_accept` (`crates/domain/src/review.rs`), the later gate at the accept sites, keeps its own job (round chain, red checks). An accept written before the upgrade and not yet integrated still passes it.

The expected-nonzero exception goes away:

- Today the reviewer prompt lets a failed recorded run count when the criterion expects that exit code. Code cannot check that.
- The implementer asserts it in the command instead, for example `cmd; test $? -eq 2`, which exits 0 only on the expected code. Both prompts say so. The masking rules in both prompts exempt exactly this form: `test $? -eq N` directly after the command. `cmd; echo done` and pipes stay masked. The form still counts as running a command that a criterion names, and it needs no output.

Persistence: `CriterionResult.evidence` (already `Option<String>`) holds the resolved citation. Example: `run 2: uv run pytest -q` or `check 1 (<check run id>): uv run pytest -q`. The command text is capped.

Ride-alongs on the same surface (from the audit in the prior doc):

- **C1, file changes through `bash`.** Hash the in-scope files before and after each `bash` call: `git ls-files -co --exclude-standard`, filtered by the existing `partition_by_scope`. On a change, drop the earlier runs and keep the current one. A hashing failure counts as a change. A Work with an empty scope is skipped, because test artifacts would clear every run; the prompt rule still covers it. A single command that tests and then edits (`pytest && sed -i ...`) stays listed with a stale result, so the reviewer prompt keeps one sentence for that case.
- **C2, evidence that used files the Bundle does not contain.** `propose_bundle` already returns the dropped paths. Persist them on the Bundle and render them beside the recorded runs.
- **Wrong checkout.** `resolve_review_checkout` falls back to the target repo when it cannot recreate the Bundle's checkout, so a check can pass against other code. Citations now lean on those checks. Return `CheckEnvironment` instead.
- **C4, forged run lines.** Claims and the noop justification render through `push_fenced`.

#### e2e check (`bin/`)

New executable `bin/e2e-targets/python-api-check <repo> <ref>`. `bin/e2e` calls it in the `python-api` step with `HEAD` of the run dir. That is the Plan branch: the Integrator leaves it checked out, and the rest of the step tests the same tree. The step prints the branch name, and fails when it is not `loopr/plan-*`.

- Every step works on its own `git archive <ref>` export in a temp dir. It tests committed content, needs no restore, and never touches the run dir.
- Part 1, contract. Copies a harness-owned pytest file into the export and runs that file alone, with the target's pytest config and `conftest.py` out of reach and the collected count checked. It opens `with TestClient(app)`, so an app that initializes at startup is not failed wrongly. It asserts, from the goal's "Contracts" and "Acceptance Criteria":
  - `GET /health` returns exactly `{"status": "ok"}`
  - `POST` returns 201 with an integer id and exactly the four keys; `tags` defaults to `""`
  - list and get return the created bookmark
  - `PUT` with only a title changes only the title, and a second read agrees
  - `DELETE` returns `{"deleted": id}`, and the bookmark is then a 404
  - get, put and delete of an unknown id return 404
  - the file at `DATABASE_PATH` is the one written; its table has `id` as an `AUTOINCREMENT` key, the other three columns NOT NULL, and `tags` defaulting to `''`
  - not asserted, because the goal is silent: `PUT` with `tags: null`
- Part 2, bite. Appends a middleware to `main.py` that returns 500 for one method and route, then runs the target's own `test_api.py`. One export per mutant.
  - It uses `@app.middleware("http")` on the target's `app`. Replacing `app` with a wrapper would break an honest suite that uses `app.dependency_overrides`, and count as a bite for the wrong reason.
  - It matches the concrete request path (`/bookmarks/1`), not a route template, whose parameter name varies by app.
  - The control is the same middleware matching nothing. If it is red, the target's suite fails on its own application, so the target is wrong.
  - pytest exit 1 on a mutant means the suite bites. Exit 0 means it does not. Anything else means the check could not run.
- Exit codes: 0 the target is right, 1 the target is wrong (every failure named), 2 the check could not run (no such ref, `uv` failed, an unexpected pytest code on a mutant). `bin/e2e` maps both nonzero codes to its own exit 3 and prints which one.
- `--self-test` runs against committed fixtures, so the check is proven without a paid run.

#### What this does not catch

- A citation proves that a run exists and passed. It does not prove the run is relevant. `cat main.py` is a green run, and the fake suite is one too.
- So on an owned repo, nothing here catches a fake test suite. The parked mutation check is the general answer.
- The carry removes the path this run took, not the possibility. None of the 12 criteria of `wk-tihoq` requires importing the real app, so a fake suite written on attempt 1 would still pass every loopr gate.
- The bite check proves that the suite notices a 500 on each route. One smoke test over all six routes passes it. The contract suite covers the application, not the quality of the target's tests.

This falls short of "executed proof gates acceptance" in `docs/intent.md`: existence and exit code are gated, relevance stays the reviewer's judgment.

### Data Model

- `Verdict::Accept` gains `evidence: Vec<CriterionEvidence>` with `#[serde(default)]`, so old Review rows load. `CriterionEvidence { criterion: u32, sources: Vec<EvidenceSource> }`; `EvidenceSource` is `Run(u32)` or `Check(u32)`.
- An accept without the field parses and then fails validation. The requirement lives in the gate, not in serde.
- `Bundle` gains `dropped_paths: Vec<String>` with `#[serde(default)]`.
- Forward-only, as with `recorded_runs`: an older binary rejects the new rows (`deny_unknown_fields`). Do not point an older `loopr` at a target that a newer daemon has written to.

### API Design

- `Worktree::carry(&mut self, rejected_base: &str, rejected_head: &str) -> Result<CarryOutcome, WorktreeError>`. `Worktree::carried_paths(&self)` feeds the `done` guard. `Worktree::create` is unchanged.
- `StateSummary` (crate `context`) gains the carry facts next to `rejected_bundle_reason`.
- No new config key, CLI verb or IPC message.

### Implementation Plan

#### Phase 1: `python-api` contract and bite check
**Model:** sonnet
**Files:** `bin/e2e`, `bin/e2e-targets/`, `.otto.yml`

- write `bin/e2e-targets/python-api-check` and its harness-owned contract suite
- commit fixtures under `bin/e2e-targets/fixtures/python-api/`: a correct application, an honest suite, the fake suite, and a variant with nullable `tags`. The two suites, the merged application and the prototypes are saved in `~/.cache/loopr-fixtures/python-api/`; the merged application is the nullable variant
- `--self-test` asserts six cases: correct + honest exits 0; correct + fake exits 1 and names all six routes; nullable `tags` exits 1 and names the contract test; a `main.py` that raises on import exits 1; a correct application with a suite that always fails exits 1 on the control; a ref that does not exist exits 2
- in `docs/design/2026-07-11-verified-swarm.md`, record the parked mutation check as a prerequisite of the Phase 20 gate
- call it from the `python-api` step on `HEAD`, with the branch-name check
- add an otto task `e2e-check` that runs the self-test. It stays out of `ci`, because `uv` downloads packages
- **Success criteria:**
  - `bin/e2e-targets/python-api-check --self-test` exits 0
  - with the control or one mutant removed from the script, the self-test exits nonzero

#### Phase 2: Carry primitive
**Model:** opus
**Crates:** worktree

- add `Worktree::carry` and `CarryOutcome` as described, with instrumentation like `create`
- amend D8 in `docs/design/2026-04-21-worktree-lifecycle.md` and a4 in `docs/vision.md`: dated, superseded by this doc, with the reason. Update `crates/worktree/CLAUDE.md`
- tests, against a real repo with `merge.ff=only` and a `post-merge` hook that writes a marker file:
  - advanced base: the rejected change and the sibling's change are both present, HEAD equals the base, the index is clean, no marker
  - conflict: typed outcome, and `git status --porcelain` is empty
  - the change is already on the base: `AlreadyOnBase`
  - the rejected base is not an ancestor of the new base: `BaseRolledBack`, clean tree
  - a rejected head with several commits, a deletion and a new file carries all of them
- **Success criteria:**
  - `cargo test -p worktree --lib handle::tests::carry_applies_rejected_diff_on_an_advanced_base -- --exact 2>&1 | rg -c "1 passed"` prints `1`
  - `otto ci` at the repo root exits 0

#### Phase 3: Retry wiring, prompt and the `done` guard
**Model:** opus
**Crates:** loopr, agents, context

- select the newest Bundle once, and derive both feedback and carry from it, per the table. Put it in a new module `crates/loopr/src/daemon/context/retry.rs`: `context.rs` is close to the 1500-line `bloat` limit
- call `carry` in `spawn_blocking` after `Worktree::create`; pass the outcome through `StateSummary`
- render the facts in `implementer/user.pmt` and the rule in `implementer/system.pmt`
- add the `done` guard and the empty-net-diff rule in `propose_bundle` and `force_propose`
- take `done` out of the ship sequence everywhere in `implementer/system.pmt`
- tests in `crates/loopr/tests/failure_paths.rs`:
  - `change_requested`: attempt 2's worktree holds attempt 1's file, and a propose with no edits yields the full diff against the current base and reaches a Tick
  - `reject`: attempt 2's worktree equals the base
  - newest Bundle is `IntegrationFailed`, an older one is `Rejected`: no carry, and the feedback is the failed validation, not the older review
  - the reviewer escalated without a Review: attempt 2 carries the work and is told it was never judged
- tests in `crates/agents`: `force_propose` with an empty net diff escalates and persists nothing; commit plus revert is refused by `propose_bundle`; `done` on a carried tree returns the error; `done` on a clean tree still works; `done` with no declared scope and an untracked test artifact still works
- **Success criteria:**
  - `cargo test -p loopr --test failure_paths change_requested_retry_carries_the_rejected_work -- --exact 2>&1 | rg -c "1 passed"` prints `1`
  - `otto ci` at the repo root exits 0

#### Phase 4: Make the reviewer's evidence citable
**Model:** sonnet
**Crates:** domain, agents, context, loopr

- render criterion ids and `Check N` headings; keep the exit code in the heading
- C2: `Bundle.dropped_paths`, set in both propose arms and in `force_propose`, rendered beside the recorded runs
- C4: fence claims and the noop justification
- `resolve_review_checkout` returns a check-environment failure instead of the target repo
- **Success criteria:**
  - a `context` test: a multi-line claim holding `exit_code: 0` renders inside a fence
  - a `domain` test: a Bundle row without `dropped_paths` loads
  - `otto ci` at the repo root exits 0

#### Phase 5: Evidence in the verdict, checked by code
**Model:** opus
**Crates:** domain, agents, context, loopr, store (the last two only where the new field breaks a `Verdict::Accept` literal or pattern)

- add the verdict field and types, the validation, the re-prompt and the conversion
- fill `CriterionResult.evidence` from the citation
- rewrite the schema and "Evidence rule" sections of `reviewer/system.pmt`. Drop the expected-nonzero exception and the line "`accept` carries `summary` and nothing else". Exempt the assertion form in the masking and named-command rules of both prompts
- three tests in `crates/context/src/reviewer/tests.rs` pin the old text and change with it: `system_prompt_distrusts_masked_exit_codes`, `system_prompt_limits_the_expected_exit_code_exception`, `system_prompt_keeps_notes_out_of_accept`
- update the fixtures that accept a Work with criteria and cite nothing: `stage_8_plan_to_tick`, `stage_9_director_plan_to_tick`, `failure_paths`, `reviewer_occ_regression`, and the `agents` reviewer seams. Give them a scripted `bash` run or a configured check. Never weaken the gate for a test
- tests: one per invalid shape (missing entry, duplicate entry, unknown criterion, no sources, unknown run, failed run, timed-out run); a bad accept followed by a good one is accepted; a spent budget converts to `ChangeRequested` with at least one issue and persists a Review; a bad accept followed only by malformed replies converts too; a red check spends no re-prompt; an old accept row loads
- **Success criteria:**
  - `cargo test -p agents --lib reviewer::tests::accept_without_evidence_becomes_change_requested -- --exact 2>&1 | rg -c "1 passed"` prints `1`
  - `otto ci` at the repo root exits 0

#### Phase 6: File changes through `bash` clear earlier runs
**Model:** sonnet
**Crates:** agents, context

- C1 as described, around `dispatch_action` in `run_implementer`, on the corrected-action path too
- reviewer prompt: the stale-run rule now applies when the Work has no Allowed Files, plus the one sentence for a command that tests and then edits
- tests: `sed -i` on an in-scope file drops the earlier run and keeps its own; a read-only command keeps both; a change to an ignored file keeps both; a file created inside a scoped directory drops the earlier run
- **Success criteria:**
  - `cargo test -p agents --lib implementer::tests::bash_edit_clears_earlier_runs -- --exact 2>&1 | rg -c "1 passed"` prints `1`
  - `otto ci` at the repo root exits 0

#### Operator step: paid rerun (not a build phase)

- Runs after Phase 6, on the author's yes, by the session that owns this doc. It calls the Anthropic API and spends money, with a cap of $10. The cap stops new spawns; work in flight finishes past it. The last two runs cost $1.61 and $3.40.
- **Approved by author: one paid `python-api` e2e rerun after the build, Sonnet implementer and Opus reviewer, capped at $10 (2026-12-25)**
- Command:

```
LOOPR_BUDGETS__PER_RUN_COST_USD=10 bin/e2e --build --implementer-model primary --reviewer-model advisor --check-command "uv run pytest -q" python-api
```

- Hypothesis: the merged branch has an honest suite, and exit 0 agrees with a reading of the branch.
- One run. A nonzero exit that names a true defect in the target means Phase 1 works. Read the run before asking for another.
- The carry is exercised only if the reviewer rejects something. If it does not, record that the carry was not exercised live.
- Copy the results the doc needs into this section. `/tmp` is volatile.

**Result (2026-12-25): run `20261225-031738` at `ca956937`, `bin/e2e` exit 3, $5.82, 692 s.** The Plan completed with 3 Ticks, and the target is wrong.

- The new check caught it: contract suite 9 passed, 1 failed (`test_schema`). `main.py` keeps bookmarks in a dict. It never imports `database.py` or reads `DATABASE_PATH`, so nothing persists. Docker, the target's 10 tests and the `/health` curl were all green. The old step would have reported exit 0.
- Bite: the target's suite went red for all six routes, so it tests the merged `app`. The hypothesis held for the suite, and exit 3 agrees with a reading of the branch.
- Carry, exercised live: `bd-p35r0` got `change_requested`, and the prompt of the next attempt listed `test_api.py` as carried.
- Evidence: 3 accepts, 36 criteria, all with a resolved citation. No accept was re-prompted or converted.
- Why the wrong app was accepted: none of the 10 criteria of the `main.py` Work names `database.py`, SQLite or `DATABASE_PATH`, although the goal says that all six endpoints delegate to `database.py`. Every criterion was met, with evidence.
- The reviewer then refused the test Work for in-memory state (criterion 13, "isolated SQLite database"). The fix was in `main.py`, outside that Work's scope, so attempt 2 asked for help. The Director retried with the same scope, and the reviewer accepted attempt 3 with the same in-memory fixture it had refused.
- That accept cites a run of the suite and `cat test_api.py` for criterion 13. Both ran and passed, and neither shows SQLite. This is the relevance limit stated under "What this does not catch".

## Acceptance Criteria

- [x] `bin/e2e-targets/python-api-check --self-test` exits 0.
  - Observed on main: `bin/e2e-targets/python-api-check --self-test` prints "no such file or directory", exit 127. The script does not exist yet; Phase 1 writes it.
- [x] `cargo test -p loopr --test failure_paths change_requested_retry_carries_the_rejected_work -- --exact 2>&1 | rg -c "1 passed"` prints `1`.
  - Observed on main: prints nothing, exit 1. The test does not exist yet; Phase 3 writes it.
- [x] `cargo test -p agents --lib reviewer::tests::accept_without_evidence_becomes_change_requested -- --exact 2>&1 | rg -c "1 passed"` prints `1`.
  - Observed on main: prints nothing, exit 1. The test does not exist yet; Phase 5 writes it.
- [x] `otto ci` at the repo root exits 0.
  - Observed on main: exit 0, "Workspace CI passed", at `5fed043c`.
- [x] In the paid rerun's run dir, this prints `0`: `jq -s 'group_by(.id)|map(.[-1])|map(select(.verdict.kind=="accept"))|map(select((.criteria|length)==0 or any(.criteria[]; .evidence==null)))|length' .loopr/taskstore/reviews.jsonl`
  - Observed on main: `3`, from run `20261225-000818` (3 accepts, 35 criteria, all with null evidence). It counts accepts that lack evidence. Cannot pass until Phase 5 ships and the rerun happens.
  - Observed after the rerun: `0`, from run `20261225-031738` (3 accepts, 36 criteria).

## Resolved Decisions

- 2026-12-25 (Claude, from the research brief): D8 and a4 are superseded for `change_requested` only. D1, D10 and D12 stand. The v4 loop is prevented by the `done` guard and by carrying uncommitted changes, not by discarding work.
- 2026-12-25 (Claude): carry onto the current base, not a branch cut from the rejected head. See Alternatives.
- 2026-12-25 (Claude): the typed verdict decides whether to carry. `reject` starts clean.
- 2026-12-25 (Claude): a bad accept is re-prompted, then converted. Never escalated.
- 2026-12-25 (Claude): the expected-nonzero exception is dropped, so code can check every citation.
- 2026-12-25 (Claude): the contract suite joins the bite check. The handoff asked only for the bite check, but its item is titled "exit 0 must mean the target is right", and the run merged an API that breaks its own contract.
- 2026-12-25 (Claude): the mutation check inside loopr is parked. `docs/intent.md` rule 2 favours it; rules 1 and 5 do not yet, because no rule yet says what to break on an arbitrary repo, and Phase 1 detects a repeat on this target.

- 2026-12-25 (panel round 1, both seats; Claude verified in the code): the design holds. Six must-fix items are folded in: `force_propose` could still write an empty Bundle, `done` cannot reach a Tick, the carry could revive a rolled-back sibling, unjudged work was still discarded, conversion had undefined cases, and the planned prompt edits left contradictions.
- 2026-12-25 (Claude, on panel M4): work that was never judged is carried. Discarding it is the same defect as discarding a near miss.
- 2026-12-25 (Claude, on panel M2): the no-op end state stays parked. This doc stops steering a retry into it.
- 2026-12-25 (panel orchestrator, upheld): `decide_accept` gets no second evidence check. C1, C2 and C4 stay in, because the handoff lists them to be decided here.

Synthesis: `~/.cache/review-panel/runs/2653e7f0/synthesis.md`.

## Alternatives Considered

### Retry A: cut the new branch from the rejected head
- **Pros:** no merge step
- **Cons:**
  - `worktree.sha()` is the base for the diff, the scope gate and `base_commit`, so the reviewer would see only the delta
  - `propose_bundle` refuses when HEAD equals the base, so an evidence-only retry could never propose
  - siblings merged in the meantime are missing, which is the v4 bug that led to the rebase
- **Why not chosen:** it breaks three things that the carry leaves alone

### Retry B: clean base, with the rejected diff shown in the prompt
- **Pros:** no git work
- **Cons:** the model has to retype correct code, pays tokens for it, and can drift, which is this run's failure in a smaller form
- **Why not chosen:** it asks the model to do what git does exactly

### Evidence A: a free-text evidence field per criterion
- **Cons:** code cannot check it
- **Why not chosen:** it moves the opinion to a new field

### Evidence B: convert at once, no re-prompt
- **Pros:** simplest
- **Cons:** a numbering slip costs a whole implementer attempt; a reviewer call cost $0.08 to $0.16 in this run
- **Why not chosen:** the retry loop exists already

### e2e: grep `test_api.py` for `from main import`
- **Pros:** one line
- **Cons:** an import proves nothing about use, and an honest suite can import another way
- **Why not chosen:** `docs/intent.md` prefers an exit code

## Technical Considerations

### Dependencies

- No new crate dependency expected. If hashing needs one, use `cargo add`.
- The e2e check needs `uv` and `git`, which `bin/e2e` already uses for this target.

### Blast Radius

- This repo only. Phases 1 and 2 are independent. Phase 3 needs 2. Phase 5 needs 4. Phase 6 needs only the existing run log.
- Every new Review passes the new gate, so any target whose criteria get no executed evidence stalls where it was accepted before. That is intended and visible.
- Prompts resolve target first, then user (`~/.config/loopr/prompts/`), then baked. A target seeded by `loopr init` keeps its old prompts, never shows the reviewer the new schema, and every accept there converts to `change_requested`. It fails closed, and it stalls every Plan on that target until `loopr init --force` refreshes the prompts, which also overwrites customizations. `bin/e2e` does not call `init`, so the rerun is not affected.

### Performance

- Carry: one merge and one reset per retry.
- C1: one `git ls-files` and a hash of the in-scope files, twice per `bash` call.
- e2e: eight short pytest runs in sequence, 0.3 to 0.6 seconds each in the prototype, plus one environment setup.

### Security

- Carried content is agent-written and was already in the target's object store. Paths outside the Work's scope cannot be in a Bundle, and the propose gate checks again.
- Git hooks are off for the carry merge, so a carry runs no hook.
- C4 closes a way for a claim to imitate a harness-recorded run.

### Testing Strategy

- Each phase names its tests, with positive and negative cases. `plan-bite` proves that they can fail.
- Seams: the carry is tested through the daemon spawn path, and the gate through `run_reviewer` with the real context builder.
- Whether a model uses carried work well, or cites well, shows only in a live run.

### Rollout Plan

- One feature branch, one commit per phase. Merge to local `main` after the audit and the rerun.

## Risks and Mitigations

| Risk | Likelihood | Impact | Mitigation |
|------|------------|--------|------------|
| Carried work anchors the implementer on a bad approach | Med | Med | `reject` starts clean; `max_work_attempts` caps the chain |
| The v4 empty-Bundle loop returns | Low | High | `done` guard; empty net diff refused in `propose_bundle` and `force_propose`; an unchanged carry proposes the full diff; all tested |
| The reviewer cites any green run to pass the gate | Med | Med | Citations are persisted and readable; relevance is stated as not gated; the mutation check is parked with a trigger |
| Criteria no command can cover (docker inside the sandbox) now stall | Med | Med | The stall is visible and names the criterion; the prior doc already tracks unrunnable named commands |
| An honest suite calls route functions directly and stays green on a mutant | Low | Low | The goal requires `TestClient(app)`, so the check is right to fail it |
| The contract suite is stricter than the goal | Low | Med | Each assertion comes from a line in the goal's "Contracts" or "Acceptance Criteria" |

## Open Questions

None.

## References

- `docs/intent.md`
- `docs/plan/2026-12-24-dropped-action-arrays-and-reviewer-test-ownership.md` (Operator step, Implementation Audit)
- `docs/design/2026-04-21-worktree-lifecycle.md` (D1, D8, D10, D12), `docs/design/2026-04-21-pre-design-brief.md`
- `docs/vision.md` amendment a4
- `docs/design/2026-07-11-verified-swarm.md` (Phase 20 gate)
