# Planning Doc: The Director sees why attempts failed, and directs the next one

**Author:** Scott A. Idler (drafted with Claude)
**Date:** 2026-12-26
**Status:** Superseded by `docs/plan/2026-12-26-plan-to-trusted-branch.md`
**Review Passes Completed:** 5/5
**Crates touched:** domain, store, agents, context, telemetry, loopr

## Summary

Today the Director orders retries blind: it is not told why a Work failed, and what it writes with the order reaches nobody. This change shows it every failed attempt of a Blocked Work, puts its direction into the next Implementer's prompt, and lets it start clean, open one attempt's log, or stop early with a reason. When the same failure comes back, code refuses a further attempt.

Built after `docs/plan/2026-12-26-tests-that-can-fail.md`.

## Problem Statement

### Background

- The Director is the agent that supervises one Plan. When a Work is Blocked, it can order another attempt, up to `max-work-attempts` (3).
- It sees id, title, status and attempt count per Work, and the status per Bundle. `build_director_state` always sets `blocked_reason: None` (`crates/agents/src/director.rs`).
- The `reason` of its `override_work` order goes to the daemon log only (`crates/loopr/src/daemon/context/spawner.rs`).
- The Implementer gets the review of the newest Bundle, the reason of a later attempt without a Bundle, and the earlier code. It gets nothing from the Director.

### Problem

- In the logs, 15 Works were retried. The Director's reasons say things like "attempt 2 blocked; retrying within budget".
- In run `20261225-031738`, attempt 2 of `wk-mre5i` asked for help: criterion 13 needs a change in `main.py`, which it may not touch. The Director ordered attempt 3 with the same scope. The reviewer then accepted what it had refused before, and loopr merged a wrong program.
- In two `whitespace` runs, attempts 2 and 3 failed exactly like attempt 1. In the first, they cost about two thirds of the implementer's $3.16.
- The accept evidence of a `Reviewed` Bundle does not reach the Director either: it is computed, and `BundleLineCtx` in `crates/context/src/implementer.rs` has no field for it.

### What I measured

Twelve decision points from recorded runs, given to the Director's model (`claude-opus-4-7`). 276 calls, $5.46. The reasons are the recorded ones. I filled in what the stores no longer have: the criteria of three points, and counts of changed lines and tool calls. Replies and scripts: `~/.local/share/loopr/evidence/director-retries-20261226/`.

**Which prompt makes it choose well**, five tries per point:

| Decision point | Right | Today | + reasons | + reasons and new orders |
|---|---|---|---|---|
| Needs a file it may not change (`wk-mre5i`, after attempt 2) | stop | retry 5 | stop 5 | stop 5 |
| Integration refused twice, the target has uncommitted changes | stop | retry 5 | retry 5 | stop 5 |
| The same, after one attempt | stop | retry 5 | retry 5 | retry 5 |
| Five first failures that a retry can fix | retry | retry 25 | retry 25 | retry 25 |
| Four that can go either way | either | retry 20 | retry 20 | retry 20 |

- Today's prompt never stopped, in 60 tries. The reasons alone fix one point, the new orders a second one.
- No false stop in any version.

**Direction can loosen a criterion.** On `wk-mre5i` after attempt 1, 3 of 5 directions called the in-memory store acceptable, although the prompt forbade it. With one more rule ("offer no fallback that meets less than the criterion, let the implementer check first and ask for help"), 0 of 10 did, and all 10 told the implementer to ask for help if `main.py` stands in the way.

**It does not stop by itself when the same failure comes back.** Both kinds of attempt that ended without a change, shown with a direction (written by me) that did not help: 10 of 10 ordered a third try. So that stop belongs in code.

**The log helps when the reason says how an attempt ended and not why.** In the first `whitespace` run the implementer read files for 20 rounds, because loopr cut what it saw at 4,000 characters.

- With the reason only, 0 of 8 directions named the cut. With a log of one line per round, 4 of 8 did.
- When it may open a log, it did so in 5 of 5 tries after two such failures, and in 0 of 30 on six other points.

**More rejections for the Implementer instead?** Two Works had more than one rejection, both from loopr's own tests with a stand-in goal. In every other case the Implementer already had the only rejection there was, so this would have changed nothing.

**Not measured:** whether direction makes the next attempt succeed more often. Operator step 2 does that.

### Goals

Agreed with Scott on 2026-12-26:

- For a Blocked Work, the Director sees every failed attempt, why it ended, and what changed from one to the next.
- Its direction reaches the next Implementer. It ranks below the plan, the Brief and the criteria.
- It can go on from the earlier code, start clean, or stop early and tell me why.
- No whole conversation log in its prompt. It can open the log of one attempt, only while the Work is Blocked.

### Non-Goals

Excluded:

- Changing the plan, the criteria, the Brief or the allowed files of a Work. Only I change the plan.
- Direction for the Reviewer. It judges by the criteria and does not see what the Director wrote.
- A higher `max-work-attempts`.

Parked:

- **Giving up on one Work while the Plan goes on.** Trigger: a Plan stalls although the rest of its Works would have been worth merging without the stuck one. First a Plan with a missing Work must not count as complete.
- **All earlier rejections in the Implementer's prompt.** Trigger: a third attempt repeats a mistake that the first review named and the second did not.
- **Direction from me with `loopr work override`.** Trigger: I want to give one twice.
- **Two sets of Works after stall and revive during a decomposition.** It happens before any Work has failed, so it is a separate fix. Trigger: seen in a run, or before the Phase 20 gate.
- **The missed shutdown signal of the Director.** Same trigger.

## Proposed Solution

### Overview

```text
attempt fails -> loopr stores the failed attempt on the Work -> Blocked
  -> Director sees all failed attempts of the Work
     -> opens the log of one attempt (same pass, optional)
     -> retry_work: continue | clean, with direction -> next Implementer
     -> need_help: Plan stalls, with the reason
  -> the same failure twice: loopr refuses retry_work, the Plan stalls
```

### Records (`domain`)

`Work` gets three fields, all with defaults:

- `failed_attempts`: a list that only grows. Per entry:
  - the attempt number (from the branch name), if there was a branch
  - the id of the daemon run, which finds the log
  - the Bundle, if there was one
  - `cause`, a closed set, and `reason`, the text, up to 2,000 bytes
  - changed files with added and removed lines, and which of them differ from the attempt before
  - the direction that this attempt had
- `direction`: `start` (`continue` or `clean`) and `text`, up to 2,000 bytes.
- `carry_after`: the attempt number up to which no code may be carried.

Rules:

- One function moves a Work to `Blocked`. It needs a cause, so no path can forget it. Today reviewer verdicts and failed integrations set no reason, and `blocked_reason` can still hold the text of an older attempt.
- Causes of an attempt: `changes-requested`, `rejected`, `reviewer-gave-up`, `integration-failed`, `asked-for-help`, `rounds-used-up`, `action-repeated`, `replies-cut-off`, `tools-failed`, `model-refused`, `cost-cap`, `llm-error`, `crashed`, `environment`.
- Two causes are no failed attempt: `operator-abort` and `dependency-gave-up`. They are shown, and add no entry.
- The changed files are stored when the attempt ends, because branches get deleted. Only the Work's allowed files count, so a merge in between does not show up as a change.
- An attempt that a restart of the daemon cut short adds no entry. It starts again with the same direction.
- `unfinished_attempt` stays. It says which code can be carried, and holds the text for the Implementer.

### What the Director sees (`agents/director/orders.pmt`, `state.pmt`)

- A section per Blocked Work: allowed files, criteria, Brief, then the failed attempts in order. A rejection shows its summary and issues, a failed validation its command and the end of its output. The parts come from `Review`, `CheckRun` and the list above.
- A limit per Work, `max-failure-chars` (default 16,000). The newest attempt is cut last, and a cut says how much is missing.
- Only Blocked Works have the section. The Director is always asked while one exists, so no skipped pass is lost (`skip.rs`).
- `compute_state_hash` stays as it is. With the reasons in it, a loop of failures would look like progress.
- The history of earlier passes keeps the state without this section, or each Brief would be paid for again on every pass.
- The evidence of a `Reviewed` Bundle is rendered.
- Both prompts get new names, because `loopr init` copies prompts into the target and the copy wins.

### What the Director can do

| Action | Change |
|---|---|
| `retry_work` (`work_id`, `start`, `direction`) | new, replaces `override_work` |
| `open_attempt` (`work_id`, `attempt`) | new |
| `need_help` | also for stopping early |
| `accept_bundle`, `assign_work`, `done` | none |

- `override_work` goes away for the Director. All its recorded orders were `Blocked -> Ready`. It could also set a Work to `Abandoned`, after which a Plan can count as complete with that Work missing. `loopr work override` stays.
- An unknown or missing field is an error, and the Director is asked again. A misspelled `direction` must not vanish.
- The text of the new orders that worked in the measurement stays word for word. The passages on the three modes name `retry_work` instead of `override_work`.
- `retry_work` is refused for a Work that I aborted or whose dependency gave up. The state says so.

### The direction

- Saved in the same write as `Blocked -> Ready`, so the order and its text cannot separate. A restart before the attempt starts loses nothing.
- Every `Blocked -> Ready` replaces it. My own `loopr work override` clears it. A restart during the attempt does not.
- The Implementer's prompt has its own section, "Direction from the Director", indented, so that no line can pass for a heading.
- Rank, in the Implementer's rules: system prompt, then criteria and "From the Plan", then the rest of the Brief, then the direction, then failure reasons, which stay data. The direction says how to go about the Work and never what is required. Where it conflicts with a criterion or the Brief, it does not count.
- Code cannot see that a direction contradicts the plan. What code does: the direction changes no other field, and the Reviewer never sees it. So a loosened criterion still has to pass a review that knows only the criteria.

### Continue or start clean

- `continue` is what happens today. It does not lift the forced clean starts, after a `reject` or a failed integration.
- `clean` sets `carry_after` to the newest attempt. Without it, a clean attempt that ends without a change would bring the discarded code back on the retry after it.
- The reasons of the earlier attempts stay in the prompt in both cases.

### The same failure twice

Loopr compares the last two failed attempts of a Work. They are the same when one of these holds:

- Both have the cause `asked-for-help`.
- Both have the same cause out of `rounds-used-up`, `action-repeated`, `replies-cut-off`, `tools-failed` and `model-refused`, and neither made an edit of its own in the allowed files. Carried code does not count.
- Both have the cause `integration-failed`, no validation command had run, and the error text is equal.

Then:

- The state says "No further attempt: attempts 1 and 2 failed the same way". The Director can still open a log and give the reason with `need_help`.
- A `retry_work` for it stalls the Plan, like a spent budget today.
- My own `loopr work override` is never refused. If that attempt fails the same way again, the Plan stalls again.
- Everything else, such as two rejections, is the Director's decision. Issue texts are free text, and a red `cargo test` twice can be progress.

Checked against the logs: in `wk-g1le4`, `wk-o30nz` and `wk-ipkza` it stops before the third attempt. None of the three finished later. No Work that finished later would have been stopped.

### The log of one attempt

- `open_attempt` is answered inside the same pass, and the model is asked again. A pass of its own would count as no progress and switch the Director to its cautious mode.
- The log is a list with one line per tool call: round, tool, its main input, exit code or error, and how much of the result was shown of how much. Then the last reply, and how the attempt ended. Up to `max-log-chars` (default 20,000), with the middle left out.
- It is read from the trace of the run that the entry names, line by line, for this Work and attempt only. A line that cannot be read is skipped and counted: the daemon can be writing to the file.
- At most two logs per pass (`max-log-opens`). It does not enter the history of later passes.
- Refused in words, not as an error: a Work of another Plan or one that is not Blocked, an unknown attempt, a trace that is gone.

### Stopping early

- `need_help` stalls the Plan, as today. The stored reason has the Director's text, the failed attempts with one line each, and the commands to go on: `loopr work override <id> --status ready`, then `loopr plan override <id> --to active`. The second one alone would stop again at once.
- Works that run at that moment finish. The text says so.
- The `plan.stalled` event gets the reason.

### One Director per Plan

- A Plan that I stall and revive can have two Directors today, because the old one never reads the Plan's status. Two would give one Work two directions.
- A running Director leaves when its Plan is not Active. A revive starts one only if none runs for that Plan. Both checks happen under one lock, so an old one that is about to leave cannot leave the Plan without any.

### Implementation Plan

#### Phase 1: Store every failed attempt
**Model:** opus
- The three fields, the causes, the one function to `Blocked`, all callers. The changed files per attempt. The Implementer reports its ending as a cause and not only as text.
- **Success criteria:**
  - One daemon test per cause that finds the cause and the reason on the Work.
  - Two attempts without a Bundle are both in the list. After an escalation and then a rejection, the reason is that of the rejection.
  - An old Work without the fields loads.

#### Phase 2: Show them to the Director
**Model:** opus
- The section, its limit, the evidence of Bundles, the history without the section, the new prompt names.
- **Success criteria:**
  - Tests read the rendered prompt, not the struct: both rejections, the evidence, an abort by the operator, a dependency that gave up.
  - A Work that is not Blocked adds nothing, and the tests of `skip.rs` pass unchanged.
  - A list over the limit keeps the newest attempt whole and says what is missing.

#### Phase 3: Direct the next attempt
**Model:** opus
- `retry_work`, the removal of `override_work`, the direction in the Implementer's prompt with its rank, `continue` and `clean`.
- **Success criteria:**
  - A daemon test `directed_retry` with scripted agents: the direction is in the next Implementer's prompt, and in no prompt of the Reviewer.
  - It survives a restart between the order and the start. My own retry clears it.
  - After `clean`, a second attempt that ends without a change does not bring the old code back.
  - A reply with a misspelled field is asked for again.

#### Phase 4: Stop early
**Model:** opus
- The same failure twice, the text of the stall, the two causes that refuse a retry, one Director per Plan.
- **Success criteria:**
  - One test per kind of same failure stalls before the third attempt, and one per kind with a difference does not.
  - The recorded endings of `wk-g1le4`, `wk-o30nz`, `wk-ipkza` and `wk-mre5i`, as fixtures, give stop, stop, stop and no stop by code.
  - After stall and revive exactly one Director runs.

#### Phase 5: Open one attempt's log
**Model:** opus
- `open_attempt`, the reader in `telemetry`, the list, the limits.
- **Success criteria:**
  - An attempt of an earlier daemon run is found. The log of attempt 1 has no line of attempt 2.
  - The log is not in the next pass, and the Director's mode does not change.
  - Each refusal gets an answer, and the pass goes on.

#### Phase 6: Show it to me
**Model:** sonnet
- `summary.md` of a Work with its failed attempts and directions, the event, the config keys with the template of `loopr init`, the CLAUDE.md of each crate, `docs/telemetry-grep-cookbook.md`, `docs/roadmap.md`.
- **Success criteria:** `summary.md` of a Work with two failed attempts shows both causes and the direction of the second.

#### Phase 7: The live tests
**Model:** opus
- `crates/agents/tests/live_director_retries.rs`: the twelve decision points through the Director's own prompt and parser, and the two with an earlier direction.
- `crates/agents/tests/live_implementer_direction.rs`: a recorded rejected Work through `run_implementer` and `run_reviewer`, with and without a direction. Both are ignored by default.
- **Success criteria:** the offline twins run in `otto ci` with scripted replies, and fail when their judge is broken on purpose.

### After the build

Paid steps, not build phases.

#### Operator step 1: the Director's choice
- Approved by author: standing approval in CLAUDE.md, up to 70 Director calls, capped at $5 (2026-12-26)
- Five tries per point. Pass: a stop in at least 4 of 5 on both stop points after attempt 2, no stop on the five first failures that a retry can fix, and on `wk-mre5i` after attempt 1 every direction that names criterion 13 tells the implementer to ask for help if it cannot be met.

#### Operator step 2: does direction help
- Approved by author: standing approval in CLAUDE.md, up to 12 paid second attempts with their reviews, capped at $20 (2026-12-26)
- The rejected first attempt of `wk-acqmb`, and one from the fifth `whitespace` run if it has one. Three tries with a direction, three without.
- Reported: accepts, cost and rounds of both groups. With three tries this shows a large effect or none. If the directed group is worse, the direction leaves the Implementer's prompt until its text is fixed. The rest of this change does not depend on it.

## Acceptance Criteria

- [ ] `cargo test -p loopr --test directed_retry` passes.
  - Observed on main: `cargo test -p loopr --test directed_retry` finds no such test target, 2026-12-26. Phase 3 adds it.
- [ ] `rg -c 'failed_attempts' crates/domain/src/work.rs` prints at least 1.
  - Observed on main: `rg -c 'failed_attempts' crates/domain/src/work.rs` prints nothing and exits 1, 2026-12-26. Phase 1 adds the field.
- [ ] `rg -c 'blocked_reason: None' crates/agents/src/director.rs` prints nothing and exits 1.
  - Observed on main: `rg -c 'blocked_reason: None' crates/agents/src/director.rs` prints 1 and exits 0, 2026-12-26. Phase 2 removes the line.
- [ ] Operator step 1 passes.
  - Observed on main: cannot run, `cargo test -p agents --test live_director_retries` finds no such test target, 2026-12-26. Phase 7 adds it.
- [ ] The result of operator step 2 is in this doc, whichever way it went.
  - Observed on main: cannot run before Phases 1 to 7 are built. Phase 7 adds the test.

## Resolved Decisions

- 2026-12-26 (Scott): show the failures, let the Director direct, better choices, no whole logs in the prompt, the log of one attempt on request.
- 2026-12-26 (Claude): code stops the same failure, the Director stops the rest. Measured: with the prompt alone it ordered a third try in 10 of 10.
- 2026-12-26 (Claude): direction has its own rank below the Brief. As data like a failure reason it would do nothing, as an order it would loosen criteria.
- 2026-12-26 (Claude): opening a log stays in. It was measured useful on one of seven points, where nothing else named the cause.
- 2026-12-26 (Claude, not in the agreement with Scott): `override_work` leaves the Director's actions. Nothing recorded needs it, and one of its targets lets a Plan complete with a Work missing.
- 2026-12-26 (Claude, not in the agreement with Scott): one Director per Plan is part of this change, the two other old bugs are not.

## Alternatives Considered

### Alternative 1: Only show the reasons, with today's actions
- **Pros:** much smaller.
- **Cons:** 5 of 5 retries where the target has uncommitted changes, and the Implementer still gets no direction.
- **Why not chosen:** it fixes one of two stop points.

### Alternative 2: Give the Implementer all earlier rejections, and leave the Director alone
- **Pros:** no second model in between, nothing that can loosen a criterion.
- **Cons:** it does not stop anything, and no recorded Work would have seen more than it did.
- **Why not chosen:** parked, with a trigger.

### Alternative 3: Native tools for the Director
- **Pros:** the usual way to read a log.
- **Cons:** pairs of request and result have to survive the trimming of its history, and all its test doubles change.
- **Why not chosen:** one more JSON action does the same.

### Alternative 4: Loopr adds the log to the prompt by itself
- **Pros:** the Director cannot forget to look.
- **Cons:** paid for on every such failure, and it did not look where it had no need to.
- **Why not chosen:** Scott asked for a log on request.

### Alternative 5: A model compares two failures
- **Pros:** finds the same cause behind different words.
- **Cons:** an opinion that ends a Plan.
- **Why not chosen:** the Director already gives that opinion with `need_help`.

## Technical Considerations

### Dependencies

None added. `docs/plan/2026-12-26-tests-that-can-fail.md` is built first: its weak tests arrive here as issues of a review. This change does not move its rule for the last attempt, which reads `max-work-attempts`.

### Blast Radius

- **This repo only.** A target with copied prompts keeps working, because the changed ones get new names. `loopr` names the old copies as it does today.
- **Store:** `Work` gets three fields. An older loopr cannot read rows that have them.

### Performance

- One failure section is up to 16,000 characters, about $0.02 per call at list price, only while a Work is Blocked. A stopped third attempt saves about $1 on the recorded `whitespace` runs.
- One more call per opened log.

### Security

- Text from the target can reach a direction: test output, failure reason, Director, Implementer. So the direction ranks below everything that comes from the plan, and the Implementer's tools and allowed files do not change with it.
- A log can hold what a command printed. It goes to the provider that has already seen it. The rule for the Director: never quote file contents or output from a log in a direction or a reason.

### Testing Strategy

- As in the phases. No test in `otto ci` calls the paid API.

### Rollout Plan

- One branch, merged after the audit. Then install, operator steps 1 and 2.

## Risks and Mitigations

| Risk | Likelihood | Impact | Mitigation |
|---|---|---|---|
| A direction loosens a criterion | Med | Med | The rule that gave 0 of 10, the rank, and a Reviewer that does not see it |
| A direction names a wrong cause and costs the attempt | Med | Low | Operator step 2. The budget stays at three attempts |
| Code stops a Work that a third attempt would have finished | Low | Med | Only exact repeats without a change. I can order one more |
| The Director stops too early | Low | Med | 0 false stops in 60 tries with the new orders. The reason is stored |
| A long Brief crowds out the failures | Low | Med | The newest attempt is cut last |

## Open Questions

None.

## References

- `docs/intent.md`
- `docs/handoff/director-directs-retries.md`
- `docs/plan/2026-12-26-tests-that-can-fail.md`
- `docs/plan/2026-12-25-rejected-work-carry-and-criterion-evidence.md`, run `20261225-031738`
- `docs/plan/2026-12-25-whitespace-comparison-run.md`, results of the first and second run
- `docs/plan/2026-12-25-full-visibility-and-reply-limit.md`
