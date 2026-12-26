# Implementation notes: See everything loopr does, and survive a reply that is too long

Planning doc: `docs/plan/2026-12-25-full-visibility-and-reply-limit.md`

## Phase 1: The trace file and every model call

### Design decisions
- The writer cannot fail to construct: `crates/telemetry/src/trace.rs:Trace::new`. The file is opened with the first line, and again after a failed one. So a trace that cannot be written never stops the daemon.
- A write that fails halfway is cut back to the old end of the file: `Trace::write`. Otherwise the next good line would be glued to half a line.
- The `lost` line and the line after it go out in one write: `Trace::write`. The count is reset only when both are on disk.
- `call` lines have `data.event` (`request` | `reply`) and `data.call`, a number that counts up within the process: `crates/llm/src/anthropic/exchange.rs:ReplyLine`. A reply line is always written, with `outcome` `ok` | `retryable` | `fatal`, and `error` as text.
- The request body in the trace is parsed from the bytes that go out: `AnthropicClient::exchange`. Building it from the struct again would show the temperature 0.3 as 0.30000001192092896.
- One function per role builds its context: `crates/loopr/src/daemon/context/calls.rs`. Both Director sites use the same one.
- `iteration` is 0 before the first turn. A re-prompt inside a turn keeps the number. The reviewer has one turn. The decomposer sets 1, and 2 for its retry.
- `attempt` is the number in the branch name (`Worktree::seq`, `worktree::parse_branch`), not `Work.attempt_count`.

### Deviations
- `build_context` takes the `Arc<Trace>` as a parameter, and `run_active_daemon` builds it: tests give it a path in their own target. The run directory of the test daemons is under the real home folder, with fixed ids, so they would all write to one file there.
- The implementer's and the reviewer's contexts are still built right before the agent runs, not at the start of the task. The lines that need them earlier come in Phase 2. The implementer's attempt number is known only after the worktree exists.
- `parse_retry_after`, `request_id_header` and `reqwest_err_to_llm_error` moved to `exchange.rs` with the HTTP code, and the three tests of the first two with them. Same tests, same assertions.

### Tradeoffs
- The timeout test pauses the test clock (`tokio` feature `test-util`, dev only) vs a config key for the timeout: no new setting for the sake of a test.
- `tests/trace_calls.rs` uses a scripted model that records a line per call vs a mock server: it checks the contexts of all roles through a real Plan. The HTTP side is checked in `crates/llm/tests/trace.rs`.

### Open questions
- None.

### Tests proven to fail

```bite
[
  {
    "break": "a line loses its ids",
    "file": "crates/telemetry/src/trace.rs",
    "old": "Line { ts, kind, ids, data }",
    "new": "Line { ts, kind, ids: TraceIds::default(), data }",
    "run": "cargo test -p telemetry --lib trace::",
    "tests": [
      "trace_line_has_the_envelope_and_the_data"
    ]
  },
  {
    "break": "others can read the trace",
    "file": "crates/telemetry/src/trace.rs",
    "old": "0o600",
    "new": "0o644",
    "run": "cargo test -p telemetry --lib trace::",
    "tests": [
      "trace_file_is_readable_by_the_owner_only"
    ]
  },
  {
    "break": "lines are not ended",
    "file": "crates/telemetry/src/trace.rs",
    "old": "buf.push(b'\\n');",
    "new": "buf.push(b' ');",
    "run": "cargo test -p telemetry --lib trace::",
    "tests": [
      "trace_lines_from_many_threads_stay_whole"
    ]
  },
  {
    "break": "only the last lost line is counted",
    "file": "crates/telemetry/src/trace.rs",
    "old": "state.lost += 1;",
    "new": "state.lost = 1;",
    "run": "cargo test -p telemetry --lib trace::",
    "tests": [
      "trace_lines_that_failed_are_counted_before_the_next_one"
    ]
  },
  {
    "break": "only the last lost line is counted, seen from the client",
    "file": "crates/telemetry/src/trace.rs",
    "old": "state.lost += 1;",
    "new": "state.lost = 1;",
    "run": "cargo test -p llm --test trace",
    "tests": [
      "line_that_cannot_be_written_leads_to_a_lost_line"
    ]
  },
  {
    "break": "the turn is not stored",
    "file": "crates/llm/src/call.rs",
    "old": "iteration.store(iteration,",
    "new": "iteration.store(0,",
    "run": "cargo test -p llm --lib",
    "tests": [
      "iteration_set_inside_the_scope_is_seen_by_the_clone_outside"
    ]
  },
  {
    "break": "a line does not say which attempt it is",
    "file": "crates/llm/src/call.rs",
    "old": "attempt: self.attempt,",
    "new": "attempt: None,",
    "run": "cargo test -p llm --test trace",
    "tests": [
      "works_that_run_at_once_keep_their_own_ids"
    ]
  },
  {
    "break": "a call that got no reply is not recorded",
    "file": "crates/llm/src/anthropic/exchange.rs",
    "old": "line.write(None, None, err_outcome(&err), Some(detail));",
    "new": "drop((line, detail));",
    "run": "cargo test -p llm --test trace",
    "tests": [
      "timeout_is_traced_without_a_status"
    ]
  },
  {
    "break": "a reply that is an error is not recorded",
    "file": "crates/llm/src/anthropic/exchange.rs",
    "old": "Err(e) => line.write(head, Some(&bytes), err_outcome(e), Some(e.to_string())),",
    "new": "Err(_) => {}",
    "run": "cargo test -p llm --test trace",
    "tests": [
      "cut_off_reply_keeps_its_text_in_the_trace",
      "server_error_is_traced_with_status_and_body"
    ]
  },
  {
    "break": "the body of a good reply is not recorded",
    "file": "crates/llm/src/anthropic/exchange.rs",
    "old": "line.write(head, Some(&bytes), \"ok\", None)",
    "new": "line.write(head, None, \"ok\", None)",
    "run": "cargo test -p llm --test trace",
    "tests": [
      "good_reply_is_traced_with_its_request",
      "tool_call_is_traced_like_a_free_call",
      "bodies_over_100_kb_are_whole_and_the_key_is_nowhere"
    ]
  },
  {
    "break": "the request line is not written before the request",
    "file": "crates/llm/src/anthropic/exchange.rs",
    "old": "        context.record(\n            CALL_KIND,\n            json!({ \"event\": \"request\"",
    "new": "        CallContext::default().record(\n            CALL_KIND,\n            json!({ \"event\": \"request\"",
    "run": "cargo test -p llm --test trace",
    "tests": [
      "request_line_is_on_disk_before_the_request_arrives"
    ]
  },
  {
    "break": "a body that is not JSON is dropped",
    "file": "crates/llm/src/anthropic/exchange.rs",
    "old": "unwrap_or_else(|_| Value::String(String::from_utf8_lossy(bytes).into_owned()))",
    "new": "unwrap_or(Value::Null)",
    "run": "cargo test -p llm --lib",
    "tests": [
      "body_that_is_not_json_is_kept_as_text"
    ]
  },
  {
    "break": "a body that is not JSON is dropped, seen from the client",
    "file": "crates/llm/src/anthropic/exchange.rs",
    "old": "unwrap_or_else(|_| Value::String(String::from_utf8_lossy(bytes).into_owned()))",
    "new": "unwrap_or(Value::Null)",
    "run": "cargo test -p llm --test trace",
    "tests": [
      "body_that_is_not_json_is_traced_as_text"
    ]
  },
  {
    "break": "the retry-after header is not found",
    "file": "crates/llm/src/anthropic/exchange.rs",
    "old": "headers.get(\"retry-after\")?",
    "new": "headers.get(\"x-retry-after\")?",
    "run": "cargo test -p llm --lib",
    "tests": [
      "parse_retry_after_reads_integer_seconds"
    ]
  },
  {
    "break": "garbage in retry-after counts as 0",
    "file": "crates/llm/src/anthropic/exchange.rs",
    "old": ".parse::<u64>().ok()",
    "new": ".parse::<u64>().ok().or(Some(0))",
    "run": "cargo test -p llm --lib",
    "tests": [
      "parse_retry_after_absent_or_garbage_is_none"
    ]
  },
  {
    "break": "the request-id header is not read",
    "file": "crates/llm/src/anthropic/exchange.rs",
    "old": ".get(\"request-id\")",
    "new": ".get(\"x-other-id\")",
    "run": "cargo test -p llm --lib",
    "tests": [
      "request_id_prefers_request_id_then_x_request_id"
    ]
  },
  {
    "break": "the implementer does not say its attempt",
    "file": "crates/loopr/src/daemon/context/calls.rs",
    "old": "attempt: Some(worktree.seq()),",
    "new": "attempt: None,",
    "run": "cargo test -p loopr --test trace_calls",
    "tests": [
      "trace_names_the_role_and_ids_of_every_call_of_a_plan"
    ]
  },
  {
    "break": "the reviewer does not name the Bundle",
    "file": "crates/loopr/src/daemon/context/calls.rs",
    "old": "bundle_id: Some(bundle.id.to_string()),",
    "new": "bundle_id: None,",
    "run": "cargo test -p loopr --test trace_calls",
    "tests": [
      "trace_names_the_role_and_ids_of_every_call_of_a_plan"
    ]
  },
  {
    "break": "the implementer stays on turn 1",
    "file": "crates/agents/src/implementer.rs",
    "old": "CallContext::begin_iteration(iteration);",
    "new": "CallContext::begin_iteration(1);",
    "run": "cargo test -p loopr --test trace_calls",
    "tests": [
      "trace_names_the_role_and_ids_of_every_call_of_a_plan"
    ]
  },
  {
    "break": "the reviewer sets no turn",
    "file": "crates/agents/src/reviewer.rs",
    "old": "    CallContext::begin_iteration(1);\n",
    "new": "    CallContext::begin_iteration(0);\n",
    "run": "cargo test -p loopr --test trace_calls",
    "tests": [
      "trace_names_the_role_and_ids_of_every_call_of_a_plan"
    ]
  },
  {
    "break": "the Director of a restart has no Plan",
    "file": "crates/loopr/src/daemon/startup.rs",
    "old": "ctx.director_call(&plan_id);",
    "new": "llm::CallContext { plan_id: None, ..ctx.director_call(&plan_id) };",
    "run": "cargo test -p loopr --test trace_calls",
    "tests": [
      "trace_names_the_director_that_a_restart_brings_back"
    ]
  },
  {
    "break": "the forked daemon ignores the level",
    "file": "crates/loopr/src/daemon.rs",
    "old": "run_grandchild(target.to_path_buf(), accept_corruption, log_directive)",
    "new": "run_grandchild(target.to_path_buf(), accept_corruption, \"info\")",
    "run": "cargo test -p loopr --test daemon log_level",
    "tests": [
      "log_level_flag_reaches_the_background_daemon"
    ]
  },
  {
    "break": "the foreground daemon ignores the level",
    "file": "crates/loopr/src/lib.rs",
    "old": "daemon_main(effective, *accept_corruption, &directive)",
    "new": "daemon_main(effective, *accept_corruption, \"info\")",
    "run": "cargo test -p loopr --test daemon log_level",
    "tests": [
      "log_level_flag_reaches_the_foreground_daemon"
    ]
  },
  {
    "break": "an auto-started daemon ignores the level",
    "file": "crates/loopr/src/daemon.rs",
    "old": "ensure_daemon(target, false, log_directive)",
    "new": "ensure_daemon(target, false, \"info\")",
    "run": "cargo test -p loopr --test daemon log_level",
    "tests": [
      "log_level_flag_reaches_the_daemon_that_a_command_starts"
    ]
  },
  {
    "break": "debug is the default level",
    "file": "crates/loopr/src/lib.rs",
    "old": "unwrap_or_else(|| \"info\".to_string())",
    "new": "unwrap_or_else(|| \"debug\".to_string())",
    "run": "cargo test -p loopr --test daemon log_level",
    "tests": [
      "log_level_without_the_flag_is_info_for_the_daemon"
    ]
  }
]
```
