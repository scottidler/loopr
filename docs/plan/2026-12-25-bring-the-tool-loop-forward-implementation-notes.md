# Implementation notes: Bring the March tool loop into v5

## Phase 1: Clean up the docs

### Design decisions
- The third run's result has a short cost table and a decision line: `docs/plan/2026-12-25-whitespace-comparison-run.md`, "Result of the third run". Row 2 of the decision rules asks for cost per role and what was built.
- The April implementer design says in its `Status:` line that this plan replaces its loop: `docs/design/2026-04-21-implementer.md`. The old loop stays in the code until Phase 6.
- The run figures were checked against the run's `costs.jsonl`, `trace.jsonl` and records before they were written down.

### Deviations
- The success criterion says the search prints 12 lines on main. On the `main` branch it prints 13. The extra one is the "features are earned" line, which was already removed in the working tree when the count was taken.
- The draft `docs/plan/2026-12-25-claude-code-as-implementer.md` was never tracked, so its deletion does not show in the commit. A copy is in the `rkvr` recovery bin.

### Tradeoffs
- Removed the whole sentence on per-role caps in `docs/vision.md` vs rewording it: the line before it already says which caps exist.

### Open questions
- `docs/intent.md`, "Open questions", still asks "What run evidence earns it?" about the TUI. The plan does not name it and the search does not match it. Should it go too?

## Phase 2: Prices and the Director's calls

### Design decisions
- The rule is `CallSkip` in `crates/agents/src/director/skip.rs`. `DirectorSession::iterate` asks `decide` after it has rendered the state and before the call, and gives `answered` the reply.
- `CallSkip` compares the text of the last message, which is the rendered state. The history before it is not part of it.
- `decide` forgets the last answer whenever a call is coming. So a call that ends in an unusable reply cannot leave an older `done` behind that matches later.
- A reply with one `done` and a second action array is not "exactly one action": the dropped array can hold an order. The next pass calls the model.
- A skipped call becomes a `done` action with its own summary. The trace shows it in the `direct` stage as `call_skipped: true`, and `events.log` as `director: model call skipped`.
- I compared all twelve prices with the live price list on 2026-12-25. They match.

### Deviations
- The date under the cost line of both digests was a literal in two files. It is now `RATES_AS_OF` in `crates/telemetry/src/digest/cost.rs`, next to the table it dates.
- Added to the docs, not in the plan: a section in `crates/agents/CLAUDE.md` and a query in `docs/telemetry-grep-cookbook.md`.

### Tradeoffs
- The 18 is a constant vs a config key: the plan names no key, and the number follows from the life of the prompt cache. With `idle-interval-secs` above 15, 18 skipped passes outlast the cache and the next call pays for a cache write.
- Render the state on every pass vs compare `DirectorState` before rendering: rendering is cheap, and the text is exactly what the model would see.

### Open questions
- `BundleLineCtx` in `crates/context/src/implementer.rs` has no `evidence` field, although `user.pmt` prints one. So the Director's prompt lacks the review evidence of a Reviewed Bundle. This phase did not cause it and does not depend on it. Should it be fixed?

### Tests proven to fail

```bite
[
  {
    "break": "one call too few is skipped",
    "file": "crates/agents/src/director/skip.rs",
    "old": "MAX_SKIPPED_IN_A_ROW: u32 = 18",
    "new": "MAX_SKIPPED_IN_A_ROW: u32 = 17",
    "run": "cargo test -p agents --lib director::tests::skip",
    "tests": [
      "a_hundred_passes_on_one_running_work_make_six_calls"
    ]
  },
  {
    "break": "a skipped pass leaves out the steps after the call",
    "file": "crates/agents/src/director.rs",
    "old": "break CallSkip::answer();",
    "new": "return Ok(DirectorIterOutcome::Continue { took_action: false });",
    "run": "cargo test -p agents --lib director::tests::skip",
    "tests": [
      "a_hundred_passes_on_one_running_work_make_six_calls"
    ]
  },
  {
    "break": "no call is ever skipped",
    "file": "crates/agents/src/director.rs",
    "old": "if skip_call {",
    "new": "if skip_call && plan_id.to_string().is_empty() {",
    "run": "cargo test -p agents --lib director::tests::skip",
    "tests": [
      "skipped_calls_count_for_the_limit_on_passes"
    ]
  },
  {
    "break": "a Blocked Work does not stop the skipping",
    "file": "crates/agents/src/director/skip.rs",
    "old": "[WorkStatus::Blocked, WorkStatus::Ready]",
    "new": "[WorkStatus::Ready]",
    "run": "cargo test -p agents --lib director::tests::skip",
    "tests": [
      "calls_are_skipped_only_while_something_runs",
      "a_blocked_work_answered_with_done_still_stalls_the_plan"
    ]
  },
  {
    "break": "a Reviewed Bundle does not stop the skipping",
    "file": "crates/agents/src/director/skip.rs",
    "old": "|| bundle(BundleStatus::Reviewed)",
    "new": "",
    "run": "cargo test -p agents --lib director::tests::skip",
    "tests": [
      "a_bundle_on_its_way_is_waited_for_and_a_reviewed_one_is_not"
    ]
  },
  {
    "break": "the rendered state is not compared",
    "file": "crates/agents/src/director/skip.rs",
    "old": "&& self.done_on.as_deref() == rendered_state(assembled)",
    "new": "",
    "run": "cargo test -p agents --lib director::tests::skip",
    "tests": [
      "a_new_attempt_or_a_new_mode_is_shown_to_the_model"
    ]
  },
  {
    "break": "an operator note does not reach the state",
    "file": "crates/agents/src/director.rs",
    "old": "state.operator_notes = unread_notes.iter().map(|n| n.message.clone()).collect();",
    "new": "state.operator_notes = Vec::new();",
    "run": "cargo test -p agents --lib director::tests::skip",
    "tests": [
      "an_operator_note_is_shown_on_the_next_pass"
    ]
  },
  {
    "break": "an unread note does not stop the skipping",
    "file": "crates/agents/src/director/skip.rs",
    "old": "|| !state.operator_notes.is_empty()",
    "new": "",
    "run": "cargo test -p agents --lib director::tests::skip",
    "tests": [
      "a_note_that_stays_unread_keeps_the_calls_coming"
    ]
  },
  {
    "break": "any answer lets the next call be skipped",
    "file": "crates/agents/src/director/skip.rs",
    "old": "[DirectorAction::Done { .. }]",
    "new": "[_, ..]",
    "run": "cargo test -p agents --lib director::tests::skip",
    "tests": [
      "any_other_answer_is_followed_by_a_call",
      "an_order_without_effect_still_ends_in_conservative_mode"
    ]
  },
  {
    "break": "a call keeps the answer of the call before",
    "file": "crates/agents/src/director/skip.rs",
    "old": "*self = Self::default();",
    "new": "self.skipped = 0;",
    "run": "cargo test -p agents --lib director::tests::skip",
    "tests": [
      "an_unusable_answer_forgets_the_done_before_it"
    ]
  },
  {
    "break": "Opus output at the old price",
    "file": "crates/telemetry/src/digest/cost.rs",
    "old": "output_per_million_micros: 25_000_000",
    "new": "output_per_million_micros: 75_000_000",
    "run": "cargo test -p telemetry --lib digest::cost",
    "tests": [
      "rates_match_the_price_list",
      "a_million_tokens_each_way_cost_30_dollars_on_opus_and_6_on_haiku"
    ]
  }
]
```

## Phase 3: Tool calling and streaming in the client

### Design decisions
- A streamed reply is put together in `crates/llm/src/anthropic/stream.rs`, which does no I/O. `exchange` hands its JSON to the same readers and the same reply line as before.
- A reply counts as streamed when its status is good and its content type is `text/event-stream`. Everything else is read whole, as before.
- Reading stops at `message_stop`. A server that keeps the connection open afterwards does not hold up the call.
- `stream` is set in one place, a wrapper around the request body in `anthropic/exchange.rs`, so no request can miss it.
- Tool input that is not JSON is a JSON string in `ToolUse.input`, with the text that the model wrote. So the loop of Phase 6 can check `input.is_object()` and quote the text. `complete_with_tool` fails on such input, as before.
- `text` and `tool_use` blocks that lack a field are an error. Kept as an unknown block, a tool request would never get its result.
- Request lines of `converse` leave out the cache marker on the last message. With it, a conversation that is put together from the trace would have markers in old places. The markers on the wire are tested.
- The `error` event also maps `billing_error`, `not_found_error` and `request_too_large` to their HTTP status, which are fatal. The plan names the other types.
- The span and log code of the three calls is one function now, `record_result` in `crates/llm/src/anthropic.rs`. The messages are the same.
- The error for tool input that is not an object no longer quotes the input. Since replies are streamed, that would be the whole raw text, and `crates/llm/CLAUDE.md` forbids tool input in logs.

### Deviations
- `ScriptedLlm::remaining()` keeps its two numbers. Queued replies for `converse` are counted by `remaining_turns()`, and `is_empty()` looks at all three.
- Also changed, not in the plan: `docs/telemetry-grep-cookbook.md` says how to put a conversation together, because the lines change in this phase.
- `FatalReason::NotSupported` is new. The plan asks for a "not supported" error and names no type.

### Tradeoffs
- The system prompt and the tools are in every request line vs only when they change: the plan asks for the messages only. It costs their size once per round.
- Tests with a paused clock move it by hand, one second at a time (`run_clock` in `crates/llm/tests/stream.rs`) vs letting tokio jump: tokio jumped to the timeout while bytes were still on their way. 150 runs in a row and 400 runs with 48 at a time had no failure.

### Open questions
- `loopr logs trace` shows a refusal or a full context window as `ok, refusal`, not in capital letters like other problems. Should Phase 6 change that?
- For Phase 5: the API can answer with an empty text block and refuses one that is sent back. `converse` keeps such a block.

### Tests proven to fail

```bite
[
  {
    "break": "a piece of a block goes to the newest block",
    "file": "crates/llm/src/anthropic/stream.rs",
    "old": ".rfind(|block| block.index == index)",
    "new": ".rfind(|_| true)",
    "run": "cargo test -p llm --test stream",
    "tests": [
      "two_requests_in_one_streamed_reply_keep_their_own_input"
    ]
  },
  {
    "break": "the token counts of message_delta are ignored",
    "file": "crates/llm/src/anthropic/stream.rs",
    "old": "Value::Object(usage) => merge(usage, &event[\"usage\"]),",
    "new": "Value::Object(_) => {}",
    "run": "cargo test -p llm --test stream",
    "tests": [
      "streamed_tool_request_reads_like_a_normal_reply",
      "calls_of_the_other_roles_read_a_streamed_reply"
    ]
  },
  {
    "break": "input that is not JSON becomes {} without a word, as in v4",
    "file": "crates/llm/src/anthropic/stream.rs",
    "old": "_ => Value::String(self.partial_input),",
    "new": "_ => json!({}),",
    "run": "cargo test -p llm --test stream",
    "tests": [
      "cut_off_request_comes_back_with_the_blocks_before_it",
      "input_that_is_not_json_is_kept_as_text_and_goes_back_as_an_object"
    ]
  },
  {
    "break": "input that is not an object goes back to the API as it is",
    "file": "crates/llm/src/anthropic.rs",
    "old": "let input = if input.is_object() { input.clone() } else { json!({}) };",
    "new": "let input = input.clone();",
    "run": "cargo test -p llm --test stream",
    "tests": [
      "input_that_is_not_json_is_kept_as_text_and_goes_back_as_an_object"
    ]
  },
  {
    "break": "each chunk is decoded alone, as in v4",
    "file": "crates/llm/src/anthropic/stream.rs",
    "old": "if part.ends_with(b\"\\n\") {",
    "new": "if !part.is_empty() {",
    "run": "cargo test -p llm --test stream",
    "tests": [
      "character_split_over_two_chunks_stays_whole"
    ]
  },
  {
    "break": "an overloaded API counts as a server error",
    "file": "crates/llm/src/anthropic/stream.rs",
    "old": "\"overloaded_error\" => 529",
    "new": "\"overloaded_error\" => 500",
    "run": "cargo test -p llm --test stream",
    "tests": [
      "error_event_maps_like_its_http_status"
    ]
  },
  {
    "break": "a stream that breaks off counts as a finished reply, as in v4",
    "file": "crates/llm/src/anthropic/exchange.rs",
    "old": "Ok(None) => Err(stream::broken(\"the stream ended before the reply was complete\")),",
    "new": "Ok(None) => break Ok(()),",
    "run": "cargo test -p llm --test stream",
    "tests": [
      "stream_without_message_stop_is_retryable_and_its_start_is_in_the_trace"
    ]
  },
  {
    "break": "no limit on silence",
    "file": "crates/llm/src/anthropic.rs",
    "old": ".read_timeout(silence)",
    "new": "",
    "run": "cargo test -p llm --test stream",
    "tests": [
      "stream_that_goes_silent_ends_at_the_limit",
      "server_that_sends_nothing_ends_at_the_same_limit"
    ]
  },
  {
    "break": "the whole call may take only as long as one silence",
    "file": "crates/llm/src/anthropic.rs",
    "old": "CALL_LIMIT_IN_SILENCES: u32 = 2",
    "new": "CALL_LIMIT_IN_SILENCES: u32 = 1",
    "run": "cargo test -p llm --test stream",
    "tests": [
      "slow_stream_goes_on_as_long_as_something_comes",
      "stream_of_nothing_but_pings_ends_at_twice_the_limit"
    ]
  },
  {
    "break": "the text of a thinking block is dropped",
    "file": "crates/llm/src/anthropic/stream.rs",
    "old": "\"thinking_delta\" => self.append(\"thinking\", delta),",
    "new": "\"thinking_delta\" => {}",
    "run": "cargo test -p llm --test stream",
    "tests": [
      "block_of_an_unknown_type_goes_back_as_it_came"
    ]
  },
  {
    "break": "only bare line feeds end a line",
    "file": "crates/llm/src/anthropic/stream.rs",
    "old": "self.line(line.trim_ascii_end(), retry_after)?;",
    "new": "self.line(line.strip_suffix(b\"\\n\").unwrap_or(&line), retry_after)?;",
    "run": "cargo test -p llm --lib anthropic::stream",
    "tests": [
      "event_may_have_windows_line_ends_comments_and_several_data_lines"
    ]
  },
  {
    "break": "an unknown event ends the reply",
    "file": "crates/llm/src/anthropic/stream.rs",
    "old": "unknown => debug!(kind = unknown, \"event of a streamed reply is not known and skipped\"),",
    "new": "unknown => return Err(broken(unknown)),",
    "run": "cargo test -p llm --lib anthropic::stream",
    "tests": [
      "event_of_an_unknown_type_is_skipped"
    ]
  },
  {
    "break": "message_stop without a message is a finished reply",
    "file": "crates/llm/src/anthropic/stream.rs",
    "old": "if self.message.is_none() {",
    "new": "if false {",
    "run": "cargo test -p llm --lib anthropic::stream",
    "tests": [
      "events_that_make_no_sense_are_retryable"
    ]
  },
  {
    "break": "the retry-after header is ignored for an error event",
    "file": "crates/llm/src/anthropic/stream.rs",
    "old": "classify_status(status, event[\"error\"].to_string(), retry_after)",
    "new": "classify_status(status, event[\"error\"].to_string(), retry_after.and(None))",
    "run": "cargo test -p llm --lib anthropic::stream",
    "tests": [
      "rate_limit_event_takes_the_wait_from_the_header"
    ]
  },
  {
    "break": "no cache marker on the last message",
    "file": "crates/llm/src/anthropic/converse.rs",
    "old": "if let Some(Value::Object(block)) = last {",
    "new": "if let Some(Value::Object(block)) = last.filter(|_| false) {",
    "run": "cargo test -p llm --test converse",
    "tests": [
      "converse_sends_tools_and_blocks_and_marks_system_and_last_block",
      "second_converse_traces_only_the_new_messages_and_sends_all"
    ]
  },
  {
    "break": "every request line holds the whole conversation",
    "file": "crates/llm/src/call.rs",
    "old": ".take_while(|(old, new)| old == new).count()",
    "new": ".take(0).count()",
    "run": "cargo test -p llm --test converse",
    "tests": [
      "second_converse_traces_only_the_new_messages_and_sends_all",
      "request_lines_put_together_are_the_conversation"
    ]
  },
  {
    "break": "nothing is remembered of the last request line",
    "file": "crates/llm/src/call.rs",
    "old": ".take_while(|(old, new)| old == new).count()",
    "new": ".take(0).count()",
    "run": "cargo test -p llm --lib call::",
    "tests": [
      "conversation_is_shared_by_clones_and_new_in_a_new_context"
    ]
  },
  {
    "break": "a lost request line counts as written",
    "file": "crates/llm/src/call.rs",
    "old": "*known = if write(first_new) { hashes } else { Vec::new() };",
    "new": "write(first_new);\n        *known = hashes;",
    "run": "cargo test -p llm --test converse",
    "tests": [
      "request_line_after_a_lost_one_holds_the_whole_conversation"
    ]
  },
  {
    "break": "the trace reports a lost line as written",
    "file": "crates/telemetry/src/trace.rs",
    "old": "                false\n",
    "new": "                true\n",
    "run": "cargo test -p llm --test converse",
    "tests": [
      "request_line_after_a_lost_one_holds_the_whole_conversation"
    ]
  },
  {
    "break": "complete_free touches the hashes of the conversation",
    "file": "crates/llm/src/anthropic.rs",
    "old": "self.exchange(&body, None, |status, bytes, retry_after| {\n            classify_free_response",
    "new": "self.exchange(&body, Some(&[]), |status, bytes, retry_after| {\n            classify_free_response",
    "run": "cargo test -p llm --test converse",
    "tests": [
      "complete_free_between_two_rounds_leaves_the_conversation_alone"
    ]
  },
  {
    "break": "the metered client does not count converse",
    "file": "crates/llm/src/metered.rs",
    "old": "        if let Some(usage) = billed {",
    "new": "        if let Some(usage) = billed.filter(|_| false) {",
    "run": "cargo test -p llm --test converse",
    "tests": [
      "converse_through_the_metered_client_writes_its_cost_line"
    ]
  },
  {
    "break": "a refusal counts as a normal end",
    "file": "crates/llm/src/anthropic/converse.rs",
    "old": "=> StopReason::Refusal",
    "new": "=> StopReason::EndTurn",
    "run": "cargo test -p llm --test converse",
    "tests": [
      "stop_reasons_are_told_apart"
    ]
  },
  {
    "break": "HTTP 529 is a server error like any other",
    "file": "crates/llm/src/anthropic.rs",
    "old": "reason: RetryableReason::Overloaded,",
    "new": "reason: RetryableReason::ServerError { status: code },",
    "run": "cargo test -p llm --test converse",
    "tests": [
      "http_error_of_converse_is_read_as_for_the_other_calls"
    ]
  },
  {
    "break": "a tool request without an id is kept like an unknown block",
    "file": "crates/llm/src/anthropic/converse.rs",
    "old": "None | Some(\"text\" | \"tool_use\")",
    "new": "None",
    "run": "cargo test -p llm --test converse",
    "tests": [
      "request_without_an_id_is_an_error_that_carries_its_usage"
    ]
  },
  {
    "break": "a client without converse answers with another error",
    "file": "crates/llm/src/client.rs",
    "old": "FatalReason::NotSupported(\"converse\")",
    "new": "FatalReason::BadRequest(\"converse\".into())",
    "run": "cargo test -p llm --test converse",
    "tests": [
      "converse_of_a_client_without_it_is_a_fatal_error"
    ]
  },
  {
    "break": "the stub takes the default reply before the one for the model",
    "file": "crates/llm/src/stub.rs",
    "old": "pop(model.map(str::to_string)).or_else(|| pop(None))",
    "new": "pop(None).or_else(|| pop(model.map(str::to_string)))",
    "run": "cargo test -p llm --features stub --lib stub::",
    "tests": [
      "converse_takes_keyed_then_model_then_default_replies"
    ]
  },
  {
    "break": "the stub does not say which call found no reply",
    "file": "crates/llm/src/stub.rs",
    "old": "ScriptedLlm: converse called with empty queue",
    "new": "ScriptedLlm: no reply",
    "run": "cargo test -p llm --features stub --lib stub::",
    "tests": [
      "converse_panics_when_empty"
    ]
  },
  {
    "break": "is_error is written for a good result too",
    "file": "crates/llm/src/message.rs",
    "old": "#[serde(default, skip_serializing_if = \"std::ops::Not::not\")]",
    "new": "#[serde(default)]",
    "run": "cargo test -p llm --test message",
    "tests": [
      "message_content_tool_result_without_is_error_is_a_good_one"
    ]
  },
  {
    "break": "a block of an unknown type is refused",
    "file": "crates/llm/src/message.rs",
    "old": "    #[serde(untagged)]\n",
    "new": "",
    "run": "cargo test -p llm --test message",
    "tests": [
      "message_content_of_an_unknown_type_roundtrips_unchanged"
    ]
  },
  {
    "break": "a block of an unknown type counts as nothing",
    "file": "crates/context/src/history.rs",
    "old": "MessageContent::Other(block) => block.to_string().len()",
    "new": "MessageContent::Other(_) => 0",
    "run": "cargo test -p context --lib history::",
    "tests": [
      "block_of_an_unknown_type_counts_with_its_json"
    ]
  },
  {
    "break": "--full leaves out the first message of a call",
    "file": "crates/loopr/src/logs/trace/whole.rs",
    "old": "for item in items {",
    "new": "for item in items.iter().skip(1) {",
    "run": "cargo test -p loopr --lib logs::trace",
    "tests": [
      "full_reads_as_the_conversation_when_each_call_holds_its_new_messages"
    ]
  }
]
```

## Phase 4: The three tools

### Design decisions
- One reader for all three: `crates/tools/src/builtin/listing.rs` (`read_folder`, `Folder::nodes`, `capped`). `list` is its nodes at depth 1, `tree` at the asked depth, `find` at any depth.
- `git -C <folder>`, with the worktree left as the current directory: the lane's sandbox binds the current directory for writing and puts a mount point in it.
- The file that the lane saved holds stderr too, in the order of arrival. `saved_output` takes the lines of stderr out again. If git wrote more to stderr than the lane hands back, the call fails.
- A name that is not UTF-8 reaches the tool with replacement characters and cannot be looked up on disk. It is listed, not dropped as gone.
- A submodule or nested repository is a folder, and what is in it does not show unless it is the `path`.
- `tree` takes a `depth` of 1 or more, the number of levels shown, and indents by two spaces per level.
- `find` matches its pattern against names only, and refuses one with a `/`. Its paths are relative to the worktree, folders with a trailing `/`.
- `truncate_inline` cuts between lines only when that keeps at least half of a half. Otherwise the end of the cut line stays on the marker's line, and `attempt.rs:grep_path` skips that line, so a piece of a line never names a file.

### Deviations
- `tree` indents instead of drawing the connectors of v4: fewer characters for the same content.
- `list`, `tree` and `find` leave out empty folders, which git does not list. v4's `list` and `tree` showed them.
- `list` and `tree` of an ignored folder give an empty list, not an error.
- Also changed, not in the plan: the tool lists in `docs/vision.md` and `crates/tools/CLAUDE.md`.

### Tradeoffs
- Names are listed for paths that match `path-deny-patterns`, as `glob` does: the patterns are checked on the `path` that is asked for. Filtering each entry would hide files that a `bash` `ls` shows anyway.
- `find` does not use v4's `find` command: git's list applies the ignore rules, and no pattern goes through a shell.

### Open questions
- A folder that git cannot open gives a warning and exit code 0, so its files are missing from the list without a word. Should that be an error?

### Tests proven to fail

```bite
[
  {
    "break": "ignored files are listed",
    "file": "crates/tools/src/builtin/listing.rs",
    "old": ".args([\"ls-files\", \"-co\", \"--exclude-standard\", \"-z\"]);",
    "new": ".args([\"ls-files\", \"-co\", \"-z\"]);",
    "run": "cargo test -p tools --lib builtin::",
    "tests": [
      "list_shows_one_level_with_folders_marked",
      "list_shows_nothing_of_an_ignored_folder",
      "tree_indents_each_level_down_to_the_depth",
      "tree_shows_nothing_of_an_ignored_folder",
      "find_matches_names_at_any_depth",
      "find_shows_nothing_of_an_ignored_folder"
    ]
  },
  {
    "break": "a path outside the worktree is read",
    "file": "crates/tools/src/builtin/path.rs",
    "old": "if !canonical.starts_with(&working_canonical) {",
    "new": "if canonical.as_os_str().is_empty() {",
    "run": "cargo test -p tools --lib builtin::",
    "tests": [
      "list_refuses_a_path_outside_the_worktree",
      "tree_refuses_a_path_outside_the_worktree",
      "find_refuses_a_path_outside_the_worktree"
    ]
  },
  {
    "break": "the list is taken from the cut output",
    "file": "crates/tools/src/builtin/listing.rs",
    "old": "if result.truncated {",
    "new": "if result.exit_code == i32::MIN {",
    "run": "cargo test -p tools --lib builtin::",
    "tests": [
      "read_folder_reads_the_saved_file_when_the_lane_cut_the_output",
      "list_counts_the_rest_of_a_large_folder"
    ]
  },
  {
    "break": "a git that failed gives a list",
    "file": "crates/tools/src/builtin/listing.rs",
    "old": "if result.timed_out || result.exit_code != 0 {",
    "new": "if result.timed_out {",
    "run": "cargo test -p tools --lib builtin::listing",
    "tests": [
      "read_folder_fails_when_git_fails"
    ]
  },
  {
    "break": "names are read line by line",
    "file": "crates/tools/src/builtin/listing.rs",
    "old": "split_terminator('\\0')",
    "new": "split_terminator(['\\0', '\\n'])",
    "run": "cargo test -p tools --lib builtin::listing",
    "tests": [
      "read_folder_keeps_names_with_spaces_newlines_and_other_letters"
    ]
  },
  {
    "break": "files that are gone are listed",
    "file": "crates/tools/src/builtin/listing.rs",
    "old": "Err(_) => continue,",
    "new": "Err(_) => entries.insert(name.to_string(), false),",
    "run": "cargo test -p tools --lib builtin::listing",
    "tests": [
      "read_folder_drops_loopr_and_files_that_are_gone"
    ]
  },
  {
    "break": "a nested repository counts as a file",
    "file": "crates/tools/src/builtin/listing.rs",
    "old": "Ok(meta) => entries.insert(name.to_string(), meta.is_dir()),",
    "new": "Ok(meta) => entries.insert(name.to_string(), meta.len() == u64::MAX),",
    "run": "cargo test -p tools --lib builtin::listing",
    "tests": [
      "read_folder_marks_a_nested_repository_as_a_folder"
    ]
  },
  {
    "break": "a file is read as a folder",
    "file": "crates/tools/src/builtin/listing.rs",
    "old": "if !folder.is_dir() {",
    "new": "if !folder.exists() {",
    "run": "cargo test -p tools --lib builtin::listing",
    "tests": [
      "read_folder_refuses_a_file"
    ]
  },
  {
    "break": "the count of the rest is lost",
    "file": "crates/tools/src/builtin/listing.rs",
    "old": "let omitted = entries.len().saturating_sub(MAX_ENTRIES);",
    "new": "let omitted = 0;",
    "run": "cargo test -p tools --lib builtin::",
    "tests": [
      "capped_counts_nothing_at_the_limit",
      "list_counts_the_rest_of_a_large_folder"
    ]
  },
  {
    "break": "stderr stays in the saved list",
    "file": "crates/tools/src/builtin/listing.rs",
    "old": "output = output.replacen(line, \"\", 1);",
    "new": "output = output.replacen(line, line, 1);",
    "run": "cargo test -p tools --lib builtin::listing",
    "tests": [
      "saved_output_takes_the_lines_of_stderr_out"
    ]
  },
  {
    "break": "a linked worktree is read from the wrong folder",
    "file": "crates/tools/src/builtin/listing.rs",
    "old": "cmd.arg(\"-C\")\n        .arg(folder)",
    "new": "cmd.arg(\"-C\")\n        .arg(\"/\")",
    "run": "cargo test -p tools --lib builtin::listing",
    "tests": [
      "read_folder_works_in_a_linked_worktree"
    ]
  },
  {
    "break": "a depth of zero is accepted",
    "file": "crates/tools/src/builtin/tree.rs",
    "old": "if depth == 0 {",
    "new": "if depth == u64::MAX {",
    "run": "cargo test -p tools --lib builtin::tree",
    "tests": [
      "tree_refuses_a_depth_of_zero"
    ]
  },
  {
    "break": "the type is ignored",
    "file": "crates/tools/src/builtin/find.rs",
    "old": "input.kind.is_none_or(|kind| (kind == Kind::Folder) == *is_folder)",
    "new": "input.kind.is_none_or(|kind| kind == Kind::File || kind == Kind::Folder)",
    "run": "cargo test -p tools --lib builtin::find",
    "tests": [
      "find_keeps_only_the_type_that_was_asked_for"
    ]
  },
  {
    "break": "the type field has another name",
    "file": "crates/tools/src/builtin/find.rs",
    "old": "rename = \"type\"",
    "new": "rename = \"kind\"",
    "run": "cargo test -p tools --lib builtin::find",
    "tests": [
      "find_reads_the_type_field"
    ]
  },
  {
    "break": "a pattern with a slash finds nothing without a word",
    "file": "crates/tools/src/builtin/find.rs",
    "old": "if input.pattern.contains('/') {",
    "new": "if input.pattern.is_empty() {",
    "run": "cargo test -p tools --lib builtin::find",
    "tests": [
      "find_refuses_a_pattern_with_a_slash_and_a_broken_one"
    ]
  },
  {
    "break": "the new tools are not in the schemas",
    "file": "crates/tools/src/lib.rs",
    "old": "        Find::schema(),\n",
    "new": "",
    "run": "cargo test -p tools --test dispatch",
    "tests": [
      "all_schemas_has_exactly_nine_with_distinct_names"
    ]
  },
  {
    "break": "find has no span",
    "file": "crates/tools/src/builtin/find.rs",
    "old": "name = \"tool.find\",",
    "new": "name = \"tool.search\",",
    "run": "cargo test -p tools --test instrumentation",
    "tests": [
      "list_tree_and_find_emit_tool_spans"
    ]
  },
  {
    "break": "the end of a long output is dropped",
    "file": "crates/tools/src/spawn.rs",
    "old": "&s[tail..]\n",
    "new": "\"\"\n",
    "run": "cargo test -p tools --lib spawn::",
    "tests": [
      "truncate_inline_keeps_the_first_and_the_last_half",
      "truncate_inline_keeps_both_ends_of_one_long_line",
      "truncate_inline_multibyte_overflow_does_not_panic"
    ]
  },
  {
    "break": "the marker does not say how much is missing",
    "file": "crates/tools/src/spawn.rs",
    "old": "tail - head,",
    "new": "tail,",
    "run": "cargo test -p tools --lib spawn::",
    "tests": [
      "truncate_inline_without_persist_path_says_how_much_is_missing"
    ]
  },
  {
    "break": "an output at the cap is cut",
    "file": "crates/tools/src/spawn.rs",
    "old": "if s.len() <= MAX_INLINE_OUTPUT {\n        return;",
    "new": "if s.len() < MAX_INLINE_OUTPUT {\n        return;",
    "run": "cargo test -p tools --lib spawn::",
    "tests": [
      "truncate_inline_at_the_cap_is_noop"
    ]
  },
  {
    "break": "the recorded run loses its last line",
    "file": "crates/tools/src/spawn.rs",
    "old": "&s[tail..]\n",
    "new": "\"\"\n",
    "run": "cargo test -p agents --lib a_long_bash_run_records_its_last_line",
    "tests": [
      "a_long_bash_run_records_its_last_line"
    ]
  },
  {
    "break": "what find returns is not recorded",
    "file": "crates/agents/src/attempt.rs",
    "old": "\"grep\" | \"glob\" | \"find\" => {",
    "new": "\"grep\" | \"glob\" => {",
    "run": "cargo test -p agents --lib trace_files_records_what_find_returns",
    "tests": [
      "trace_files_records_what_find_returns"
    ]
  }
]
```

## Phase 5: The conversation

### Design decisions
- `crates/agents/src/conversation.rs` has four types. `Reply` is a model reply without what must not go back. `Conversation` holds the messages. `Older` is what a summary may replace. `ResultText` (`conversation/result.rs`) is a tool result as text.
- `Conversation::add_round` takes the reply and its results together, so a request never stands without its result. When the caller passes too few results, the rest get "This tool did not run." as an error.
- `Older` borrows the conversation until `replace` or `summary_failed` uses it up. Nothing can be added between the choice and the replacement, and an old choice cannot be used twice.
- Exit code, next offset, the count of left-out entries and the path of the saved output are notes. They stand after the text and are never cut.
- Limits: `max_result_chars` first, then `fair_shares` with `max_round_chars` over what is left.
- "Fewer than 6 older messages" does not count the first message, because it stays. So the first summary needs 13 messages.
- A command that was stopped at its time limit is an error result, as in today's loop. A `grep` that failed and found nothing is one too. A red test is not.
- A blank summary counts as a failed one.
- The marker in a cut `bash` result does not suggest a pipe such as `| tail`: the exit code would be the one of `tail`, and a red test would be recorded as green.

### Deviations
- The summary prompt has two sentences more than v4's: do not repeat the task, and carry over the earlier summary. In v4 the summary replaced the task too.
- The model that summarizes also reads the first message, as in v4. The plan names only the older messages, but without the task the model cannot judge what matters.
- Also changed, not in the plan: a section in `crates/agents/CLAUDE.md` and a line in `crates/context/CLAUDE.md`.

### Tradeoffs
- In the text for the summary, each tool input and result is cut to 4,000 characters, start and end, vs sending all of it. v4 used that number for results. After a reply that ended with `ContextFull`, the whole text might not fit into the model.
- The random test has its own few lines of generator vs a new dev-dependency: the plan adds none, and a seed repeats a failure.
- `edit`, `write` and `grep` show absolute paths, as the tools return them, vs shortening them to the worktree. The tools accept both.

### Open questions
- For Phase 6: the API may refuse an assistant message that ends in a `thinking` block, which a cut-off reply can leave. Not checked and not handled, because loopr does not turn thinking on.
- For Phase 6: `add_text` puts "10 rounds are left" into its own block after the last result. The plan says "at the end of the last result". Is that close enough?

### Tests proven to fail

```bite
[
  {
    "break": "an unfinished request stays in the reply",
    "file": "crates/agents/src/conversation.rs",
    "old": "            content.pop();\n",
    "new": "",
    "run": "cargo test -p agents --lib conversation",
    "tests": [
      "conversation_drops_only_the_unfinished_request_of_a_cut_off_reply",
      "conversation_gets_no_message_from_a_reply_with_nothing_left"
    ]
  },
  {
    "break": "blank text goes back to the API",
    "file": "crates/agents/src/conversation.rs",
    "old": "if text.trim().is_empty()));",
    "new": "if text == \"never\"));",
    "run": "cargo test -p agents --lib conversation",
    "tests": [
      "conversation_gets_no_message_from_a_reply_with_nothing_left",
      "conversation_is_always_valid_in_1000_random_ones"
    ]
  },
  {
    "break": "an unknown block is dropped",
    "file": "crates/agents/src/conversation.rs",
    "old": "        content.retain(|block| !matches!(block,",
    "new": "        content.retain(|block| !matches!(block, MessageContent::Other(_)) && !matches!(block,",
    "run": "cargo test -p agents --lib conversation",
    "tests": [
      "conversation_keeps_blocks_that_it_does_not_know"
    ]
  },
  {
    "break": "a missing result counts as a good and empty one",
    "file": "crates/agents/src/conversation.rs",
    "old": "shown.next().unwrap_or_else(|| (NOT_RUN.to_string(), true));",
    "new": "shown.next().unwrap_or_default();",
    "run": "cargo test -p agents --lib conversation",
    "tests": [
      "conversation_request_without_a_result_gets_one_that_says_so"
    ]
  },
  {
    "break": "text goes before the results",
    "file": "crates/agents/src/conversation.rs",
    "old": "last.content.push(MessageContent::Text { text })",
    "new": "last.content.insert(0, MessageContent::Text { text })",
    "run": "cargo test -p agents --lib conversation",
    "tests": [
      "conversation_is_always_valid_in_1000_random_ones"
    ]
  },
  {
    "break": "text always starts a message",
    "file": "crates/agents/src/conversation.rs",
    "old": "Some(last) if matches!(last.role, MessageRole::User) =>",
    "new": "Some(last) if last.content.is_empty() =>",
    "run": "cargo test -p agents --lib conversation",
    "tests": [
      "conversation_text_follows_the_results_or_starts_a_message_after_a_reply",
      "conversation_is_always_valid_in_1000_random_ones"
    ]
  },
  {
    "break": "no limit for one result",
    "file": "crates/agents/src/conversation.rs",
    "old": ".min(limits.max_result_chars)",
    "new": "",
    "run": "cargo test -p agents --lib conversation",
    "tests": [
      "conversation_limits_one_result_and_all_of_a_round"
    ]
  },
  {
    "break": "no limit for a round",
    "file": "crates/agents/src/conversation.rs",
    "old": "fair_shares(&sizes, limits.max_round_chars)",
    "new": "fair_shares(&sizes, limits.max_round_chars * 100)",
    "run": "cargo test -p agents --lib conversation",
    "tests": [
      "conversation_limits_one_result_and_all_of_a_round"
    ]
  },
  {
    "break": "a request is separated from its result",
    "file": "crates/agents/src/conversation.rs",
    "old": ".find(|&at| matches!(self.messages[at].role, MessageRole::Assistant))",
    "new": ".next()",
    "run": "cargo test -p agents --lib conversation",
    "tests": [
      "conversation_that_ends_in_a_reply_keeps_seven_messages",
      "conversation_is_always_valid_in_1000_random_ones"
    ]
  },
  {
    "break": "four older messages are summarized",
    "file": "crates/agents/src/conversation.rs",
    "old": "MIN_OLDER_MESSAGES: usize = 6",
    "new": "MIN_OLDER_MESSAGES: usize = 3",
    "run": "cargo test -p agents --lib conversation",
    "tests": [
      "conversation_is_summarized_from_six_older_messages_on",
      "conversation_failed_summary_removes_long_old_results_and_waits"
    ]
  },
  {
    "break": "the summary before stays",
    "file": "crates/agents/src/conversation.rs",
    "old": "Some(at) => first[at] = block,",
    "new": "Some(_) => first.push(block),",
    "run": "cargo test -p agents --lib conversation",
    "tests": [
      "conversation_summary_reads_the_task_the_older_messages_and_the_summary_before",
      "conversation_is_always_valid_in_1000_random_ones"
    ]
  },
  {
    "break": "a tool error reads like a good result",
    "file": "crates/agents/src/conversation.rs",
    "old": "if *is_error { \"tool error\" }",
    "new": "if *is_error { \"tool result\" }",
    "run": "cargo test -p agents --lib conversation",
    "tests": [
      "conversation_summary_reads_the_task_the_older_messages_and_the_summary_before"
    ]
  },
  {
    "break": "the next summary is asked for at once",
    "file": "crates/agents/src/conversation.rs",
    "old": "conversation.wait_until = conversation.messages.len() + MIN_OLDER_MESSAGES;",
    "new": "conversation.wait_until = 0;",
    "run": "cargo test -p agents --lib conversation",
    "tests": [
      "conversation_failed_summary_removes_long_old_results_and_waits"
    ]
  },
  {
    "break": "a result of 200 characters is removed",
    "file": "crates/agents/src/conversation.rs",
    "old": "content.chars().count() > SMALL_RESULT_CHARS",
    "new": "content.chars().count() >= SMALL_RESULT_CHARS",
    "run": "cargo test -p agents --lib conversation",
    "tests": [
      "conversation_failed_summary_removes_long_old_results_and_waits"
    ]
  },
  {
    "break": "the prompt has other words",
    "file": "crates/agents/src/conversation.rs",
    "old": "You are a context compactor.",
    "new": "You summarize.",
    "run": "cargo test -p agents --lib conversation",
    "tests": [
      "conversation_summary_prompt_can_be_told_apart_in_the_trace"
    ]
  },
  {
    "break": "the model sees JSON",
    "file": "crates/agents/src/conversation/result.rs",
    "old": "let text = match tool {",
    "new": "let text = match tool.strip_suffix('!').unwrap_or_default() {",
    "run": "cargo test -p agents --lib conversation",
    "tests": [
      "conversation_shows_each_real_tool_as_plain_text",
      "conversation_shows_both_ends_of_a_long_command_and_where_the_rest_is",
      "conversation_grep_error_is_not_an_empty_search"
    ]
  },
  {
    "break": "the next offset is one too high",
    "file": "crates/agents/src/conversation/result.rs",
    "old": "let next = offset + shown;",
    "new": "let next = offset + shown + 1;",
    "run": "cargo test -p agents --lib conversation",
    "tests": [
      "conversation_read_says_which_lines_it_shows",
      "conversation_cut_keeps_the_notes_and_says_how_to_see_the_rest"
    ]
  },
  {
    "break": "a stopped command counts as good",
    "file": "crates/agents/src/conversation/result.rs",
    "old": "is_error: bash.timed_out,",
    "new": "is_error: false,",
    "run": "cargo test -p agents --lib conversation",
    "tests": [
      "conversation_red_command_is_no_failure_and_a_stopped_one_is"
    ]
  },
  {
    "break": "a grep error reads like no matches",
    "file": "crates/agents/src/conversation/result.rs",
    "old": "let is_error = grep.exit_code < 0 || (grep.exit_code > 1 && grep.matches.is_empty());",
    "new": "let is_error = false;",
    "run": "cargo test -p agents --lib conversation",
    "tests": [
      "conversation_grep_error_is_not_an_empty_search"
    ]
  },
  {
    "break": "the count of the rest is not shown",
    "file": "crates/agents/src/conversation/result.rs",
    "old": "format!(\"{omitted} more are not shown\")",
    "new": "\"more are not shown\".to_string()",
    "run": "cargo test -p agents --lib conversation",
    "tests": [
      "conversation_lists_say_how_much_is_left_out"
    ]
  },
  {
    "break": "the notes are lost",
    "file": "crates/agents/src/conversation/result.rs",
    "old": "            text.push_str(note);\n",
    "new": "",
    "run": "cargo test -p agents --lib conversation",
    "tests": [
      "conversation_cut_keeps_the_notes_and_says_how_to_see_the_rest",
      "conversation_red_command_is_no_failure_and_a_stopped_one_is"
    ]
  },
  {
    "break": "unknown output is hidden",
    "file": "crates/agents/src/conversation/result.rs",
    "old": "            Self::plain(output)\n",
    "new": "            Self::plain(\"\")\n",
    "run": "cargo test -p agents --lib conversation",
    "tests": [
      "conversation_unknown_output_is_shown_as_it_is"
    ]
  },
  {
    "break": "a text at the limit is cut",
    "file": "crates/context/src/cut.rs",
    "old": "if chars <= keep {",
    "new": "if chars < keep {",
    "run": "cargo test -p context --lib cut::",
    "tests": [
      "text_at_the_limit_is_whole_and_one_over_it_is_cut"
    ]
  },
  {
    "break": "the end is one character short",
    "file": "crates/context/src/cut.rs",
    "old": "let tail = keep - head;",
    "new": "let tail = (keep - head).saturating_sub(1);",
    "run": "cargo test -p context --lib cut::",
    "tests": [
      "text_at_the_limit_is_whole_and_one_over_it_is_cut",
      "text_is_cut_between_characters_not_bytes"
    ]
  },
  {
    "break": "the hint is left out",
    "file": "crates/context/src/cut.rs",
    "old": "format!(\". {how}\")",
    "new": "String::new()",
    "run": "cargo test -p context --lib cut::",
    "tests": [
      "marker_says_how_to_see_the_rest"
    ]
  },
  {
    "break": "one line gets the hint for many",
    "file": "crates/context/src/cut.rs",
    "old": "if lines > 1 {",
    "new": "if lines > 0 {",
    "run": "cargo test -p context --lib cut::",
    "tests": [
      "how_to_read_depends_on_the_number_of_lines"
    ]
  },
  {
    "break": "what a small one leaves over is lost",
    "file": "crates/context/src/cut.rs",
    "old": "        waiting -= 1;",
    "new": "        waiting = waiting.max(1);",
    "run": "cargo test -p context --lib cut::",
    "tests": [
      "small_sizes_leave_their_room_to_the_big_ones"
    ]
  }
]
```
