# Planning Doc: See everything loopr does, and survive a reply that is too long

**Author:** Scott A. Idler (drafted with Claude)
**Date:** 2026-12-25
**Status:** Implemented
**Review Passes Completed:** 5/5 (+ one panel round, all findings dispositioned)
**Crates touched:** telemetry, llm, context, agents, decomposer, domain, integrator, tools, loopr

## Summary

The second `whitespace` run stalled because three replies went over the output limit, and loopr threw away the replies, the edits and the reason. This doc does two things, in this order. First, loopr writes one trace file per run that holds every model call, every handoff between stages, every tool call and every file touched. Second, a reply that is cut off no longer ends the attempt, and an attempt that fails hands its edits to the next one.

Guide: `docs/intent.md`. "Does it keep the failure visible?" and "Is it the smallest change that a failing run asked for?"

## Problem Statement

### Background

Run `whitespace-run-20261225-154611`, $2.50, Plan stalled. Trace in `docs/plan/2026-12-25-whitespace-comparison-run.md`, "Result of the second run".

Implementer calls, from `costs.jsonl`:

| Attempt | Output tokens per call | How it ended |
|---|---|---|
| 1 | 290, 8,192 | cut off |
| 2 | 288, 8,192 | cut off, on the same input size as attempt 1 |
| 3 | 289, 1,419, 114, 143, 8,192 | cut off, 5 edits in 3 files lost |

- 9 implementer calls were billed. The transcript holds 6.
- All three branches equal the base.
- What the three lost replies said, or how long they would have been, nobody can tell.

### Problem

**Visibility**

1. **Failed calls leave no text.** The agents write the transcript after a call succeeds. A failed call returns through `?` before that (`run_implementer`, `crates/agents/src/implementer.rs`).
2. **Stage inputs are never written.** What the retry was told, which edits were carried, what the Director saw: gone.
3. **Two roles are missing or changed.** The Director writes no transcript, and it was the most expensive role: 25 calls, $1.59. The reviewer's transcript holds loopr's rendering of the verdict, not the reply.
4. **Transcripts cut long prompts.** `ITERATION_BYTE_CAP` is 100 KB per iteration, a quarter of it per section.
5. **No list of files.** What an attempt read, changed or created has to be pieced together.
6. **`loopr -l debug daemon start` drops the level.** `run_active_daemon` (`crates/loopr/src/daemon.rs`) reads only `LOOPR_LOG_LEVEL`. `bin/e2e` and the comparison driver use the flag, so no run has debug lines.

**The reply limit**

7. **A cut-off reply is fatal.** `extract_text_block` and `extract_tool_call` (`crates/llm/src/anthropic.rs`) turn `stop_reason: max_tokens` into `Fatal(ContextExhausted)` and drop the text. The name is wrong too: the prompt was about 21,000 tokens.
8. **One limit of 8,192 for all roles.** It was picked for the decomposer's reply.
9. **A failed attempt's edits are deleted.** `spawn_implementer_for_work` (`crates/loopr/src/daemon/context.rs`) removes the worktree with nothing committed. Only the changes of a Bundle reach the next attempt.

### Goals

From me, 2026-12-25: "are we logging the fuck out of both, what it is doing and what the back and forth with the agent is, files accessed, made, etc?" and "we also need to know what is passed to each stage inside of looper".

- Every model call is saved whole, both directions, every role, also when it fails.
- The input and output of every handoff between stages is saved.
- Files read, changed, created and deleted are listed per turn and per attempt.
- What a failed attempt changed on disk is kept.
- `-l debug` works.
- One cut-off reply does not end the attempt. Several in a row without one complete action still do, through the existing limit on replies that cannot be parsed.
- The next attempt starts from the edits of a failed one, and knows why it ended.

### Non-Goals

Excluded:

- **Files that a shell command only reads.** `bash cat src/a.rs` shows up as the command and its output, not in the file list. Listing them needs system call tracing.
- **Files that git ignores,** such as build output. They are not in the changed list.
- **The Director's cost.** It polls while it waits. Its own fix, once the trace shows what the 25 calls said.
- **Removing old traces.** Nothing in loopr removes old logs today.

Parked:

- **Streaming replies.** Trigger: a run where a reply is cut off at 20,000 tokens and the attempt still fails, or a call that dies on an idle connection.
- **A limit per role.** Trigger: a role that needs a different value from the others.
- **Edits of an attempt that is killed.** `work override --status blocked` and a killed daemon still lose uncommitted edits. The trace holds every `write` and `edit` whole, so they can be read back. Trigger: the first time I need one back.
- **Branches of failed attempts.** The reaper deletes only branches that still have a worktree, so these stay. They hold commits now. Trigger: they get in the way.

## Proposed Solution

### Overview

```text
Part 1   trace.jsonl, one per daemon process, always on, never cut
           call     request before it is sent | reply or error after it
           stage    input before a stage runs | output after it
           check    one executed check, with its output
           tool     one action of the agent, with its result
           turn     files read, changed, created, deleted in one turn
           attempt  the same for the attempt, plus the patch
         loopr logs trace   reads it

Part 2   reply cut off  ->  run the complete actions at its start, tell the agent, go on
         attempt fails  ->  commit its edits, next attempt starts from them
```

### Part 1: the trace

**Where.** `trace.jsonl` in the process's run directory, beside `events.log`: `$XDG_DATA_HOME/loopr/sessions/<session>/targets/<target>/runs/<process>/`. Mode 0600. Not under the target's `.loopr/`, because part of that gets committed. The comparison runs keep their XDG folder inside the run directory, so the evidence stays complete.

**Writer.** `telemetry::trace::Trace`, a plain synchronous writer. One line is one `write_all` on a file opened for append, under a mutex. It knows nothing about LLMs: it takes a kind, the ids and a JSON value. A line that cannot be written logs a `warn!` and the run goes on, like `CostSink`. The next line that can be written is preceded by a `lost` line with the count, and the reader shows it.

- Synchronous, because the request line has to be on disk before the call starts. `events.log` is written the same way.
- Independent of the log level.

**How the call sites reach it.** `llm::CallContext` is already set for all four roles, and exists so that the trait and its test fakes stay as they are. It gains:

```rust
pub struct CallContext {
    pub plan_id: Option<String>,
    pub work_id: Option<String>,
    pub role: Option<String>,
    pub bundle_id: Option<String>,        // new: reviewer
    pub attempt: Option<u32>,             // new: implementer, reviewer
    pub iteration: Arc<AtomicU32>,        // new: set by the agent loops at each turn
    pub trace: Option<Arc<Trace>>,        // new
}
```

`CallContext::record(kind, data)` stamps the ids and writes.

- **Inside the agents** (model calls, tools, turns, checks, Director iterations) it is called on `CallContext::current()`.
- **In the daemon** most stage lines fall outside the scope of the task-local: worktree creation, the carry and the reviewer's checkout come before it, outputs, panics and the `attempt` line after it, and integration has none. There `current()` returns an empty context. So `DaemonContext` holds the `Arc<Trace>`, builds the context at the start of the task, keeps a clone, and calls `record` on that clone. Integration builds its own.
- **No trace in the context:** a `warn!` for every kind of line, so that a new site cannot go dark without a word. Tests that do not care see only the warning.

Every line:

```json
{"ts": 1766700000000, "kind": "tool", "plan": "pl-..", "work": "wk-..", "attempt": 3,
 "bundle": null, "role": "implementer", "iteration": 5, "data": {}}
```

**`call`: recorded in `AnthropicClient`, not in `MeteredLlmClient`.** Only there the raw body, the status and the cut-off text exist.

- `send_request` and `send_free_request` hold the same HTTP code twice. It becomes one function that writes a line before the send and one after it. Both carry the same `call` id.
- Request line: the JSON body that goes out.
- Reply line: HTTP status, request id, latency, stop reason, outcome, and the body that came back (as text when it is not JSON). For a timeout or a network error: the error text.
- Each retry has its own pair. A request without a reply means that the process died or the call was aborted.
- The API key is in a header and not in the body, so it is not in the trace.

**`stage`: input before, output after.** An error or a panic is an output, as text.

| Stage | Recorded at | Input | Output |
|---|---|---|---|
| decompose | `transport/handler.rs`, input before `decompose`, output after the Works are saved, because their ids can change there | Plan, decomposer config | the saved Works, or the error |
| implement | `daemon/context.rs`, from worktree creation on | Work, base commit, branch, feedback, what was carried | Bundle, or the error, also when the worktree or the carry fails |
| review | `daemon/context.rs`, from the checkout on | Bundle, Work, check commands, checkout path | Verdict, or the error, also when the checkout fails |
| integrate | `daemon/context/integration.rs`, per try, with the number of the try | Bundle, Plan id | Tick or the error, plus the Bundle's validation `CheckRun` rows from the store. A timeout is only in the error |
| direct | `agents/src/director.rs`, per iteration | `DirectorState` | the actions, or the error |

`StateSummary`, `PriorWork`, `PriorWorkState`, `DirectorState`, `WorkLine`, `BundleLine` and `DirectorAction` gain `Serialize`.

**`check`:** command, exit code, duration, output, one line per executed reviewer check. Output over 32,000 bytes per stream is cut by the tool layer, which saves the whole in a file. `CheckOutcome` gains that path, and the trace names it. For checks that file goes to the system's temp folder today, because the daemon builds `ProductionCheckRunner` with no directory. It gets the run directory, like the agent's commands. `bash` results already carry it. Validation output is limited to 64 KiB, first and last part, as in its `CheckRun`.

**`tool`:** from `dispatch_observed` (`crates/agents/src/implementer.rs`), the one place that every action passes. The whole action, the kind of result, the whole output, and the duration. An action that ends in a `DispatchError` is recorded too, and so is `force_propose`, which does not pass this function.

**`turn` and `attempt`: the file lists.**

- `read`: paths of successful `read` calls.
- `matched`: paths that `grep` and `glob` returned.
- `changed`, `created`, `deleted`: from git, because `bash` changes files too. A snapshot holds every path that differs from the base (tracked or untracked), its content hash, its kind and executable bit (as in `evidence/snapshot.rs`), and whether the base has it. Two snapshots give the lists. The first is taken after carried edits are applied, so they do not count as the agent's.
- `turn` compares with the previous turn. It is written on every way out of a turn, also on an error.
- `attempt` compares the end with the start. It adds how the attempt ended, the branch and commit of the kept edits, the paths left out of that commit, and the patch against the base. The patch is taken from the working tree before the commit, with new files and files out of scope. A file over 1 MB is named with its size, without its content. A file whose diff is not UTF-8 is named too (`not_utf8`), because the JSON of the trace cannot hold its bytes.
- `matched` holds the paths that can be read from the output. A `grep` output that was cut gives a partial list, and the line says so.

**A failed attempt's edits are kept.** On every way that `run_implementer` ends without a Bundle, the daemon commits the changes in the Work's scope to the attempt's branch, before the Work goes `Blocked`.

- `commit_partial_for_inspection` (`crates/agents/src/dispatch.rs`) does this today, for `need_help` only. It becomes the one function for all cases, and `need_help` stops calling it itself.
- It runs with `core.hooksPath=/dev/null`, as `carry.rs` does: a hook of the target can refuse half-done work, and `--no-verify` does not stop all of them.
- It returns the base, the head and the paths left out. The head counts commits that the agent made itself earlier in the attempt, also when the tree is clean at the end.
- The limits of `force_propose` apply (100 files, 10 MB per file). A Work without a scope could otherwise commit build output.
- Files out of scope that an earlier commit of the attempt holds, from the agent or from a hook of the target, are put back to the base by one more commit, and named in `left_out`. The kept head differs from the base only in the scope. If that commit fails, the head is not carried. A Work without a scope is not affected.
- If the commit fails or a limit is hit, the edits are not carried. The patch in the trace is the copy that stays, and a `warn!` says so. Keeping the worktree would not help: the reaper and the startup sweep delete it.

**The reader.** `loopr logs trace [--run <process-id>] [--work <id>] [--full]`, beside `tail` and `runs`.

- Default: the newest run of this target that has a trace. One line per event: time, role, Work, attempt, turn, what happened, tokens, duration. Under each turn, its files.
- `--full` prints prompts, replies and outputs whole.
- When the output is piped, or JSON is asked for, it prints the matching lines as they are.
- A call without a reply is shown as "no reply".

**The transcripts go away.** The trace holds all that they hold. `transcript.md`, `decomposition.md`, `review.md`, their writers and `telemetry::transcript` are deleted in the commit that adds the reader. The summaries name the command instead of the file.

**The debug flag.** The level resolved from `-l` or `LOOPR_LOG_LEVEL` is passed through `ensure_daemon` into `run_active_daemon`, on the background, foreground and auto-start paths. A running daemon keeps its level.

**Secrets.** The integrator's validation commands run with the daemon's whole environment, including the API key, and their output is stored. Agent commands and reviewer checks go through `LaneRouter::spawn`, which strips such variables. `IntegratorDeps` gains `removed_env: Vec<String>`. `loopr` fills it with the names that the rule in `tools/src/env.rs` matches (it becomes public), plus the configured `llm.api-key-env`. The integrator gets no new crate dependency.

### Part 2: the reply limit

**One higher limit for all roles.** `llm.max-tokens` defaults to 20,000. It is a ceiling, not a target: the Director's replies stay short whatever it is.

- The request timeout follows from it: `60 + 20,000 / 40` = 560 seconds. The cut-off calls ran at about 82 tokens per second, so a full reply takes about 4 minutes.
- Setting only `llm.max-tokens` fails today: `LlmConfig` has no default for the other keys, and a user config with that error is skipped whole. It gets `serde(default)`.
- Values over 21,333 are refused at start, with the key and the reason: loopr does not stream replies, and a call must stay under 10 minutes. That is the limit that Anthropic's Python SDK applies to such calls.
- The connection is silent while the model writes. The HTTP client already sends a TCP keepalive every 15 seconds (the default of `reqwest`), so nothing changes there.

**A cut-off reply is its own error.** `LlmError::Truncated { text, limit, usage }` replaces `FatalReason::ContextExhausted`. Its message is one sentence, "the reply was cut off at the limit of 20000 output tokens". It never prints the text, because error messages end up in prompts, logs and records.

What each role does with it:

- **Implementer.** The complete actions at the start of the reply run, in order. Then a note goes into the next prompt: the reply was cut off at N tokens, the first M actions ran (counted from what ran, because a repeat stop or a failed correction can end the list early), the rest did not, send fewer or smaller actions. Example: a reply with two complete edits and half of a third runs the two.
  - No complete action: ask again within the turn, inside the existing `max_requeries`. The request is added to the last user message, and says to split a big file over several actions. The cut-off text is not sent back.
  - A cut-off correction of a single failed action counts as a correction that cannot be parsed, as today.
  - The tokens of such a call count toward the cost limit of the Work.
- **Reviewer and Director.** A malformed reply, in the loops that they have.
- **Decomposer.** Its one retry already repeats the error text. The text is now a readable sentence.

**What counts as a complete action.** A new function in `crates/agents/src/parse.rs`, because `parse_actions` needs the closing bracket, and would also find a smaller array inside the unfinished action.

- The first `{` of the text has to follow a `[`, whitespace aside. That `[` opens the array. Otherwise nothing runs, and the agent is asked again. So an array inside an unfinished object never runs. A reply with a `{` in the prose before the array is refused too, on purpose.
- Objects are read one by one until the text ends inside one, or the array closes. The old key `action` is renamed per object, as for a complete reply.
- If a complete object is not a valid action, or the text between two objects is not a comma, nothing runs, and the agent is asked again. A complete reply is treated the same way.
- A wrong tool input is found when the tool runs, as today. `propose_bundle`, `done` and `need_help` end the attempt, as today.
- The checks for repeated actions apply as usual.

**The next attempt starts from the failed one.** `Work` gains one field with a default, so old rows load:

```rust
pub struct UnfinishedAttempt {
    pub branch_name: String,              // holds the attempt number
    pub reason: String,
    pub changes: Option<UnfinishedChanges>,
}
pub struct UnfinishedChanges {
    pub branch_name: String,              // the attempt that made them
    pub base_commit: String,
    pub head_commit: Option<String>,      // None: that attempt put everything back to the base
}
```

- Written before the Work goes `Blocked`, in the same update, because the Director may retry at once.
- `changes` after an attempt, from the snapshots of Phase 3:
  - end equals start: it changed nothing. The `changes` from before stay, with their own branch name.
  - end differs from start: the new `changes`, base to head. If the end equals the base, the agent undid what was carried, and `head_commit` is `None`.
  - the commit failed: the `changes` from before stay, and the reason says that the last edits could not be kept.
- What gets carried, in `plan_retry` (`crates/loopr/src/daemon/context/retry.rs`): the newest Bundle or `changes`, whichever has the higher attempt number. The number is the one in `changes.branch_name`, never the one of the last failure.

| Higher number | Carried |
|---|---|
| the Bundle, with or without a commit | per the existing table in `crates/loopr/CLAUDE.md`: a rejected or empty Bundle means a clean start |
| `changes` with a head | those changes |
| `changes` without a head | nothing. The prompt says that the last attempt undid them |

- Feedback is chosen on its own: the newest Bundle's review or failed integration, if there is one, then the reason if a later attempt ended without a Bundle. A Work without any Bundle gets the reason alone.
- An attempt that starts clean after a conflict, makes one small edit and fails replaces the larger work before it. The older branch still holds that work.
- If the update of the Work fails, the edits are committed and not carried. The `attempt` line names their branch.
- `Worktree::carry` is used as it is, including `BaseRolledBack` and conflicts.
- Not stored as a Bundle: the reconcile sweep would send it to the reviewer.
- `PriorWork.bundle_id` becomes `source`, and the prompt says "Bundle X" or "the last attempt, which ended before it proposed anything". The heading "Prior Bundle Did Not Pass" becomes "Why The Last Attempt Did Not Pass".

### Implementation Plan

New code goes in new modules: `director.rs` (1,441 lines) and `context.rs` (1,317) are close to the 1,500-line limit of `otto bloat`.

#### Phase 1: The trace file and every model call
**Model:** opus
- `telemetry::trace`, the new fields of `CallContext`, one HTTP function in `AnthropicClient`, and the trace wired into all context sites: decomposer, implementer, reviewer, and both Director sites.
- The log level reaches the daemon.
- Tests in `crates/llm/tests/trace.rs` with a mock server: a good reply, a cut-off reply, a 500, a body that is not JSON and a timeout each leave a request and a reply line. A body over 100 KB comes back equal. The API key is nowhere in the file. The file mode is 0600. Two Works that run at once keep their own ids, attempt and turn on every line. A write that fails leads to a `lost` line.
- **Success criteria:**
  - `cargo test -p llm --test trace` runs at least 6 tests and passes.
  - `loopr -l debug daemon start` in a scratch repo writes debug lines to `events.log`.

#### Phase 2: What goes into and out of each stage
**Model:** opus
- The `stage` lines of the table, the `check` lines, the `Serialize` derives, `CheckOutcome` with the path of the whole output.
- The environment rule for validation commands.
- Tests: each stage leaves exactly one input and one output line per run of it, on success, on an error, on a panic for the three agent stages, and when the worktree or the checkout cannot be made. A check with more than 32,000 bytes of output names a file in the run directory. The implement input of a retry holds the review text and the carried paths. A validation command `env` does not print `ANTHROPIC_API_KEY`, and still prints `PATH`.
- **Success criteria:**
  - `cargo test -p loopr trace_stage` runs at least 5 tests and passes.
  - `cargo test -p integrator validation_env` passes.

#### Phase 3: Tools, files, and the edits of a failed attempt
**Model:** opus
- `tool`, `turn` and `attempt` lines, the file snapshots, the commit before cleanup.
- Tests, on a git worktree: a file created by `bash` is listed as created. A carried file that the agent leaves alone is not listed. A file that is changed back is listed in both turns and not in the attempt. A turn that ends in an LLM error has its `turn` line. After an LLM error, a repeat stop, `need_help` and a panic, the branch holds the edits. An attempt that committed by itself and then fails returns that commit. A `prepare-commit-msg` hook that refuses does not stop it. With a file over the limit nothing is committed and the patch is in the trace. A changed executable bit is listed. Changes out of scope are named and not committed.
- **Success criteria:**
  - `cargo test -p loopr failed_attempt` runs at least 5 tests and passes.
  - `cargo test -p agents trace_files` passes.

#### Phase 4: The reader, and no more transcripts
**Model:** sonnet
- `loopr logs trace` with `--run`, `--work` and `--full`.
- Delete `telemetry::transcript` and the three writers, their tests, and the links in the summaries.
- Update the crate `CLAUDE.md` files and `docs/telemetry-grep-cookbook.md`. In `docs/vision.md` and `crates/llm/CLAUDE.md`, remove the claim that the client streams.
- Tests: a trace with a cut-off call, a call without a reply and two Works renders as expected, `--work` filters, a missing trace is an error that names the directory, a broken line is reported and does not hide the rest.
- **Success criteria:**
  - `rg -l 'append_iteration|TranscriptIteration' crates` prints nothing.
  - A test runs the daemon against a mock HTTP server that serves the replies, because `ScriptedLlm` bypasses `AnthropicClient`. `loopr logs trace` then prints exactly the calls, tools and files that the script contains.

#### Phase 5: A cut-off reply does not end the attempt
**Model:** opus
- `LlmError::Truncated`, the new default and upper bound, the parser for complete actions, the four callers.
- Tests: a reply cut after two complete actions runs exactly two, and the next prompt holds the note. A reply with no complete action leads to one more call and no error. An array inside the unfinished action never runs. An invalid object among complete ones runs nothing. The cost limit of the Work sees the tokens. The error message does not hold the reply. The reviewer and the Director ask again. Through `Config::load`: 21,334 and 0 are refused and name the key, and a file with only `llm.max-tokens` loads.
- **Success criteria:**
  - `cargo test -p agents cut_off_reply` runs at least 6 tests and passes.
  - `rg ContextExhausted crates` prints nothing.

#### Phase 6: The next attempt starts from the failed one
**Model:** opus
- `Work.unfinished_attempt`, `plan_retry`, the prompt wording, the table in `crates/loopr/CLAUDE.md`.
- Tests, through a git worktree and a saved Work:
  - after an LLM error, attempt 2 starts with the edits of attempt 1, not committed
  - Bundle 1 with a review, attempt 2 fails: attempt 3 gets the edits of 2, the review of 1 and the reason of 2
  - an attempt without edits does not hide earlier ones
  - attempt 1 fails with edits, Bundle 2 is rejected, attempt 3 fails without edits: attempt 4 starts clean
  - attempt 2 undoes the carried edits and fails: attempt 3 starts clean
  - attempt 1 fails with edits, attempt 2 ends with `done`: the edits do not come back
  - an old `Work` row loads
- **Success criteria:**
  - `cargo test -p loopr unfinished_attempt` runs at least 7 tests and passes.
  - `otto ci` exits 0.

### After the build

Steps without code, for the session that owns this doc. They run after the implementation audit.

#### Step A: Install
Approved by author: install the new loopr from `main` after the audit (2026-12-25)
- On the author's yes: `cargo install --path crates/loopr --locked` from `main`. `loopr --version` then names the merged commit.

#### Step B: Run the comparison a third time
Approved by author: one paid `whitespace` run, driver stop at $18 of recorded cost (2026-12-25)
- On the author's yes: one paid run as in `docs/plan/2026-12-25-whitespace-comparison-run.md`, Phases 1 to 4. A fresh run directory, checksums and jail check first, then the same goal, key, scoring rules and $20 cap. The driver already uses `-l debug`.
- The result is recorded in the comparison doc, whatever it is, and says whether a reply was cut off at all. With the higher limit there may be none. Then the tests of Phase 5 are the only proof of that part.

## Acceptance Criteria

- [x] `cargo test -p llm --test trace` passes with at least 6 tests, among them a cut-off reply whose text is in the trace.
  - Observed on main: `cargo test -p llm --test trace` fails with "no test target named `trace`". Phase 1 adds the file.
  - Observed after Phase 6: 10 tests pass.
- [x] In a scratch repo, `loopr -l debug daemon start` leaves more than 0 lines with `"level":"DEBUG"` in the daemon's `events.log`.
  - Observed on main: 0 with the flag, 7 with `LOOPR_LOG_LEVEL=debug`.
  - Observed after Phase 6: 7 lines with the flag.
- [x] `loopr logs trace` lists calls, stages, tools and files of a run, and `rg -l 'append_iteration|TranscriptIteration' crates` prints nothing.
  - Observed on main: `error: unrecognized subcommand 'trace'`, exit 2. The `rg` prints 8 files.
  - Observed after Phase 6: the command works, `crates/loopr/tests/logs_trace.rs` compares its output with the script, and the `rg` prints nothing.
- [x] `cargo test -p agents cut_off_reply` passes with at least 6 tests.
  - Observed on main: runs 0 tests. `cargo test -p llm --test free free_max_tokens_maps_to_context_exhausted` passes, which pins the fatal behaviour. Phase 5 replaces it.
  - Observed after Phase 6: 16 tests pass.
- [x] `cargo test -p loopr unfinished_attempt` passes with at least 7 tests.
  - Observed on main: runs 0 tests. In run 2, `git diff --stat main loopr/wk-wk-o30nz-3` prints 0 lines, although attempt 3 made 5 edits.
  - Observed after Phase 6: 15 tests pass.
- [x] In the rerun, the trace holds a reply line for every line of `costs.jsonl`, per role, and no attempt ends because of one cut-off reply.
  - Observed on main: in run 2, 9 implementer lines in `costs.jsonl` against 6 transcript blocks, and 25 Director lines against none. All three attempts ended that way. Cannot be checked before Step B.
  - Needs the run of Step B.
  - Observed after the third run (`whitespace-run-20261225-190006`), 2026-12-25: reply lines match the ledger for every role: decomposer 1, Director 145, implementer 23, reviewer 1. Six replies were cut off and none ended an attempt.

## Resolved Decisions

- 2026-12-25 (Scott): one plan, logging built first. The input and output of each stage is part of it.
- 2026-12-25 (Claude): one limit for all roles. I first proposed a separate one for the implementer. The client takes the model per call but not the limit, so that would change the `LlmClient` trait and about 22 implementations, 18 of them test fakes, for the same effect.
- 2026-12-25 (Claude): the trace lives in the XDG run directory. Under `.loopr/` it would sit beside files that get committed.
- 2026-12-25 (Claude): the environment rule for validation rides in this doc, because this doc stores more of what those commands print. The research could not find such a rule for the reviewer's checks either. It is there: `LaneRouter::spawn` calls `scrub_command`.
- 2026-12-25 (Claude): files that a shell command reads are not listed. The command and its output are saved.
- 2026-12-25 (Claude): the commit of failed edits is in Part 1 and carrying them is in Part 2. Keeping them is a visibility goal of its own.
- 2026-12-25 (Claude): `LlmError::Truncated` stands beside `Retryable` and `Fatal`. The same call would fail again, so it is not the first. The caller can go on, so it is not the second.

- 2026-12-25 (Claude, panel): the retry compares attempt numbers and counts an undone carry as a change. The draft could bring back edits that a later attempt had removed. The Architect saw no hole here, the Staff Engineer found it, and the code confirms it.
- 2026-12-25 (Claude, panel): the worktree of a failed commit is not kept. Two sweeps would delete it. The patch in the trace is the copy.
- 2026-12-25 (Claude, panel): running the complete actions of a cut-off reply stays. The Staff Engineer called it a blocker, because an example array in prose could run. `parse_actions` already takes the first array that decodes in a complete reply, so the new rule adds no new exposure. The Architect found it safe.
- 2026-12-25 (Claude, panel): trace lines are written synchronously. The Staff Engineer wanted a blocking pool, as in `CostSink`. `events.log` is written on the same threads today, and an aborted task must not lose the line.
- 2026-12-25 (Claude, panel): not taken: the bytes of a body that breaks off mid-read (status and error are recorded), a call id shared with `costs.jsonl`, and a rollback procedure for a tool with one user.
- 2026-12-25 (Claude, audit): the implementation audit found three defects, fixed under Phase 6. `git` started with the daemon's environment, so a hook of the target could put the API key into errors, the trace, the Work and the next prompt. Now `tools::env::scrubbed` strips every subprocess, and `llm.api-key-env` is registered there whatever its name is. The files of loopr's own `taskstore sync` hook no longer count as the agent's. An undone carry stays undone when the last commit fails.
- 2026-12-25 (Claude, audit): the Codex audit of those fixes found four more defects, fixed under Phase 6: a cut-off reply that starts with an object could run a nested action, a kept head could hold committed files out of scope, the reason of an attempt that ended on cut-off replies did not name the limit, and the patch changed bytes that are not UTF-8.
- 2026-12-25 (Claude, audit): not taken: `git rev-parse` in `crates/loopr/src/target.rs` starts before a custom key name is registered. It runs no hooks, its output is only used as a path, and the config that holds the name cannot be found before the target is.

## Alternatives Considered

### Alternative 1: Only raise the limit
- **Pros:** one line.
- **Cons:** a longer reply hits the same wall, and every loss in the Problem section stays.
- **Why not chosen:** we do not know how long the three replies would have been, so no number is known to be enough.

### Alternative 2: Raise the log level and use `events.log`
- **Pros:** no new file.
- **Cons:** whole prompts and replies as span fields, repeated on every event under the span. An April session has a 4.1 GB `loopr.log`. It would depend on the level.
- **Why not chosen:** the record of a paid run must not depend on a flag.

### Alternative 3: Record calls in `MeteredLlmClient`
- **Pros:** wraps any client, so scripted tests would see it.
- **Cons:** it never sees the raw body, the status, the stop reason or the text of a cut-off reply.
- **Why not chosen:** it misses the calls that this doc is about.

### Alternative 4: Fix the transcripts
- **Pros:** the files exist, and are easy to read.
- **Cons:** three writers in three crates, each called on every way out of a function. That is how the failed calls got lost. No Director, no stages.
- **Why not chosen:** one recorder at one point cannot be forgotten on a new exit path.

### Alternative 5: Ask the model to continue its cut-off reply
- **Pros:** nothing is lost.
- **Cons:** needs the assistant's text as the start of its next reply, which newer models refuse, and joining two halves of JSON.
- **Why not chosen:** running the complete actions gets most of it with less.

## Technical Considerations

### Dependencies

None added. `telemetry` stays free of `tokio` and of anything LLM.

### Blast Radius

- This repo only. Nine crates, because the stages are spread over them. In `tools`, only the environment rule becomes public. The seams that change: `CallContext`, `LlmError`, `Work`, `PriorWork`, `CheckOutcome`, `IntegratorDeps`.
- `Work` rejects unknown fields: once a row has `unfinished_attempt`, an older loopr cannot read that target's store.
- A target whose validation command needs a token from the environment loses it. The agent and the reviewer run without it already.
- A target with its own copy of `implementer/user.pmt` keeps the old wording and an old field name, and fails to render on a retry. No such copy was found on 2026-12-25 (`implementer-sees-what-it-reads`, Blast Radius).
- Anything that reads `transcript.md` breaks. In this repo nothing does except the summaries.

### Performance

- A few MB of trace per run is expected: run 2 was 35 calls. Each request line repeats the whole prompt, which is the point.
- Snapshots hash only files that differ from the base.

### Security

- The trace holds whole prompts, replies and command output of the target repo. Mode 0600, outside the repo.
- No filter for secrets in the content. `redact_paths` removes whole lines that contain words like "secret", so it would delete code. No `sk-ant-` string was found in any saved session.

### Testing Strategy

- Mock server for calls, git repos for files, scripted models for the loops. `plan-bite` proves per phase that the tests can fail.
- The rerun is the test with a model.

### Rollout Plan

- Commit to `main`, install, rerun. No release.

## Risks and Mitigations

| Risk | Likelihood | Impact | Mitigation |
|---|---|---|---|
| A silent connection is dropped during a long reply | Med | Med | TCP keepalive every 15 seconds. The trace shows it. Streaming is parked with that trigger |
| A call that times out is tried 5 times, each billed, none in `costs.jsonl` | Low | Med | Each try is in the trace with its duration. The driver stops at $18 of recorded cost and cannot see these, so a run with timeouts can cost more than $20 |
| The model wrote later actions expecting the lost ones | Low | Med | Only a prefix runs, in order, and the note says where it stopped |
| Edits of a dead end are carried | Med | Low | The reason is in the prompt, and a Work has 3 attempts |
| The trace cannot be written | Low | Med | `warn!`, and a `lost` line with the count. The run goes on |
| A secret in command output lands in the trace | Low | High | Scrubbed environment for all commands, mode 0600, not committed |

## Open Questions

None.

## References

- `docs/plan/2026-12-25-whitespace-comparison-run.md`: both runs
- `docs/plan/2026-12-25-rejected-work-carry-and-criterion-evidence.md`: how a Bundle is carried
- `docs/plan/2026-12-24-dropped-action-arrays-and-reviewer-test-ownership.md`: where the cut-off reply was parked
- `docs/design/2026-05-09-comprehensive-telemetry.md`: the logging design
- `docs/handoff/full-visibility-and-reply-limit.md`: the code survey
