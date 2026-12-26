# Handoff: see everything loopr does, and survive a reply that is too long

Branch: main

Written 2026-12-25. HEAD is `d0d304f4`, 37 commits ahead of `origin/main`, nothing pushed, no PR. No planning doc exists yet for the work below.

## Next action

Write ONE planning doc with `/plan:create` in `docs/plan/`, covering the two parts under "What the doc must cover". Logging is built first, the reply limit second. Then `/plan:review`, then `/plan:build`.

The research is done: "Research findings" at the bottom. Draft from it.

## Read first, in this order

1. `docs/plan/2026-12-25-whitespace-comparison-run.md`: sections "Result", "Result of the second run", "Decision rules". This is the evidence.
2. `docs/plan/2026-12-25-implementer-sees-what-it-reads.md` and its `-implementation-notes.md`: the fix that landed today, and the shape of doc that works here.
3. `docs/intent.md`: what loopr is for, and "How to decide".
4. `docs/design/2026-05-09-comprehensive-telemetry.md`: the logging design as it was meant to be.
5. `docs/plan/2026-12-24-dropped-action-arrays-and-reviewer-test-ownership.md`, the parked item "Output-token truncation treated as fatal". Its trigger fired today.
6. `crates/{llm,agents,telemetry,context,loopr}/CLAUDE.md`.

## What happened today

The test: loopr gets the plan and starting code of a feature that Scott's `/plan:build` already shipped (`tatari-tv/whitespace`, gitignore support), and its branch is scored with hidden tests.

- **Run 1**, $4.77, stalled. Loopr cut each turn's tool output to 4,000 characters, so the agent re-read the same files for 60 turns and wrote nothing.
- **Fix**, planned, reviewed, built, audited, and merged to local `main`: `51e8aa80`, `3959fdd5`, `dc309c3a`, `ea36cafa`. Two settings, `agents.implementer.latest-turn-chars` and `older-turns-chars`. Old copies of changed files are found by hash.
- **Run 2**, $2.50, stalled. Every file reached the agent whole and it wrote code at once. Its replies went over 8,192 output tokens. Loopr makes that fatal, ends the attempt and starts from the base again. Three attempts, three times. 5 edits of attempt 3 were lost.
- So the first question is still open: can loopr build this plan as well as `/plan:build` did?

## What the doc must cover

### Part 1: full visibility

Scott, 2026-12-25: "are we logging the fuck out of both, what it is doing and what the back and forth with the agent is, files accessed, made, etc? do we have full telemetry/visibility into what is happening?" and "we also need to know what is passed to each stage inside of looper".

Requirements:

- Every model call saved whole, in both directions, for every role, including calls that fail or are cut off.
- The exact input and output of every handoff: goal -> decomposer -> Works | Work (brief, criteria, carried edits, rejection reason) -> implementer -> Bundle | Bundle -> checks and reviewer -> verdict | accepted Bundle -> integrator -> merge, validation, Tick | state -> Director -> action.
- Files read, changed and created, per attempt and turn, as a list that a person can read.
- What a failed attempt had changed on disk is kept.
- Debug logging that turns on when asked for.

Gaps found today:

- `loopr -l debug daemon start` drops the level. `run_active_daemon` (`crates/loopr/src/daemon.rs`) reads only `LOOPR_LOG_LEVEL`. `bin/e2e` and the comparison driver use the flag, so no recent run has debug lines. The per-tool lines exist only at debug.
- The three cut-off replies of run 2 were not saved. The transcript holds 6 of 9 implementer calls.
- The Director writes no transcript. It was the most expensive role in run 2: 25 calls, $1.59.
- The reviewer's transcript stores loopr's rendering of the verdict (`render_verification`), not the raw reply.
- Transcripts cut long prompts (`ITERATION_BYTE_CAP`, 100 KB per iteration). The implementer's model, latency and token fields are blank.
- Attempts that end in an error leave no files. Their branches equal the base.

Every production model call passes through one client, so one recorder covers all roles. The research recommends `AnthropicClient` over `MeteredLlmClient` for it, because only there the raw body, status and cut-off text exist.

### Part 2: the reply limit

- `extract_text_block` and `extract_tool_call` (`crates/llm/src/anthropic.rs`) turn `stop_reason: max_tokens` into `Fatal(ContextExhausted)`. The name misleads: the prompt was about 24,000 tokens.
- `llm.max-tokens` (8192) is a setting, but one value for every role. It also sets the request timeout (`scaled_timeout_secs`).

What was proposed to Scott:

1. The implementer gets its own, higher limit.
2. A cut-off reply does not end the attempt. The agent is told that it was cut off and asked for smaller steps.
3. Edits already made reach the next attempt. Today only a rejected Bundle is carried (`docs/plan/2026-12-25-rejected-work-carry-and-criterion-evidence.md`).

Raising the limit alone is not enough: a longer reply hits the same wall.

## What Scott has and has not approved

- Approved, in reply to "one plan, logging built first": he added the stage-handoff requirement. He has not said "build".
- **Both earlier approvals are used up** (the dotfiles commit and one paid rerun). A new paid run needs a new yes. Ask for it in the doc's ready-to-build gate.
- He wants plain words. He was confused once by a dense status and asked what the next step was.

## Probes for each claim

- Debug flag is dropped: in a scratch git repo with `integrator: {require-validation: false}` in `.loopr/config.yml`, a throwaway `XDG_DATA_HOME` and `ANTHROPIC_API_KEY=not-a-key`, run `loopr -l debug daemon start`, stop it, and count `"level":"DEBUG"` in `runs/*/events.log`. Got 0. With `LOOPR_LOG_LEVEL=debug loopr daemon start`: 7.
- Lost replies: `rg -c '^## Iteration [0-9]+ - ' <run 2>/target/.loopr/records/works/wk-o30nz/transcript.md` gives 6. `costs.jsonl` has 9 implementer lines.
- Cause of the stall: `rg ContextExhausted <run 2>/data -g events.log`.
- Nothing was built: `git -C <run 2>/target diff --stat main loopr/wk-wk-o30nz-3` prints nothing.

## Files outside the repo

- Run 1: `~/.local/share/loopr/evidence/whitespace-run-20261225-141650`
- Run 2: `~/.local/share/loopr/evidence/whitespace-run-20261225-154611`
- Answer key, jail, driver, launcher: `~/.local/share/loopr/evidence/whitespace-key/`. Checksums are in the comparison doc. `drive.sh` uses `-l debug`, so it gets no debug lines until the flag works. Changing a file there changes a checksum that the doc fixed: record it.
- Dotfiles commit `a95f5c0` (local, not pushed): `HOME/.config/loopr/loopr.yml` with the two new settings.

## How to launch another paid run, once approved

Comparison doc, Phases 1 to 4. What is not written there:

- Build the run directory under `~/.local/share/loopr/evidence/`, from `git archive 720a9c7` of `~/repos/tatari-tv/whitespace`, as one commit with a local git identity. Reuse `whitespace-base` from an earlier run directory.
- `rehearsal/check.sh` in a run directory is the jail check. Clear what it leaves (`target/target`, `data`, `cache`, `tmp`) before the launch.
- The key is `escote-anthropic-api-key`, loaded with `manifest age decrypt`, as in earlier runs. Never print it. The jail's command line holds it, so do not list processes with their arguments (`pgrep -af`, `ps`) while a run is live.
- Before the launch, commit the scoring rules. During the run, no hint, fix or restart.
- After it: `/plan:review staff-engineer` and `architect` audit the branch before the hidden results are opened.

## Traps met today

- `/plan:review` refuses a second round on the same doc unless the prompt has `OPEN: <item>` or `DISPUTE: ...` lines. The first audit of the code counts as a second round.
- `plan-gate` wants an approval line in every phase that says "on the author's yes". `plan-bite status --final` wants a commit for every heading named `Phase N`. Put steps without code (install, paid run) under their own heading, not as phases.
- `plan-gate` also wants the command of a criterion quoted in its `Observed on main:` line.
- A foreground command that sleeps for 25 seconds or more is denied. Use Monitor.
- An unquoted empty variable as the file argument of `rg` makes it wait on stdin.

## Suggested skills

`/plan:create`, `/plan:review`, `/plan:build`. `claude-api` for the output limits of the current models.

## Research findings

The code survey is done, so do not dispatch it again. The report below is the agent's, unedited. Its `file:line` references are for `d0d304f4`. I have not re-checked them: check the ones that the doc rests on.

Points to settle while writing the doc:

- **Order.** The report puts the reply limit first. The order put to Scott was logging first, so that the next paid run can show why it failed. Keep logging first.
- **Per-role limit.** I proposed one to Scott. The report shows that one higher value for all roles does the job with less code. Say so in the doc as a changed decision.
- **Its three open questions.** The doc must close them itself: where the trace lives, whether to scrub the environment of validation and check commands, and that files read by a `bash` command are not listed. Scott asked for "files accessed", so tell him about that last limit in plain words.
- **Longest section to read twice:** D, how a failed attempt's edits reach the next one.

## Brief: full run visibility, and surviving the reply limit

Read-only, HEAD d0d304f4. I read the code and queried both runs' files. I ran only `cargo test -p llm --test free --test anthropic` (34 pass). `$PLAN_STANDARDS` (taste.md) is read. Paths are under /home/saidler/repos/scottidler/loopr. In-repo precedent for the trace file is `CostSink` (crates/llm/src/metered.rs:33): append-only JSONL, best effort, attributed by the task-local `CallContext`.

### Root cause

**Visibility**
- What a call contained is written by the agents, after the call succeeds. A call that ends in `Err` leaves through `?` before the writer runs (implementer.rs:331-336, 528-533). In the whitespace run that is 9 implementer calls and 6 transcript blocks.
- Stage inputs are never written.
- Tool events exist at debug only, without content.

**Lost work.** Three independent faults line up:
1. The cut-off reply becomes `Fatal` and its text is dropped (anthropic.rs:758-774, 817-838).
2. The implementer passes that error up instead of re-prompting.
3. The daemon removes the worktree with nothing committed (daemon/context.rs:860-899). All three `loopr/wk-wk-o30nz-*` branches equal `main`.

**The framing needs three corrections**
- `MeteredLlmClient` does see every call, but it is not the best recording point (see A).
- Per-role max-tokens is not needed. One higher value does it (see E).
- No SSE streaming exists, although docs/vision.md:44 and crates/llm/CLAUDE.md say it does. client.rs:1 says "non-streaming".

### A. Model calls

**One path in production.** daemon.rs:622-638 builds the only `AnthropicClient` and wraps it in `MeteredLlmClient`. No production call bypasses it. Call sites:
- decomposer: decompose.rs, `try_llm_once`
- implementer: implementer.rs:331 and :528
- reviewer: reviewer.rs:654
- director: director.rs:996

**`CallContext` is set for all four roles** (handler.rs:361 and :1263, startup.rs:525, context.rs:759 and :1068). It holds only plan_id, work_id and role (call.rs:28). Attempt, bundle and iteration are missing.

**What Metered can and cannot see**

| Sees | Does not see |
|---|---|
| system, messages, requested model, parsed reply, usage, typed error | HTTP status, stop_reason, request id, max_tokens, thinking blocks, raw body, latency (it does not time calls) |

- `Retryable` errors produce no costs.jsonl line, because `billed_usage` is `None` for them (error.rs:75).
- costs.jsonl also omits cache tokens (metered.rs:98-109).

**The partial text is available.** `body_bytes` holds the whole response (anthropic.rs:420, 473). `extract_text_block` and `extract_tool_call` return before they read `content`. The body is also lost for `SchemaValidation` and `MalformedBody`.

**Recommendation: record in `AnthropicClient`.**
- `send_request` and `send_free_request` duplicate the HTTP part. Merge it into one function that writes a line before the send and a line after it. A hung or aborted call then still shows its request.
- Each `with_llm_retry` attempt gets its own line.
- The API key is only in `default_headers`, never in the body.
- Limit: `ScriptedLlm` tests bypass this point. Cover it with wiremock, as `crates/llm/tests` already does.

**Transcript writers.** Their prompt and response parts become redundant. "Parsed actions" and "dispatcher outcomes" do not, until tool events exist. After that, delete all three writers in one commit, since the repo rule is no coexistence.

### B. Stages

| Handoff | Function | Input -> output | Persisted today | Lost | Record at |
|---|---|---|---|---|---|
| Goal -> Works | `decomposer::decompose` | `Plan`, target, config -> `Vec<Work>` | Plan and Works | the error and rejected Works, except in the capped transcript | handler.rs:366, both arms |
| Work -> Bundle | `run_implementer`, context.rs:769 | `Work`, `Worktree`, `StateSummary` -> `Bundle` or `ImplementerError` | Work, Bundle | `StateSummary`, base sha, everything about a failed attempt | context.rs around :769 |
| Retry | `retry_plan` and `carry_prior_work`, retry.rs:175, :215 | newest Bundle, Reviews, CheckRuns -> `StateSummary` | one info line, "newest Bundle selected" | the feedback text and the carry outcome as the agent saw them | same record as the row above |
| Bundle -> Review | `run_reviewer`, context.rs:1073 | `Bundle`, `Work`, deps -> `Verdict` | Review, CheckRuns | the raw reply. The transcript holds `render_verification`, and is written only on success | context.rs:1073 |
| Bundle -> Tick | `integrate`, integration.rs:83 | `[Bundle]`, `Plan` -> `Tick` or `IntegrationError` | Tick, CheckRuns (64 KiB excerpt, validation.rs:36), failure_reason (2,000 bytes, retry.rs:24) | full validation output, retryable attempts | integration.rs:83, inside the loop |
| State -> action | `DirectorSession::run_once`, director.rs:979-1062 | `DirectorState` -> `Vec<DirectorAction>` | nothing but logs | all of it | after the parse loop |

**Serialize**
- Yes: Plan, Work, Bundle, Review, CheckRun, Tick, Verdict, Message, AgentAction.
- No: `StateSummary`, `PriorWork`, `PriorWorkState`, `DirectorState`, `WorkLine`, `BundleLine` (all context/src/lib.rs:99-200), `DirectorAction` (director.rs:64), `CarryOutcome`, `RetryPlan`, `Worktree`.
- No, and they hold sources: every error enum. Record those as text.

`taskstore/*.jsonl` appends each version of a record (11 lines for 2 Works), so FSM history is already on disk.

### C. Tools

- **`dispatch_observed` (implementer.rs:676) is the one place** that knows action, whole input, result and worktree. It needs the iteration passed in, and a timer.
- **Exit code and duration:** only `bash` returns them (builtin/bash.rs:28). Other tools return paths and sizes.
- **Lane:** not in any output, only on the debug span. I would leave it there, since your goal does not need it.
- **Long output:** each `bash` stream is cut at 32,000 bytes. The whole text goes to a file named in `persisted_output_path` (spawn.rs:205-225). The record must keep that path.
- **Log levels:** success is debug only (`tool: ok`), with sizes and no content. Failures reach the default level through `err` spans.

**Files**
- **Read:** paths of `read` calls, plus `grep` and `glob` results. Files read by a `bash` command cannot be listed without tracing syscalls. The doc should say so.
- **Changed, created, deleted:** use git, not tool calls, because `bash` also changes files.
  - Per turn: `git_status_porcelain` (dispatch.rs), or a comparison built from it.
  - Per attempt: `git diff --name-status <base>` plus untracked files.
- `ScopeSnapshot` is not enough. It covers in-scope files only and returns a bool.
- Git does not show ignored files.

### D. Failed attempts

**What happens today**
- Every `Err` or panic sets the Work to Blocked, then context.rs:894-899 calls `worktree.cleanup()` under the default policy. That is `git worktree remove --force`. The branch stays.
- `commit_partial_for_inspection` (dispatch.rs:345) runs only for a `need_help` action. Nobody reads that commit, because a retry looks only at Bundles.
- `work.override` aborts the task (handler.rs:964). `Drop` then removes the worktree, and no code after the await runs.

**How the carry works.** `newest()` picks the Bundle of the highest attempt (retry.rs:144). `Worktree::carry(base, head)` squash-merges base..head as uncommitted changes (carry.rs:67).

**What an attempt without a Bundle needs**
1. In the daemon, before cleanup on every non-Ok arm, commit the in-scope changes. This replaces the call inside `NeedHelp`, so there is one site.
2. Remember base, head, branch and reason. I recommend one `#[serde(default)]` field on `Work`, such as `unfinished_attempt`.
   - Not a Bundle: the reconcile sweep would send it to the reviewer, and the "No empty Bundle" rule exists for this reason.
   - Not a derived merge-base: that loses the `BaseRolledBack` protection.
3. In `plan_retry`, the higher attempt number wins the carry. The feedback must keep the newest Bundle's review **and** add why the later attempt ended. Otherwise a failed attempt 2 hides the review of attempt 1.
4. `PriorWork.bundle_id` and context/prompts/agents/implementer/user.pmt:31-46 say "Bundle". They need neutral wording.

**Traps**
- The target's pre-commit hook can refuse a half-done state, so use `--no-verify`.
- If the commit fails, keep the worktree instead of removing it.
- Out-of-scope changes are not committed. Name them in the trace and the prompt.

### E. The reply limit

**Facts**
- One value, `llm.max-tokens`, default 8192 (llm/config.rs:51). My user config does not set it.
- The model reaches the client as a per-call argument (`deps.config.model`). A per-role token limit would change the trait and about 22 implementations, 18 of them test fakes.
- The request timeout is `60 + max_tokens/40` seconds, fixed in the reqwest client (anthropic.rs:50, :121).

**What the models allow** (current Anthropic docs, fetched today; no claude-api skill found here)
- Sonnet 4.6 and Opus 4.7 allow 128K output on the synchronous API.
- I found no documented hard token limit for non-streaming. The docs warn about requests over 10 minutes, because networks drop idle connections.
- The Python SDK refuses non-streaming above 10 minutes at 128,000 tokens per hour, which is 21,333 tokens.

**Recommendation: default 20,000 for all roles, no streaming, no per-role setting.**
- It is only a ceiling. Director replies were 32-72 tokens.
- The timeout becomes 560 s. The failing calls ran at about 82 tokens/s, so a full reply takes about 4 minutes.
- The decomposer used 5,293 of its 8,192, so it gains room too.
- Reject values over 21,333 at config load, with a message naming streaming.

**The cut-off reply itself.** Keep it an `Err`, but rename it to something true (`OutputTruncated`) and let it carry the partial text. That leaves the trait and most fakes alone.
- **Implementer:** run the complete actions at the start of the first array, then add a note with the token limit, how many actions ran, and that the rest did not.
  - No complete action: re-prompt inside the existing parse-retry loop, asking for fewer or smaller actions.
  - The error path must add the usage to `work_cost_micros`, or the per-Work cap misses these calls.
- **Is running the prefix safe? Yes, with conditions.** Actions already run in order, and the model wrote them without seeing results.
  - Each object must parse whole.
  - Only the first array counts.
  - Repeat checks still apply.
  - It needs a new function in parse.rs, because `extract_array_substring_from` needs a closing bracket.
- **Reviewer and Director:** treat it as a malformed reply in their existing loops. Today the reviewer blocks the Work and the Director restarts.
- **Decomposer:** its one retry already re-prompts with the error text. Give it a readable sentence.

### F. Storage and secrets

| | whitespace run | python-api run |
|---|---|---|
| calls | 35 | 77 |
| events.log | 282 KB | 100 KB |
| transcripts | 383 KB | 1.35 MB in 3 files |
| all of `.loopr/` | not summed | 2.1 MB |

- **Locations:** logs are in `$XDG_DATA_HOME/loopr/sessions/<sid>/targets/<slug>/runs/<pid>/`. Records are in `<target>/.loopr/`.
- **Expected trace size:** a few MB per run. This is my estimate from 678,890 uncached input tokens over both runs.
- **Nothing is rotated or removed.** I found no such code. `sessions/` is 5.9 GB, of which one April session is 5.6 GB (a 4.1 GB loopr.log).
- **Secrets:**
  - No `sk-ant-` string in either run or in any session.
  - Agent commands get a scrubbed environment (tools/src/env.rs).
  - **Integrator validation does not** (validation.rs, `run_one`). Its output goes into CheckRuns, which sit in the taskstore that gets committed. I found no scrub in the reviewer's check code either.
  - File modes are 664.
- **`redact_paths`** (render.rs:127) replaces any line containing a deny pattern (`.env`, `.key`, `.pem`, `credentials`, `secret`, daemon.rs:761). It matches path words, not secret values. Only the reviewer's evidence log uses it (reviewer.rs:888). Do not apply it to the trace: it would delete code lines that mention "secret". Create the trace with mode 0600.

### G. Tests that pin today's behaviour

- **Truncation:** llm/tests/free.rs:159, llm/tests/anthropic.rs:248, metered.rs `error_path_records_billed_usage`
- **8192 default:** llm/src/config/tests.rs:9. `scaled_timeout_grows_with_max_tokens` passes explicit values and should survive
- **Transcripts:** seven `transcript_written_*` tests plus :455 in decompose/tests.rs, agents/src/reviewer/tests.rs:387, telemetry/src/transcript/tests.rs. The summary links in loopr/src/summary/work.rs:58 and bundle.rs:67 also change
- **Partial commit:** agents/src/dispatch/tests.rs:416 and :442, agents/src/implementer/tests.rs:374
- **Retry:** loopr/src/daemon/context/retry/tests.rs, tests/failure_paths.rs, context/src/implementer/tests.rs:489 and :583
- **"Debug only" note** in docs/telemetry-grep-cookbook.md

### Recommended design: four mechanisms

1. **One `trace.jsonl` per process,** in the run directory, always on whatever the log level, never cut. Line kinds: `call`, `stage`, `tool`, `attempt`. The writer lives in `telemetry`. Every line carries plan, work, attempt, bundle, role and iteration, so the task-local context grows and probably moves there.
2. **A cut-off reply that is handled,** with the ceiling at 20,000.
3. **An unfinished attempt that is committed and carried.**
4. **A reader:** `loopr logs trace [--work <id>]`, beside the existing `Tail` and `Runs`. It replaces transcript.md.

### Draft phases

Reply limit first: it is the smallest part, and it is what stalled the run.

1. **(opus) Cut-off reply.** Rename the error, carry the text, prefix parser, the four callers, default 20,000, config bound.
   - A scripted reply cut after two whole actions runs exactly those two, and the attempt goes on.
   - A cut reply with no whole action causes one more call and no `Err`.
2. **(opus) Carry an unfinished attempt.** Commit before cleanup, `Work` field, `plan_retry`, prompt wording.
   - After an LLM error, attempt 2 starts with attempt 1's edits uncommitted.
   - The review of an earlier Bundle is still in its prompt.
3. **(sonnet) Trace writer and calls.** Merge the HTTP path, write request and reply lines, mode 0600. Also make `-l` reach the daemon.
   - wiremock: a cut-off, a 500 and a timeout each leave a request line and an outcome line, with a body over 100 KB intact.
4. **(opus) Stages, tools and attempts.** Serialize derives, the six points in B, `dispatch_observed`, file lists.
   - A failed attempt has an `attempt` line with its read, changed, created and deleted files and its patch.
5. **(sonnet) Reader, and delete the transcript writers.** Update the crate CLAUDE.md files, vision.md and the cookbook.

**Operator step, not a phase:** the paid whitespace rerun.

### Acceptance commands, with today's output

`T` = whitespace-run-20261225-154611/target. `RUN` = the run directory under `data/loopr/sessions/...`. The first five were observed on that run.

| Command | Today | Wanted on a rerun |
|---|---|---|
| `ls $RUN/trace.jsonl` | no trace file of any name exists | exists |
| `jq -s 'map(select(.role=="implementer"))\|length' $T/.loopr/costs.jsonl` against `grep -c 'Iteration [0-9]* - ' $T/.loopr/records/works/wk-o30nz/transcript.md` | `9` against `6` | as many billed `call` replies as cost lines, per role |
| `grep -c 'truncated: ' <that transcript>` | `3` | the reader prints none |
| `git -C $T diff --stat main loopr/wk-wk-o30nz-3 \| wc -l` | `0` | above 0 for an attempt that edited |
| `ls $T/.loopr/records` | `plans works`, nothing for the Director | the trace holds Director calls |
| `cargo test -p llm --test free free_max_tokens_maps_to_context_exhausted` | passes | replaced by a test that asserts the partial text |

### Open risks

- **Not verified:** how a 20,000-token non-streaming call behaves on the network. The longest seen was about 100 s. A timeout counts as `Retryable`, so up to 5 tries can be billed, and none would show in costs.jsonl.
- **Not verified:** how long the three lost replies would have been. Their text is gone, so 20,000 may still be short. The prefix rule is what covers that.
- **Carrying bad work:** an attempt that ended in a repeat loop is carried too. That follows from your goal, but it can carry a dead end. The cap of 3 attempts bounds it.
- **Aborted attempts** (`work.override`) and a killed daemon still lose uncommitted edits.
- **Branches of failed attempts are never deleted,** because the reaper walks worktrees, not branches. They will now hold real commits.
- **`Work` has `deny_unknown_fields`:** an older loopr cannot read rows that have the new field.

### Open questions for the author

1. Where should the trace live? I recommend the XDG run directory. The cost: archiving `.loopr/` alone, as the python-api evidence did, would miss it.
2. Should scrubbing the environment of validation and check commands ride in this doc? I recommend yes, because their output is stored in full.
3. Is "files read by a `bash` command are not listed" acceptable? The command and its output are recorded.
