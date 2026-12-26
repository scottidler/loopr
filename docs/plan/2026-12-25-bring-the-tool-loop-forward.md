# Planning Doc: Bring the March tool loop into v5

**Author:** Scott A. Idler (drafted with Claude)
**Date:** 2026-12-25
**Status:** Implemented
**Review Passes Completed:** 5/5 (+ two panel rounds, all findings dispositioned)
**Crates touched:** llm, tools, agents, context, telemetry, loopr

## Summary

v3 and v4 had a proper tool loop: the model asks for a tool, stops, gets the result, and goes on in the same conversation. v5's implementer (the part that writes the code) never got it. This doc ports that loop from v4, keeps v5's sandbox, evidence and review, and deletes the typed-command loop that failed three `whitespace` runs.

## Problem Statement

### Background

- v1 had a builder loop with native tool calling (`v1:src/loops/ralph.rs`).
- v3 and v4 had the full version: `v4:docs/design/2026-03-04-native-tool-use.md` and `v4:src/tools/agentic_loop.rs`. Chat used it, and v4's Director.
- The March plan's last step was to move the implementer over. That was not done.
- `docs/design/2026-04-21-implementer.md` then ported v4's old implementer into v5. It does not mention the March design.
- Since then, v5's `AnthropicClient` answers `ToolUse` and `ToolResult` blocks with `NotImplemented`.

### Problem

Three paid runs of one plan (`docs/plan/2026-12-25-whitespace-comparison-run.md`) merged nothing:

- **Run 1:** tool output was cut to 4,000 characters between turns. The main file has 11,435.
- **Run 2:** a reply over 8,192 tokens ended the attempt and lost its edits.
- **Run 3:** the model typed hundreds of commands without waiting for a result. Five cut-off replies held 960 actions, and loopr ran 7.

One cause: the model is given no tools, and every turn is a new conversation. All 24 implementer requests of run 3 lack a `tools` field.

Run 3 was also stopped by a wrong price. loopr's price table has Opus at three times the list price. The run stopped at $18.06 on the ledger, which is $8.79 at list price.

### Goals

- The implementer works through the API's tool calling, in one conversation per attempt.
- Every rule that v5 enforces still holds: scope, lanes, denylist, recorded runs, evidence on accept, cost caps, trace, retry carry.
- One `whitespace` run that gets to the end.

### Non-Goals

Excluded:

- Starting Claude Code from loopr. The March design rejected it, because loopr needs control over each tool.
- Moving the reviewer, decomposer or Director to the loop. Each makes one judgment per call.

Parked until the run after this build is scored:

- The final audit, planning docs as input, and proof that tests can fail.

## Proposed Solution

### Overview

```text
one attempt = one conversation
  user:      brief, criteria, scope, feedback, carried work
  assistant: asks for tools, stops
  user:      the results
  ... repeat: one reply plus its results is a round ...
  assistant: propose_bundle | done | need_help
```

A retry starts a new conversation with the last attempt's edits in place, as today.

### The model client (`llm`)

- New method on `LlmClient`: `converse(system, messages, tools, model) -> (Turn, Usage)`.
- `Turn` holds the content blocks in order and the stop reason: `ToolUse`, `EndTurn`, `MaxTokens`, `ContextFull` (`model_context_window_exceeded`) or `Refusal`. The loop treats `ContextFull` as a cut-off reply, as the API docs advise, and summarizes before the next call. An unknown reason counts as `EndTurn`, with a `warn!`.
- The default implementation returns a fatal "not supported" error, so the test fakes of the other roles do not change. `AnthropicClient`, `MeteredLlmClient`, the `Arc` forward and `ScriptedLlm` override it.
- `ToolResult` gets `is_error`. `FatalReason::NotImplemented` goes away.
- A block type that the client does not know is kept and sent back unchanged.
- Tool input that is not a JSON object: the block goes back to the API with `{}` as its input, because the API wants an object. The tool never runs. The raw text stays in the trace, and its first 500 characters in the error result.
- `converse` does not turn a cut-off reply into an error. The loop has to see the finished blocks.
- `tool_choice` is not sent, so the model decides.

**Streaming, for all calls**

- `exchange` sends `"stream": true` and assembles the events into the JSON body of a normal reply. The code that reads replies stays as it is, and so do the trace's reply lines.
- A reply that is plain JSON, such as an API error, is read as today. The fake servers in the tests answer that way.
- Reading uses `Response::chunk()`. It needs no new `reqwest` feature.
- Bytes are collected until a line is complete, and only then decoded.
- `message_start` holds the input tokens, `message_delta` the final output tokens. Its counts are cumulative: they replace earlier ones and are not added.
- An `error` event maps like its HTTP status: `overloaded_error` to `Overloaded`, `rate_limit_error` to `RateLimited`, `api_error` and `timeout_error` to `ServerError`, `invalid_request_error`, authentication and permission errors to their fatal kinds. An unknown type is retryable.
- A stream that ends without `message_stop` is a retryable error, also when the connection closed cleanly. Its trace line holds what had arrived.

**Time limits**

- `ClientBuilder::read_timeout` limits the silence, before the first byte and between two chunks. Tested against a local server: it ends both, and leaves a slow live stream alone.
- It keeps the value of today's formula, `scaled_timeout_secs(max_tokens)`. The API can hold back a long tool input until it is complete. Whether it sends pings meanwhile is not documented, so a short limit could end a good call.
- The whole call may take twice that. Pings reset the first limit, and a call has to end at some point.

**Reply size**

- `MAX_REPLY_TOKENS` was 21,333 because replies were not streamed. It rises to 64,000, the lowest maximum of the models in the tiers (Haiku 4.5; Sonnet 4.6 and Opus 4.7 allow 128,000).
- The default of `llm.max-tokens` stays at 20,000, see "Starting values".

**Prompt cache**

- Two markers: on the system prompt, and on the last block of the last message.
- The first covers the tools too, because the API puts them before the system prompt.
- The second makes every round read the earlier ones at a tenth of the price. Without it, every round pays full price for the whole conversation.
- One marker on the messages is enough. The API looks back 20 positions, and a row of tool requests or results counts as one.

### The tools

- **Work tools, already in v5:** `read`, `write`, `edit`, `bash`, `grep`, `glob`.
- **Ported from v4 as tools of v5's `Tool` trait:**
  - `list(path)`: the entries of one folder, folders with a `/`.
  - `tree(path, depth = 3)`: the same as a tree.
  - `find(pattern, path, type)`: files or folders by name, at any depth.
  - All three read `git ls-files -co --exclude-standard -z` through the Local lane, so ignored files and `.git` never show up. They drop `.loopr` and files that are gone from the disk. Paths go through `resolve`.
  - The Local lane cuts output at 32,000 bytes. When it did, the tool reads the whole list from the file that the lane saved. A `git` that failed is an error, never a short list.
  - At most 1,000 entries, with a count of the rest.
- **Long output keeps its end.** `truncate_inline` in `tools/src/spawn.rs` keeps the first 32,000 bytes of a command's output, so a long `cargo test` loses the failures at its end. It will keep the first and the last half, with the marker between them. The run evidence for the reviewer gets the true end that way too.
- **Ending tools:** `propose_bundle`, `done`, `need_help`. `commit_changes` is a tool too, but does not end the attempt. Today all four are typed actions. `dispatch.rs` keeps the code behind them, and `AgentAction` stays the type between the loop and it.
- **Not ported:**
  - `fetch`, `search`: a builder could read a published solution, and web text is untrusted.
  - `slash`, `plan`, `delegate`: made for chat.
  - `todo`: the v4 tool keeps no list.

**What the model sees of a result**

- Plain text, as in v4, not v5's JSON. `read` gives its content, and when it is not the whole file a last line: `lines 1-500 of 700, go on with offset 500`. `edit` and `write` say what they did. `grep` gives its matches, `bash` its combined output and exit code, plus a line on a timeout or a cut.
- Reason: `bash` returns its output twice, as `stdout` and as `combined_output`. In run 3 that was 62,871 characters where 29,571 would do, and a conversation sends them again every round.
- Paths that a commit or a Bundle left out as out of scope are named in the result of that tool (`format_dropped_note`, as today).
- The trace, `RunLog` and `AttemptFiles` keep the JSON.

**Who describes the tools**

- `agents` turns `tools::ToolSchema` into `llm::ToolSchema` and adds the schemas of the four action tools. 13 tools in all.

### The loop (`agents`)

- **Order:** the tools of one reply run one at a time. Nothing runs after an ending tool that succeeded.
- **No ending on a failure that the model has not seen:** `commit_changes`, `propose_bundle` and `done` are refused when an earlier tool of the same reply failed. Else a failed `edit` could be followed by a green test of the old code and a Bundle. `need_help` always works.
- **Every request gets a result**, whatever the stop reason was. The API rejects a conversation where one is missing. The results come first in the user message, and any text after them.
- **Failure:** a tool that fails, an unknown tool, and input that is not valid JSON or does not fit all come back as a result with `is_error`. The separate correction request goes away. So a refused `propose_bundle` or `done` tells the model why, and the attempt goes on.
- **Cut-off reply:** finished requests run. If the last block is a tool request, it is dropped, because its input can be incomplete and still parse. The next user message names the dropped tool and the limit, and asks for smaller steps. The fourth cut-off reply in a row ends the attempt, and the reason names the limit.
- **Nothing left of a reply** (it was empty, or only the dropped request): no assistant message is added. The text goes to the end of the last user message.
- **Rounds where every tool failed:** after three in a row, the model is told to change its approach. The fifth in a row ends the attempt, and the reason names the last error. Five is today's `max-parse-failures`. A command that ran and exited with an error, such as a red test, is not a failed tool, and a round without tools does not count. The Lifeguard still ends the attempt at the third identical action in a row.
- **Stop without an ending tool:** one reminder. After a second stop in a row, force-propose as today.
- **Refusal:** ends the attempt with that reason.
- **Result size:** at most `max-result-chars` for one result, default 50,000, and `max-round-chars` for all results of a round, default 100,000 (today's `latest-turn-chars`). `fair_shares` in `context` splits the second one, as today. The start and the end stay, with a marker that says what is missing and how to read it. That code exists in `context/src/implementer/history.rs`.
- **`max-iterations`** counts rounds. The default goes from 20 to 100. Run 3 used all 20 in attempt 1. When 10 rounds are left, a line at the end of the last result says so. At the end, force-propose as today.
- **Force-propose** takes the reason as an argument, because "iteration cap reached" is no longer the only one. The claim, the commit message, the reviewer's prompt and `summary/bundle.rs` follow.
- **Force-propose checks the scope** of what the agent committed itself, as `propose_bundle` does, and ends the attempt without a Bundle when it fails. Today it does not check. In both, a `git diff` that fails is an error and no longer an empty list.
- **Cost:** `Spend` counts every call, summaries too. The Work's cap is checked after each.
- **Unchanged:** `dispatch_observed`, `RunLog`, `ScopeSnapshot`, `AttemptFiles`, the Lifeguard's repeat check, `finish_attempt`, `with_llm_retry`.

**Long conversations**

- Trigger: the last reply reports more than `compact-at-tokens` of input. That is the sum of uncached tokens, cache writes and cache reads. `Spend.input_tokens` holds only the first. Default 150,000 (v4's value). A reply that ended with `ContextFull` triggers it too.
- The implementer's model summarizes the older messages, in one `complete_free` call: v4's summary prompt as the system prompt, the messages as text, no tools. The newest 6 or more stay, cut so that they start with an assistant message. A request is never separated from its result.
- The first user message always stays whole, and the summary becomes a block of its own in it. The conversation remembers which one. The next summary gets the old one to read, and replaces it.
- If the summary fails, old results over 200 characters are replaced by "removed, read it again if needed". A summary that was cut off is used as it is. Reaching the cost cap is not a failed summary: it ends the attempt.
- Nothing happens while fewer than 6 messages are older than the ones that stay, and after a failed summary not before 6 more have come in. Else one huge round, or a model that is down, would mean a paid summary on every call.
- The models have room for 1M tokens, so this is about cost, not about a limit.

**Starting values**

All are config keys. Measured on 2026-12-25 on 8 of the author's repos (loopr, eratosthenes, manifest, whitespace, bump, clyde, marquee, second-brain; 3,607 reads of up to 500 lines) and on run 3 (41 tool results, 23 turns):

- `max-result-chars` 50,000. A default `read` is 500 lines. In Rust the largest is 33,833 characters. In docs, YAML and scripts, 16.8% are over v4's 32,768, and 4.1% over 50,000. Planning docs have long lines, and the agent has to read them whole.
- For `bash` and `grep` the lanes' 32,000 bytes apply first, start and end. `read` does not go through a lane.
- `max-round-chars` 100,000. The largest turn of run 3 returned 46,356, the average one 8,195.
- `compact-at-tokens` 150,000. Computed for 100 rounds at Sonnet's list price: $5.89 at 100,000, $6.28 at 150,000, $6.88 at 200,000, $8.25 at 300,000. Assumed: 3,000 new tokens and 1,000 output tokens per round, 30,000 left after a summary, no cache miss. A summary at 100,000 saves little and comes after 23 rounds, at 150,000 after 40. How much a summary hurts the work is not measured. The run of Step B is the first data.
- `max-iterations` 100. Run 3 used 20 without finishing the first Work. The March design names about 100 for Claude Code.
- `llm.max-tokens` 20,000, as today. The longest reply of run 3 that was not cut had 16,303 tokens, and it was typed-out commands without results, which the new loop ends. A higher value means longer waits: with 5 tries, one call can take 93 minutes at 20,000 and 143 at 32,000.
- Sizes count characters of output. The markers come on top.

**Old file text**

- Today a `read` whose file has changed is hidden from the next prompt. In a conversation it stays, followed by the edit that changed it.
- `edit` fails when its old text no longer matches. `write` does not check, so the prompt keeps the rule: after a formatter or another command changed a file, read it again before you `write` it.

### v4 bugs that do not come along

The first four were reproduced on `v4` with a failing test each, 2026-12-25. The other three come from reading the code.

- After a cut-off reply, a tool request is left without a result: `t1 has no tool_result`.
- Text is cut by byte: `end byte index 32768 is not a char boundary; it is inside 'é'`.
- Each network chunk is decoded alone: `café` arrives as `caf` plus two replacement characters.
- Tool input that is not valid JSON becomes `{}` without a word: `ToolUse { name: "write", input: Object {} }`.
- A stream that breaks off early counts as a finished reply.
- Tools run side by side, so two edits can collide.
- Old results are shortened on every turn, which breaks the prompt cache every time.

### Trace

- A conversation is resent on every call. Written in full each time, the file would grow with the square of the rounds.
- So the request line of `converse` holds only the messages that are new, and `messages_from`, the position of the first. `CallContext` keeps a hash per message of the last call, shared by its clones and new for each attempt. The first difference decides. The hashes are taken before the cache marker is added, because the marker moves. After a summary, the line holds all messages from the first one. The line of a repeated call holds none.
- To put a conversation together: for each line, keep the messages before `messages_from`, drop the rest, add the line's own.
- When a line could not be written, the next one holds the whole conversation. `Trace::record` returns whether it was written.
- The summary call goes through `complete_free`, so it does not touch the hashes, and its line has no `messages_from`.
- `loopr logs trace --full` shows the new messages of each call, so its output reads as the conversation.
- `tool`, `turn` and `attempt` lines stay. A `turn` is one round.

### What gets deleted

- `agents`: `parse_actions`, `parse_one`, `parse_cut_off_actions` and what only they use, `implementer/turns.rs` (after `resolve_in` moves to `attempt`), the correction requests and `format_drop_note` in `implementer.rs`, the Lifeguard's parse counter for the implementer. The Director still parses JSON, so `DropReport`, `Parsed` and its half of the Lifeguard stay.
- `context`: `implementer/history.rs` (Phase 5 has moved the cut with its marker to `cut.rs`), `partials/tools-list.pmt`, the history, tool and iteration arguments of `build_for_implementer`.
- The JSON protocol, the turn rules and the "Prior Iterations" sections in the implementer's prompt. The parts on the Brief, evidence, carried work, scope and untrusted input stay word for word, apart from naming tools instead of actions.
- Config keys of the implementer: `max-requeries`, `max-parse-failures`, `latest-turn-chars`, `older-turns-chars`. `deny_unknown_fields` refuses a config that still has one, and names the key.
- The implementer's prompt files get new names: `system.pmt` becomes `rules.pmt`, `user.pmt` becomes `work.pmt`. `loopr init` copies prompts into the target and that copy wins, so an old one would still ask for JSON. When an old file is there, the daemon warns at start that it is no longer read.

### Two fixes that run 3 needs

Added by Claude, not asked for. Run 3 stopped on cost, and these two are why. They are Phase 2 alone, so they can be cut without touching the rest.

- **Prices:** `telemetry/src/digest/cost.rs` has Opus 4.7 at $15 / $75 per million tokens. The [price list](https://platform.claude.com/docs/en/about-claude/pricing) says $5 / $25, with $6.25 for cache writes and $0.50 for cache reads. Haiku 4.5 is wrong too: $0.80 / $4 instead of $1 / $5, $1.25 and $0.10. Sonnet 4.6 is right.
- **Director:** at list price it was $4.44 of run 3's $8.79. It made 145 calls, and 139 of them showed it exactly the state of the call before. The call is skipped when all of these hold:
  - the last call was answered with exactly one action, `done`
  - something is running that the Director cannot speed up: a Work is `InProgress` or `InReview`, or a Bundle is `Proposed`, `Triaged`, `Accepted` or `Integrating`
  - no Bundle is `Reviewed`, and no Work is `Blocked` or `Ready`
  - no operator note is unread
  - the rendered state, mode included, is the same as at the last call
  - fewer than 18 calls in a row were skipped. With 15 seconds between passes that is 285 seconds, inside the 5 minutes that the prompt cache lives
- A skipped call counts as the answer `done`. So reconcile, the stall counters, the status snapshot and the limits on passes and time run as before. The conversation history gets no entry.
- What must not be hidden: an order that has no effect is never followed by a skip, so the pattern tracker still sees it repeated. A Plan with only `Pending` Works is asked on every pass, as today.
- Replayed on run 3's trace, that rule makes 12 calls instead of 145.

### Implementation Plan

#### Phase 1: Clean up the docs
**Model:** sonnet
- Comparison doc, new section "Result of the third run": `whitespace-run-20261225-190006`, loopr `v0.7.24-146-ge440b77f`, ended by the cost cap after 2,375 seconds at $18.06, which is $8.79 at list price. On the ledger: Director $13.33, implementer $4.06, reviewer $0.58, decomposer $0.10. One rejected attempt of the first Work, nothing merged. No tool call fetched or read the solution. Row 2: inconclusive. The audit, the hidden tests and the deliberate breaks were not run.
- Visibility plan: tick the last criterion. Reply lines match the ledger for every role: decomposer 1, Director 145, implementer 23, reviewer 1. Six replies were cut off and none ended an attempt.
- `intent.md`: remove the "Speculative features" non-goal and question 5 of "How to decide". "Each agent turn starts from a fresh context" becomes "Each attempt".
- `roadmap.md`: line 3 loses the clause about what motivates a stage. "Beyond First Gate (earned features)" loses the bracket and the "Earn each" sentence. The list stays.
- `vision.md`: the "Earn it when" sentences, "earned later" for per-role caps, and "earn each addition" go.
- Mark the April implementer design as superseded by this doc.
- Delete `docs/plan/2026-12-25-claude-code-as-implementer.md`, the dropped draft.
- **Success criteria:** `rg -in 'earned|earn it|earn each|a failing run' docs/intent.md docs/roadmap.md docs/vision.md` prints nothing. It prints 12 lines on main.

#### Phase 2: Prices and the Director's calls
**Model:** opus
- As in "Two fixes that run 3 needs". `director.rs` has 1,445 lines and CI refuses 1,500, so the check gets its own file.
- **Success criteria:**
  - Tests price 1M input plus 1M output tokens at $30 on `claude-opus-4-7` and $6 on Haiku 4.5.
  - 100 passes with one Work `InProgress` make 6 calls.
  - An `override_work` without effect, repeated, still ends in `Conservative` mode. A Plan with only `Pending` Works makes a call on every pass. `restart.rs` passes unchanged.
  - A Blocked Work that the Director answers with `done` still ends in a stalled Plan.

#### Phase 3: Tool calling and streaming in the client
**Model:** opus
- As in "The model client" and "Trace". The config template in `init.rs`, `llm/CLAUDE.md` and the `llm` row in `vision.md` follow. So do `llm/tests/message.rs`, the match in `context/src/history.rs`, and the test of the old maximum in `loopr/src/config/tests.rs`.
- **Success criteria:**
  - Tests against a fake server that streams pass for: a tool request, two requests in one reply, a cut-off request, input that is not JSON, a character split over two chunks, an `error` event, a stream that ends without `message_stop`, and a stream that goes silent.
  - `converse` through `Arc<MeteredLlmClient<AnthropicClient>>` reaches the server and writes its line to `costs.jsonl`.
  - After a trace line that could not be written, the next request line holds all messages.
  - A second `converse` with two more messages writes a request line that holds only those two, and the request on the wire has both cache markers.

#### Phase 4: The three tools
**Model:** sonnet
- As in "The tools", the change to `truncate_inline` included. `lane::classify`, `dispatch` and `all_schemas` know them, and `AttemptFiles` records what `find` returns.
- They also show up in today's prompt, which is harmless.
- **Success criteria:** each has a test for normal use, for a path outside the worktree, and for an ignored folder. `all_schemas` returns 9 (`tools/tests/dispatch.rs` says 6 today). A folder with more than 32,000 bytes of paths gives the right count of the rest. A `bash` call that prints 100,000 bytes returns its first and its last line, and `RunLog` records the last one.

#### Phase 5: The conversation
**Model:** opus
- A new public module, `agents/src/conversation.rs`, without a model call (public, so that clippy does not call it dead code): adding a reply and its results, dropping an unfinished request, adding text, cutting a result, turning a result into text, choosing what to summarize, and replacing it. First, the cut with its marker and `fair_shares` move out of `context/src/implementer/history.rs` into a public `context/src/cut.rs`, which the old loop and the new module both use.
- Not wired in yet. It is new code next to the old loop, not a second loop.
- **Success criteria:** `cargo test -p agents conversation` passes. One test builds 1,000 random conversations, with cut-off replies and summaries. After every step: each request has its result in the next message, results come before text, no message is empty, and no two in a row have the same role.

#### Phase 6: The swap
**Model:** opus
- As in "The loop" and "What gets deleted". One commit, with no switch between old and new (working rule 2).
- Port v4's loop tests. The tests of `agents` and `loopr` that script JSON replies for the implementer move to scripted tool requests in `ScriptedLlm`. A fake that is not moved still compiles, because of the default `converse`, and fails when it runs. Known: the `ContextBuilder` fakes, `baked_canary.rs`, `agents_visibility.rs`, the fakes in `loopr/tests`, `logs_trace.rs`.
- Rewrite the affected sections of `CLAUDE.md` in `agents` and `context`, the annotated config in `init.rs`, and `docs/telemetry-grep-cookbook.md`.
- **Success criteria:** these pass, and each fails when its rule is broken on purpose:
  - `tool_loop_waits_for_results`, `tool_loop_keeps_a_file_read_in_round_one`
  - `tool_loop_resumes_after_a_cut_off_reply`, `tool_loop_never_splits_request_and_result`
  - `tool_loop_edit_clears_recorded_runs`, `tool_loop_drops_out_of_scope_files`
  - `tool_loop_refused_propose_goes_on`, `tool_loop_counts_the_summary_in_the_cost_cap`
  - `tool_loop_refuses_to_end_after_a_failure_in_the_same_reply`, `tool_loop_ends_after_five_failed_rounds`
  - `tool_loop_limits_the_results_of_one_round`, `tool_loop_says_when_a_read_is_not_the_whole_file`
  - `tool_loop_does_not_repeat_a_failed_summary`, `tool_loop_force_propose_refuses_out_of_scope_commits`
  - `tool_loop_offers_thirteen_tools`, `tool_loop_red_test_run_is_not_a_failed_tool`
  - Each new config key is loaded from YAML with a value that is not its default, and each size limit is tested at the limit and one over it.

### After the build

Steps without code, after the implementation audit. `plan-gate` checks only headings that start with "Phase", so it does not see these two.

#### Step A: Install
- On the author's yes: `cargo install --path crates/loopr --locked` from `main`.
- On the author's yes, before it: in the `dotfiles` repo, `HOME/.config/loopr/loopr.yml` loses its `agents:` block, which holds only `latest-turn-chars` and `older-turns-chars`. With them, the new loopr warns and ignores the whole file.

#### Step B: One paid `whitespace` run
- On the author's yes: one run as in the comparison doc, Phases 1 to 4. Same goal, base, answer key and decision rules. The driver stops at $18, now at list prices.
- The implementer's first call settles whether the API accepts our tool schemas. If not, it answers 400, and the run ends early. Only the decomposer and the Director have cost something by then.

## Acceptance Criteria

- [x] `rg -l 'parse_actions|TurnLog|HistoryLimits' crates --type rust` prints nothing.
  - Observed on main: `rg -l 'parse_actions|TurnLog|HistoryLimits' crates --type rust` prints 17 files, 2026-12-25. Phases 5 and 6 remove them.
- [x] `cargo test -p agents tool_loop` passes with at least 16 tests.
  - Observed on main: `cargo test -p agents tool_loop` runs 0 tests, 2026-12-25. Phase 6 adds them.
- [x] `rg -l 'NotImplemented' crates --type rust` prints nothing.
  - Observed on main: `rg -l 'NotImplemented' crates --type rust` prints 4 files, all in `crates/llm/src`, 2026-12-25. Phase 3 removes them.
- [x] In the trace of the next run, every implementer request has tools, apart from the summaries: `jq -r 'select(.kind=="call" and .role=="implementer" and .data.event=="request") | .data.body | select(.system | tostring | contains("context compactor") | not) | has("tools")' trace.jsonl | sort | uniq -c` prints only `true`.
  - Observed on main: `jq -r 'select(.kind=="call" and .role=="implementer" and .data.event=="request") | .data.body | select(.system | tostring | contains("context compactor") | not) | has("tools")' trace.jsonl | sort | uniq -c` prints `24 false` on run 3. Needs Phase 6 and Step B.
  - Observed on the fourth run, 2026-12-25: `118 true`.
- [x] The run of Step B got to the end: its `driver.log` ends with `END complete`, and the comparison doc holds its score.
  - Observed on main: run 3's `driver.log` ends with `END cost-cap after 2375s`. Cannot pass before Phase 6 and Step B.
  - Observed on the fourth run, 2026-12-25: `END complete after 742s`. The score is in the comparison doc, "Result of the fourth run".

## Resolved Decisions

- 2026-12-25 (Scott): bring the earlier tool loop forward, and remove "features are earned" from `intent.md`. The line is gone.
- 2026-12-25 (Claude): the unused draft that started Claude Code from loopr is dropped, for the reason in the March design.
- 2026-12-25 (Claude): tools run one at a time. Evidence depends on the order of edits and test runs.
- 2026-12-25 (Claude): row 2 of the comparison rules says that run 3 chooses no feature. This doc rests on all three runs breaking in the same component.
- 2026-12-25 (Claude): the starting values come from measurements where there were any, see "Starting values". v4's result size of 32,768 was too small for the author's docs.
- 2026-12-25 (Claude): the price fix and the Director's skipped calls stay in, although nobody asked. Run 3 ended because of them, and the goal is a run that gets to the end.
- 2026-12-25 (Claude, panel): all 11 must-fix findings of Gemini and Codex are in the text. The largest: when a Director call may be skipped, an end after five failed rounds, a limit per round, and no ending tool after a failure in the same reply.
- 2026-12-25 (Claude, panel): `vision.md` and `roadmap.md` are cleaned up together with `intent.md`. Else they would still state the rule that Scott took out.
- 2026-12-25 (Claude, panel): the comparison doc's decision rules alone decide what follows Step B. An earlier draft also promised a recommendation to stop the project, which contradicted row 3.
- 2026-12-25 (Scott): asked for good starting values and the panel's opinion on them.
- 2026-12-25 (Claude, panel): both seats kept 50,000, 100,000, 150,000 and 100 rounds. Both wanted `llm.max-tokens` at 20,000, which is done. Codex wanted 18 skipped Director calls and Gemini 20. It is 18, because of the prompt cache.
- 2026-12-25 (Claude, panel): `truncate_inline` is fixed at its source. The panel proposed to read the saved file for `bash` and `grep`, which would have left the reviewer's evidence without its end.
- 2026-12-25 (Scott): "build it all", in answer to the question whether to build Phases 2 to 6 and stop before Steps A and B. Phase 2 stays in. Steps A and B still need his yes.
- 2026-12-25 (Scott): "do the paid whitespace run". Step B ran with a build of the branch that was not installed. Step A is still open.
- 2026-12-25 (Claude, panel pushback): the Architect said that the trace test in `llm/tests/trace.rs` breaks. It does not: it uses `complete_free`.

## Alternatives Considered

### Alternative 1: Start Claude Code from loopr
- **Pros:** less code to own.
- **Cons:** loopr controls the result, not each tool.
- **Why not chosen:** rejected in March for that reason, and the loop already exists.

### Alternative 2: Keep typed commands and end the reply after the first list
- **Pros:** a small change.
- **Cons:** still a new conversation every turn, and still our own protocol.
- **Why not chosen:** a fourth patch on a loop that the March design calls "fundamentally limited".

### Alternative 3: Tool calling without streaming
- **Pros:** `exchange` stays as it is.
- **Cons:** a reply has to fit into 10 minutes, so the limit stays at 21,333 tokens.
- **Why not chosen:** v4 streamed, and two of three runs hit a reply limit.

### Alternative 4: No summary, because the models have 1M tokens of room
- **Pros:** less code, and nothing gets lost.
- **Cons:** at 400,000 tokens every round costs $0.12 for reading the cache alone, and each cache miss $1.50.
- **Why not chosen:** v4's loop has it, and the cost cap would end such an attempt.

## Technical Considerations

### Dependencies

None added. `reqwest` keeps its features.

### Blast Radius

- **This repo:** all code.
- **`dotfiles`:** one config file, in Step A. Ship order: build, that edit, install.
- **Targets that were set up with `loopr init`:** nothing to do. The new prompt names fall back to the built-in ones. Changes to the old implementer prompts stop counting, and the daemon warns about it.
- **Open Plans:** an attempt that was running starts over after the restart, as today. No record changes its shape.

### Performance

- Conversations grow, so each round sends more. The cache makes the repeated part cheap.
- The cache lives 5 minutes. A longer `cargo` run means that the next round writes it again.
- Per round, two snapshots of the worktree, as per turn today.

### Security

- Commands still run through `LaneRouter`, without the API key.
- Text from tools stays marked as data in the prompt.
- No tool reaches the web on its own. `bash` can, as today.

### Testing Strategy

- As in the phases. No test calls the paid API.
- `otto ci` is green after every phase.

### Rollout Plan

None before Step B is scored.

## Risks and Mitigations

| Risk | Likelihood | Impact | Mitigation |
|---|---|---|---|
| v4's implementer never used this loop, so nothing proves that it builds code well | Med | High | Step B is that proof, and it is bounded |
| The swap is one large commit | High | Med | Phases 3, 4 and 5 take out what can go first |
| Streaming changes every role's calls | Med | Med | The reply is assembled into the same JSON, so the existing tests of those roles still apply |
| 100 rounds mean 100 chances for an API outage to end an attempt | Med | Med | 5 tries per call. The edits are kept, and the next attempt starts from them |
| An attempt of 100 rounds runs up cost. The cap per Work is off by default, and the cap per run only stops new agents | Med | Med | A full attempt costs about $6, and the Director allows 3 per Work. The driver of Step B stops at $18. `per-work-cost-usd` is checked after every call when set |
| The tokens of a stream that breaks off are billed but not counted | Low | Low | The trace line holds them. Same as for a broken reply today |
| A summary loses something that the model needs | Med | Low | The files are on disk, and the first message stays whole |

## Open Questions

None.

## References

- `docs/intent.md`
- `docs/plan/2026-12-25-whitespace-comparison-run.md`
- `git show v4:docs/design/2026-03-04-native-tool-use.md`
- `git show v4:src/tools/agentic_loop.rs`, `git show v4:src/agents/llm_client.rs`
- `docs/design/2026-04-21-implementer.md`: the loop that this replaces
- Claude API docs, read 2026-12-25: [prices](https://platform.claude.com/docs/en/about-claude/pricing), [models](https://platform.claude.com/docs/en/about-claude/models/overview), [prompt cache](https://platform.claude.com/docs/en/build-with-claude/prompt-caching), [stop reasons](https://platform.claude.com/docs/en/build-with-claude/handling-stop-reasons), [tool results](https://platform.claude.com/docs/en/agents-and-tools/tool-use/handle-tool-calls), [streaming](https://platform.claude.com/docs/en/build-with-claude/streaming)
