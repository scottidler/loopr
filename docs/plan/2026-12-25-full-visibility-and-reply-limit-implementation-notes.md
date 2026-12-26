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

## Phase 2: What goes into and out of each stage

### Design decisions
- One type writes both lines: `crates/llm/src/stage.rs:StageRun`. Dropping it without an end writes the output line too, so a new early return cannot lose it. All five stages use it.
- Shape of a `stage` line: `data.stage`, `data.event` (`input` | `output`), `data.input` or `data.output` as an object with named parts, and `data.try` for the integrator. The output line adds `data.outcome` (`ok` | `error` | `panic` | `stopped`) and `data.error`. `stopped` is a task that was aborted from outside, for example by `work override`.
- An output line can hold both parts and an error: a Director iteration that ends in `need_help` keeps its actions, and a failed integration keeps its `CheckRun` rows.
- The implementer's input line is written right before the agent starts, when the branch, the feedback and the carry are known. If the attempt ends before that, the line holds what was known by then.
- The implement stage starts right after the Work went `InProgress`, so a failed `git rev-parse` or run directory leaves its lines too.
- A Director iteration that finds the goal done leaves a pair without a state, with `goal_done`: `crates/agents/src/director/stage.rs:DirectorSession::run_once`. The counter now goes up before the reconcile sweep, so an error in the sweep is recorded under its own iteration.
- A panic in decompose, direct or integrate is recorded with its message and then goes on, as before.
- `check` lines are written by `ProductionCheckRunner::run` when each check ends: a later check that hangs does not lose the earlier ones. `data.output_file` is the file with the whole output.
- The files of a review's checks go to `<run directory>/bundle/<bundle id>/`, beside the implementer's `work/<work id>/`: `crates/loopr/src/daemon/context/stages.rs:check_output_dir`.
- The names of the removed variables are collected once at daemon start: `crates/loopr/src/daemon/env.rs`.

### Deviations
- The integrate output holds the `CheckRun` rows that this try stored, not all rows of the Bundle: with all rows, a second try would show the runs of the first as its own.
- `panic_message` moved from `loopr` to `llm`, because the `agents` crate needs it for the Director as well.

### Tradeoffs
- `StageRun` sits in `llm`, beside `CallContext`, and not in `telemetry`: it needs the context, and both `agents` and `loopr` see `llm`.
- The daemon tests write check output under the real run directory (and delete it) vs setting `XDG_DATA_HOME` inside the test process: the other daemon tests already do it, and changing the environment while other tests run is not safe.

### Open questions
- `LaneRouter::spawn` strips variables by the rule of names only. With an `llm.api-key-env` that does not match it, such as `MY_KEY`, agent commands and reviewer checks still get the key. The default name matches. Not changed here: the plan covers the validation commands.
- A Director in the middle of an iteration misses the shutdown signal (`notify_waiters` reaches only those who wait), sleeps on, and is aborted after the 30 seconds of the drain. Found while testing, older than this plan, not changed.

### Tests proven to fail

```bite
[
  {
    "break": "the input line is not written",
    "file": "crates/llm/src/stage.rs",
    "old": "self.record(\"input\", json!({ \"input\": input }));",
    "new": "drop(input);",
    "run": "cargo test -p llm --lib stage::",
    "tests": [
      "stage_that_ends_well_leaves_its_input_and_its_output",
      "stage_that_fails_before_it_starts_leaves_both_lines",
      "stage_that_is_dropped_says_that_it_was_stopped",
      "stage_that_panics_keeps_the_message_and_goes_on_panicking",
      "stage_that_is_dropped_by_a_panic_says_so"
    ]
  },
  {
    "break": "the input does not say what was carried",
    "file": "crates/loopr/src/daemon/context.rs",
    "old": "        stage.input(\"prior_work\", &state.prior_work);\n",
    "new": "",
    "run": "cargo test -p loopr --test trace_stages with_a_retry",
    "tests": ["trace_stage_shows_what_went_into_and_out_of_a_plan_with_a_retry"]
  },
  {
    "break": "validation commands get the whole environment of the daemon",
    "file": "crates/loopr/src/daemon/context/integration.rs",
    "old": "removed_env: self.removed_env.clone(),",
    "new": "removed_env: Vec::new(),",
    "run": "cargo test -p loopr --test trace_stages with_a_retry",
    "tests": ["trace_stage_shows_what_went_into_and_out_of_a_plan_with_a_retry"]
  },
  {
    "break": "a panic loses its message",
    "file": "crates/llm/src/stage.rs",
    "old": "Err(panic) => self.end(\"panic\", Some(panic_message(&**panic))),",
    "new": "Err(_) => self.end(\"panic\", Some(String::new())),",
    "run": "cargo test -p loopr --test trace_stages an_agent_panics",
    "tests": ["trace_stage_ends_when_an_agent_panics"]
  },
  {
    "break": "the error of the decomposer is lost",
    "file": "crates/loopr/src/transport/handler.rs",
    "old": "stage.fail(&e);",
    "new": "stage.fail(\"\");",
    "run": "cargo test -p loopr --test trace_stages an_agent_fails",
    "tests": ["trace_stage_ends_when_an_agent_fails"]
  },
  {
    "break": "the Director's actions are not recorded",
    "file": "crates/agents/src/director.rs",
    "old": "        stage.output(\"actions\", &actions);\n",
    "new": "",
    "run": "cargo test -p loopr --test trace_stages gives_up",
    "tests": ["trace_stage_of_a_director_that_gives_up_holds_its_action_and_the_error"]
  },
  {
    "break": "a stopped stage passes for a good one",
    "file": "crates/llm/src/stage.rs",
    "old": "self.end(\"stopped\",",
    "new": "self.end(\"ok\",",
    "run": "cargo test -p loopr --test trace_stages task_is_stopped",
    "tests": ["trace_stage_ends_when_the_task_is_stopped"]
  },
  {
    "break": "a worktree that cannot be made is not recorded",
    "file": "crates/loopr/src/daemon/context.rs",
    "old": "                stage.fail(format!(\"the worktree could not be created: {e}\"));\n",
    "new": "",
    "run": "cargo test -p loopr --test trace_stages the_worktree_cannot",
    "tests": ["trace_stage_ends_when_the_worktree_cannot_be_made"]
  },
  {
    "break": "a carry that failed is not recorded",
    "file": "crates/loopr/src/daemon/context.rs",
    "old": "                stage.fail(&reason);\n",
    "new": "",
    "run": "cargo test -p loopr --test trace_stages cannot_be_carried",
    "tests": ["trace_stage_ends_when_the_prior_work_cannot_be_carried"]
  },
  {
    "break": "the end of a review is not recorded",
    "file": "crates/loopr/src/daemon/context.rs",
    "old": "stage.finish(\"verdict\", &reviewer_result);",
    "new": "let _ = &reviewer_result;",
    "run": "cargo test -p loopr --test trace_stages the_checkout_cannot",
    "tests": ["trace_stage_ends_when_the_checkout_cannot_be_made"]
  },
  {
    "break": "the tries are not counted from 1",
    "file": "crates/loopr/src/daemon/context/integration.rs",
    "old": "attempt as u32 + 1)",
    "new": "attempt as u32 + 2)",
    "run": "cargo test -p loopr --test trace_stages each_try",
    "tests": ["trace_stage_has_one_pair_for_each_try_of_the_integrator"]
  },
  {
    "break": "whole check output goes to the temp folder",
    "file": "crates/loopr/src/daemon/context.rs",
    "old": "                    self.check_output_dir(&bundle),\n",
    "new": "                    None,\n",
    "run": "cargo test -p loopr --test trace_stages long_output",
    "tests": ["trace_stage_check_with_a_long_output_names_a_file_in_the_run_directory"]
  },
  {
    "break": "the rule of names is not applied",
    "file": "crates/loopr/src/daemon/env.rs",
    "old": "tools::env::is_denied(name)",
    "new": "name.is_empty()",
    "run": "cargo test -p loopr --lib env::",
    "tests": ["validation_loses_secrets_and_the_configured_key"]
  },
  {
    "break": "the integrator removes nothing",
    "file": "crates/integrator/src/validation.rs",
    "old": "command.env_remove(name);",
    "new": "let _ = name;",
    "run": "cargo test -p integrator --test validation_wiring validation_env",
    "tests": ["validation_env_lacks_the_removed_variables_and_keeps_the_others"]
  }
]
```
