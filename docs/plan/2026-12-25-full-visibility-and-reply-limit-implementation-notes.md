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

## Phase 3: Tools, files, and the edits of a failed attempt

### Design decisions
- The daemon owns the end of an attempt: `crates/agents/src/attempt.rs`. `AttemptFiles::begin` takes the start snapshot after the carry, `run_implementer` writes to it through `&mut`, and `finish_attempt` writes the `attempt` line and commits. The daemon keeps `AttemptFiles`, so all of it also works after a panic.
- `finish_attempt` returns `Option<KeptAttempt>`, `None` with a Bundle. It runs in `spawn_implementer_for_work` before any transition to `Blocked`. Fields: `branch`, `base_commit`, `head_commit`, `left_out`, `changed`, `equals_base`, `not_kept`.
- `changed` and `equals_base` do not count the paths in `left_out`: those are not in the commit, so the next attempt cannot get them. An attempt that only wrote out of scope has `changed: false`. When a snapshot failed, `changed` is `true` and `equals_base` `false`.
- `head_commit` is the HEAD of the worktree. `not_kept` holds the reason when a commit failed or went over a limit. `head_commit` then still names the commits that the agent made itself.
- One place closes a turn: `AttemptFiles::end_turn`. It is called before the next turn begins, before `force_propose`, when `run_implementer` returns, and by `finish_attempt` for a turn that a panic left open.
- A snapshot that fails gives a line without lists and with `error`. The next turn is then compared with the last snapshot that worked: `AttemptFiles::end_turn`.
- The patch comes from `git diff <base>` with a copy of the worktree's index: `crates/agents/src/changes/patch.rs`. New files are announced to the copy only. It is made with `--binary`, so `git apply` brings the whole tree back.
- A file counts as large when its content now or in the base is over 1 MiB: a deletion would print the old content.
- Paths go into the index with `git update-index`, not `git add`: `crates/agents/src/attempt/keep.rs:commit`. `git add` refuses a path that is already gone from the index. A new file that was staged and then deleted is taken out of the list before the commit, because `--only` would refuse all paths.
- The harness's store `.loopr/taskstore/` is in no list, not in the patch and not in `left_out`.
- `tool` lines hold `action`, `result`, `output`, `duration_ms`. `result` is `tool_output` | `committed` | `nothing_to_commit` | `bundle_created` | `done` | `need_help` | `error` | `dispatch_error`. The action of a forced Bundle is `{"type":"force_propose"}`.
- The `attempt` line holds the file lists, `outcome` (`bundle` | `error` | `panic`), `reason`, `branch`, `base_commit`, `head_commit`, `left_out`, `not_kept`, `patch`, `large_files` and `patch_error`.

### Deviations
- `run_implementer` has a fourth parameter, `&mut AttemptFiles`. A return value would be lost in a panic.
- The limits of `force_propose` moved to one function that both use, `implementer.rs:over_commit_limit`. The message of `force_propose` is the same as before.
- `grep` names no file when it searches a single one. The searched file is listed as `matched` then.
- The two tests that pinned the commit of `need_help` now say that it commits nothing by itself. The test of its clean tree is part of `kept_attempt_says_whether_anything_changed_and_what_is_left`.

### Tradeoffs
- A second hash of the changed files at the end of an attempt vs reusing the one of the last turn: a command that the agent left running can still write.
- The patch has no size limit in total, only per file. A Work that leaves many small files that git does not ignore writes a large line. The plan says that the trace is never cut.
- A file that becomes ignored during a turn is listed as deleted, because ignored files are not in a snapshot. Text in the patch that is not UTF-8 is written with replacement characters.
- An attempt that the daemon gives up before the agent starts (no worktree, no carry) has no `attempt` line. The `stage` lines cover it.

### Open questions
- `commit_changes`, `propose_bundle` and `force_propose` still use `git add`, which refuses a path that is staged as deleted. The agent cannot run `git rm`, so nothing is known to reach this. Not changed.

### Tests proven to fail

```bite
[
  {
    "break": "changed files are listed as created",
    "file": "crates/agents/src/changes.rs",
    "old": "lists.changed.push(name(path))",
    "new": "lists.created.push(name(path))",
    "run": "cargo test -p agents --lib changes::",
    "tests": [
      "trace_files_lists_do_not_depend_on_what_is_committed",
      "trace_files_lists_a_file_that_comes_back"
    ]
  },
  {
    "break": "the executable bit is not looked at",
    "file": "crates/agents/src/evidence/snapshot.rs",
    "old": "executable: meta.permissions().mode() & 0o111 != 0",
    "new": "executable: false",
    "run": "cargo test -p agents --lib changes::",
    "tests": [
      "trace_files_lists_a_changed_executable_bit"
    ]
  },
  {
    "break": "the harness's own store counts as the agent's",
    "file": "crates/agents/src/changes.rs",
    "old": "!scope::is_harness_store(&name(path))",
    "new": "!name(path).is_empty()",
    "run": "cargo test -p agents --lib changes::",
    "tests": [
      "trace_files_leaves_out_the_harness_store_and_ignored_files"
    ]
  },
  {
    "break": "a path that only left the index counts as changed",
    "file": "crates/agents/src/changes.rs",
    "old": "restored.push(path.clone());",
    "new": "drop(path.clone());",
    "run": "cargo test -p agents --lib changes::",
    "tests": [
      "trace_files_ignores_a_path_that_only_left_the_index"
    ]
  },
  {
    "break": "new files are not in the patch",
    "file": "crates/agents/src/changes/patch.rs",
    "old": "entry.untracked && matches!",
    "new": "!entry.untracked && matches!",
    "run": "cargo test -p agents --lib changes::",
    "tests": [
      "trace_files_patch_holds_everything_and_leaves_the_index_alone"
    ]
  },
  {
    "break": "large files are in the patch",
    "file": "crates/agents/src/changes/patch.rs",
    "old": "1024 * 1024;",
    "new": "1024 * 1024 * 1024;",
    "run": "cargo test -p agents --lib changes::",
    "tests": [
      "trace_files_patch_names_a_large_file_without_its_content"
    ]
  },
  {
    "break": "a git that fails counts as one that printed nothing",
    "file": "crates/agents/src/changes/git.rs",
    "old": "if !done.status.success() {",
    "new": "if done.status.code().is_none() {",
    "run": "cargo test -p agents --lib changes::",
    "tests": [
      "trace_files_snapshot_without_a_base_is_an_error"
    ]
  },
  {
    "break": "turns leave no line",
    "file": "crates/agents/src/attempt.rs",
    "old": "self.context.record(TURN_KIND, files(&touched, &lists));",
    "new": "drop((touched, lists));",
    "run": "cargo test -p agents --lib attempt::",
    "tests": [
      "trace_files_of_each_turn_and_of_the_attempt",
      "trace_files_has_a_line_for_a_turn_that_ends_in_an_error"
    ]
  },
  {
    "break": "carried edits count as the agent's",
    "file": "crates/agents/src/attempt.rs",
    "old": "let lists = lists(&files.start, &now);",
    "new": "let lists = now.clone().map(|n| n.since(&n)).map(|_| FileLists::default());",
    "run": "cargo test -p agents --lib attempt::",
    "tests": [
      "trace_files_of_each_turn_and_of_the_attempt",
      "kept_attempt_says_whether_anything_changed_and_what_is_left"
    ]
  },
  {
    "break": "a dispatch error passes for a tool error",
    "file": "crates/agents/src/attempt.rs",
    "old": "\"dispatch_error\"",
    "new": "\"error\"",
    "run": "cargo test -p agents --lib attempt::",
    "tests": [
      "trace_files_keeps_an_action_that_ends_in_a_dispatch_error"
    ]
  },
  {
    "break": "the output of a tool is not recorded",
    "file": "crates/agents/src/attempt.rs",
    "old": "\"output\": output,",
    "new": "\"output\": output.is_null(),",
    "run": "cargo test -p agents --lib attempt::",
    "tests": [
      "trace_files_tool_line_holds_the_whole_action_and_output"
    ]
  },
  {
    "break": "a forced Bundle leaves no line",
    "file": "crates/agents/src/implementer.rs",
    "old": "files.force_proposed(&result, started.elapsed());",
    "new": "let _ = started;",
    "run": "cargo test -p agents --lib attempt::",
    "tests": [
      "trace_files_force_propose_has_its_own_tool_line"
    ]
  },
  {
    "break": "a cut list passes for a whole one",
    "file": "crates/agents/src/attempt.rs",
    "old": "touched.matched_partial = found.truncated;",
    "new": "touched.matched_partial = false;",
    "run": "cargo test -p agents --lib attempt::",
    "tests": [
      "trace_files_says_that_a_cut_grep_output_gives_a_partial_list"
    ]
  },
  {
    "break": "the single file is looked for in the output",
    "file": "crates/agents/src/attempt.rs",
    "old": "Some(file) if file.is_file()",
    "new": "Some(file) if file.is_dir()",
    "run": "cargo test -p agents --lib attempt::",
    "tests": [
      "trace_files_names_the_single_file_that_grep_searched"
    ]
  },
  {
    "break": "the notice about a binary file is not read",
    "file": "crates/agents/src/attempt.rs",
    "old": ".strip_prefix(\"grep: \")",
    "new": ".strip_prefix(\"rg: \")",
    "run": "cargo test -p agents --lib attempt::",
    "tests": [
      "trace_files_grep_path_is_read_from_the_line"
    ]
  },
  {
    "break": "left out paths count as a difference from the base",
    "file": "crates/agents/src/attempt.rs",
    "old": "!now.paths().any(|p| counts(&p))",
    "new": "now.paths().next().is_none()",
    "run": "cargo test -p agents --lib attempt::",
    "tests": [
      "kept_attempt_says_whether_anything_changed_and_what_is_left"
    ]
  },
  {
    "break": "a file that was staged and deleted is committed too",
    "file": "crates/agents/src/attempt/keep.rs",
    "old": ".args(&staged)",
    "new": ".args(paths)",
    "run": "cargo test -p agents --lib attempt::",
    "tests": [
      "kept_attempt_commits_deleted_and_staged_files"
    ]
  },
  {
    "break": "the commit has no trailers",
    "file": "crates/agents/src/attempt/keep.rs",
    "old": ".args(commit_ctx.commit_args())",
    "new": ".args([if commit_ctx.gpg_sign { \"--gpg-sign\" } else { \"--no-gpg-sign\" }])",
    "run": "cargo test -p agents --lib attempt::",
    "tests": [
      "kept_attempt_commit_carries_the_trailers_of_the_agent"
    ]
  },
  {
    "break": "need_help commits by itself again",
    "file": "crates/agents/src/dispatch.rs",
    "old": "AgentAction::NeedHelp { reason } => Ok(ActionResult::NeedHelp(reason)),",
    "new": "AgentAction::NeedHelp { reason } => {\n            commit_changes(worktree.path(), &work.files, \"partial\", commit_ctx).await?;\n            Ok(ActionResult::NeedHelp(reason))\n        }",
    "run": "cargo test -p agents --lib need_help",
    "tests": [
      "need_help_returns_the_reason_and_commits_nothing",
      "need_help_escalates_and_leaves_the_edits_to_its_caller"
    ]
  },
  {
    "break": "the edits of a failed attempt are not committed",
    "file": "crates/agents/src/attempt.rs",
    "old": "let commit = if failed {",
    "new": "let commit = if failed && work.files.is_empty() {",
    "run": "cargo test -p loopr --test failed_attempt",
    "tests": [
      "failed_attempt_leaves_its_edits_on_the_branch_whatever_ended_it",
      "failed_attempt_names_what_is_out_of_scope_and_does_not_commit_it"
    ]
  },
  {
    "break": "the hooks of the target run",
    "file": "crates/agents/src/changes/git.rs",
    "old": "core.hooksPath=/dev/null",
    "new": "core.abbrev=40",
    "run": "cargo test -p loopr --test failed_attempt",
    "tests": [
      "failed_attempt_is_kept_against_a_hook_that_refuses"
    ]
  },
  {
    "break": "the limits are not applied",
    "file": "crates/agents/src/attempt/keep.rs",
    "old": "over_commit_limit(worktree, &in_scope, config).await",
    "new": "over_commit_limit(worktree, &[], config).await",
    "run": "cargo test -p loopr --test failed_attempt",
    "tests": [
      "failed_attempt_over_a_limit_is_in_the_trace_only"
    ]
  },
  {
    "break": "the base is given as the head",
    "file": "crates/agents/src/attempt.rs",
    "old": "data[\"head_commit\"] = json!(commit.head);",
    "new": "data[\"head_commit\"] = json!(files.base);",
    "run": "cargo test -p loopr --test failed_attempt",
    "tests": [
      "failed_attempt_that_committed_by_itself_returns_that_commit"
    ]
  }
]
```

## Phase 4: The reader, and no more transcripts

### Design decisions
- Finding, parsing and filtering: `crates/telemetry/src/trace/query.rs` (`find_trace`, `read_trace`, `TraceEntry::matches`). The words of the timeline: `crates/loopr/src/logs/trace.rs` and `logs/trace/events.rs`, because they need to know what a `call` or a `stage` holds.
- `Format` gains `text`, the form for a person. For `logs trace` it is the timeline and the default on a terminal. `json`, the default in a pipe, is the lines unchanged, and `yaml` is one YAML document per line. Every other verb prints YAML for `text`.
- The newest run is the one whose trace file was written last, over all sessions of the target: `find_trace`.
- One model call is one line, placed where its request is, with the outcome of its reply. What went wrong is in capital letters: `REPLY CUT OFF`, `NO REPLY`, `FAILED`, `LOST`, `BROKEN TRACE LINE`, `NO END RECORDED`.
- A cut-off reply is read from `stop_reason`, not from the outcome, so it stays visible when Phase 5 changes the error.
- The two lines of a stage are paired without the turn number, which moves on while the stage runs: `Timeline::new`.
- `--work` keeps `lost` lines and broken lines, which can stand for a line of any Work: `TraceEntry::matches`.
- When the lines are printed unchanged, a broken line is named on stderr and left out of stdout, so that stdout can still be parsed.
- `--full` prints the data of each line below it, with text that has line breaks printed as it reads and control characters spelled out: `logs/trace/whole.rs`.
- Times are in the local time zone. `render` takes the offset as a parameter.

### Deviations
- `redact_paths` and its two tests moved to `crates/agents/src/reviewer/redact.rs`, its one user.
- `Worktree::repo_path` and `TurnLog::outcomes` are deleted: only the transcripts used them. The test of `outcomes` now checks the notes and results of a turn, under a new name.
- `telemetry` is a dev-dependency of `decomposer` now: only its tests use it.
- The decomposer transcript tests are deleted, and the transcript checks in two other tests. Other tests assert the same errors.

### Tradeoffs
- The test of the success criterion copies the daemon's trace into a temporary XDG folder and runs the binary there, vs giving the test daemon that folder: changing the environment while other tests run is not safe.
- It leaves the Director's lines out of the comparison: how often the Director polls depends on the clock.

### Open questions
- None.

### Tests proven to fail

```bite
[
  {
    "break": "line numbers start at 0",
    "file": "crates/telemetry/src/trace/query.rs",
    "old": "TraceEntry::parse(at + 1, raw)",
    "new": "TraceEntry::parse(at, raw)",
    "run": "cargo test -p telemetry --lib trace::query",
    "tests": ["broken_line_keeps_its_number_and_does_not_end_the_reading"]
  },
  {
    "break": "the oldest trace is picked",
    "file": "crates/telemetry/src/trace/query.rs",
    "old": "modified > *at",
    "new": "modified < *at",
    "run": "cargo test -p telemetry --lib trace::query",
    "tests": ["newest_trace_is_picked_over_all_sessions_and_runs_without_one_are_passed_over"]
  },
  {
    "break": "the error does not name the run",
    "file": "crates/telemetry/src/trace/query.rs",
    "old": "searched.push(process);",
    "new": "searched.push(\"\");",
    "run": "cargo test -p telemetry --lib trace::query",
    "tests": ["trace_that_is_not_there_is_an_error_that_names_the_directory"]
  },
  {
    "break": "the work filter drops the lost lines",
    "file": "crates/telemetry/src/trace/query.rs",
    "old": "line[\"work\"] == work || line[\"kind\"] == LOST_KIND",
    "new": "line[\"work\"] == work && line[\"kind\"] != LOST_KIND",
    "run": "cargo test -p telemetry --lib trace::query",
    "tests": ["work_filter_keeps_the_lines_of_the_work_and_what_could_be_one"]
  },
  {
    "break": "the work filter drops the lost lines, seen in the timeline",
    "file": "crates/telemetry/src/trace/query.rs",
    "old": "line[\"work\"] == work || line[\"kind\"] == LOST_KIND",
    "new": "line[\"work\"] == work && line[\"kind\"] != LOST_KIND",
    "run": "cargo test -p loopr --lib logs::trace",
    "tests": ["work_filter_leaves_the_other_work_out_and_keeps_the_lost_lines"]
  },
  {
    "break": "a cut-off reply does not say so",
    "file": "crates/loopr/src/logs/trace/events.rs",
    "old": "\"REPLY CUT OFF at the output limit\".to_string()",
    "new": "\"cut\".to_string()",
    "run": "cargo test -p loopr --lib logs::trace",
    "tests": ["cut_off_reply_and_missing_reply_stand_out_in_the_timeline"]
  },
  {
    "break": "a broken line is not called broken",
    "file": "crates/loopr/src/logs/trace.rs",
    "old": "BROKEN TRACE LINE, not read",
    "new": "skipped",
    "run": "cargo test -p loopr --lib logs::trace",
    "tests": ["broken_line_is_named_and_the_lines_around_it_are_shown"]
  },
  {
    "break": "a stage without an end looks like any other",
    "file": "crates/loopr/src/logs/trace/events.rs",
    "old": "\", NO END RECORDED\"",
    "new": "\"\"",
    "run": "cargo test -p loopr --lib logs::trace",
    "tests": ["stages_that_failed_or_never_ended_say_so"]
  },
  {
    "break": "full cuts text after its first line",
    "file": "crates/loopr/src/logs/trace/whole.rs",
    "old": "for line in text.lines() {",
    "new": "for line in text.lines().take(1) {",
    "run": "cargo test -p loopr --lib logs::trace",
    "tests": ["full_prints_the_request_and_the_reply_whole_and_control_characters_spelled_out"]
  },
  {
    "break": "created files are not listed as created",
    "file": "crates/loopr/src/logs/trace/events.rs",
    "old": "(\"created\", \"created\"),",
    "new": "(\"created\", \"added\"),",
    "run": "cargo test -p loopr --test logs_trace",
    "tests": ["trace_command_shows_exactly_the_calls_tools_and_files_of_the_script"]
  },
  {
    "break": "a broken line is not reported when the lines are printed",
    "file": "crates/loopr/src/logs/trace.rs",
    "old": "is broken and left out",
    "new": "was left out",
    "run": "cargo test -p loopr --test logs_trace",
    "tests": ["newest_run_with_a_trace_is_shown_and_can_be_chosen_and_filtered"]
  },
  {
    "break": "the error names another directory",
    "file": "crates/telemetry/src/trace/query.rs",
    "old": ".join(\"targets\")",
    "new": ".join(\"target\")",
    "run": "cargo test -p loopr --test logs_trace",
    "tests": ["missing_trace_is_an_error_that_names_the_directory"]
  },
  {
    "break": "a denied line is not redacted",
    "file": "crates/agents/src/reviewer/redact.rs",
    "old": "Some(p) => format!(\"[redacted: pattern={p}]\"),",
    "new": "Some(_) => line.to_string(),",
    "run": "cargo test -p agents --lib redact::",
    "tests": ["redact_replaces_lines_matching_pattern"]
  },
  {
    "break": "no patterns redacts everything",
    "file": "crates/agents/src/reviewer/redact.rs",
    "old": "return text.to_string();",
    "new": "return String::new();",
    "run": "cargo test -p agents --lib redact::",
    "tests": ["redact_with_empty_patterns_is_identity"]
  },
  {
    "break": "a note is not kept with its turn",
    "file": "crates/agents/src/implementer/turns.rs",
    "old": "turn.notes.push(text);",
    "new": "drop((turn, text));",
    "run": "cargo test -p agents --lib turns::",
    "tests": ["a_turn_keeps_its_own_notes_and_results"]
  }
]
```

## Phase 5: A cut-off reply does not end the attempt

### Design decisions
- All three loops call the model through one function that returns a cut-off reply as a value, `Reply::Whole` or `Reply::CutOff`: `crates/agents/src/reply.rs:call`. An error could end an attempt again through `?`.
- `LlmError` has its own `Debug`, which prints the size of the text: `crates/llm/src/error.rs`. `DirectorError`, `DecomposerError` and `ImplementerError` hold an `LlmError`, so they are covered too.
- `Truncated.text` is the first text block, the one that a complete reply is read from. It is empty for a cut-off tool call.
- The `outcome` of such a call is `truncated`, in the reply line of the trace and on the call's span. `loopr logs trace` keys on `stop_reason`, so its words are the same.
- The usage of the implementer's calls and the cost check are in one place: `crates/agents/src/implementer/spend.rs:Spend::call`. It returns the reply only after the check.
- The count in the note goes up when an action was dispatched, also when it then failed. Its result in the same prompt says that it failed.
- When all tries of a turn fail and the last one was cut off, the next prompt says that too: `run_turns`.
- `max-tokens` is checked in `Config::load`, after all layers are merged: `LlmConfig::validate`. The message reaches the terminal of `loopr daemon start`.

### Deviations
- The usage of a cut-off call is in `Truncated.usage` only. The old `used` field repeated its output tokens.
- `missing_required_field_fails_loudly` pinned that a partial `llm:` block is refused. It became `missing_fields_take_their_defaults`.

### Tradeoffs
- `run_implementer` boxes the future of its turns vs a higher `recursion_limit`: the extra async functions made rustc stop at its limit in the tests. One allocation per attempt.
- The Director's lifeguard still escalates after `max_parse_failures` turns in which every try failed, and that restarts it, as for malformed replies. One cut-off reply never does.
- A serde error in the request to try again can quote a value of an invalid action, as it does for a complete reply. The reply itself is not sent back.

### Open questions
- None.

### Tests proven to fail

```bite
[
  {
    "break": "Debug prints the reply",
    "file": "crates/llm/src/error.rs",
    "old": ".field(\"text_bytes\", &text.len())",
    "new": ".field(\"text\", text)",
    "run": "cargo test -p llm --lib error::",
    "tests": ["truncated_never_prints_the_reply"]
  },
  {
    "break": "the default is the old one",
    "file": "crates/llm/src/config.rs",
    "old": "max_tokens: 20_000,",
    "new": "max_tokens: 8192,",
    "run": "cargo test -p llm --lib config::",
    "tests": ["default_values"]
  },
  {
    "break": "a partial block is refused",
    "file": "crates/llm/src/config.rs",
    "old": "deny_unknown_fields, default)]",
    "new": "deny_unknown_fields)]",
    "run": "cargo test -p llm --lib config::",
    "tests": ["missing_fields_take_their_defaults"]
  },
  {
    "break": "the limit itself is refused",
    "file": "crates/llm/src/config.rs",
    "old": "if got > MAX_REPLY_TOKENS {",
    "new": "if got >= MAX_REPLY_TOKENS {",
    "run": "cargo test -p llm --lib config::",
    "tests": ["max_tokens_is_valid_from_1_to_the_limit"]
  },
  {
    "break": "the timeout does not follow from the limit",
    "file": "crates/llm/src/anthropic.rs",
    "old": "const TIMEOUT_OUTPUT_TOKENS_PER_SEC: u64 = 40;",
    "new": "const TIMEOUT_OUTPUT_TOKENS_PER_SEC: u64 = 80;",
    "run": "cargo test -p llm --lib anthropic::tests",
    "tests": ["scaled_timeout_grows_with_max_tokens"]
  },
  {
    "break": "the tokens of a cut-off reply are not counted",
    "file": "crates/llm/src/error.rs",
    "old": "LlmError::Truncated { usage, .. } => Some(usage),",
    "new": "LlmError::Truncated { .. } => None,",
    "run": "cargo test -p llm --features stub --lib metered::",
    "tests": ["error_path_records_billed_usage"]
  },
  {
    "break": "the text of a cut-off reply is lost",
    "file": "crates/llm/src/anthropic.rs",
    "old": "        text: text.to_string(),\n        limit: max_tokens,",
    "new": "        text: text.get(..0).unwrap_or_default().to_string(),\n        limit: max_tokens,",
    "run": "cargo test -p llm --test free",
    "tests": ["free_max_tokens_maps_to_truncated"]
  },
  {
    "break": "a cut-off tool call passes for a whole one",
    "file": "crates/llm/src/anthropic.rs",
    "old": "!= Some(\"max_tokens\")",
    "new": "!= Some(\"length\")",
    "run": "cargo test -p llm --test anthropic",
    "tests": ["stop_reason_max_tokens_maps_to_truncated"]
  },
  {
    "break": "the trace calls a cut-off reply fatal",
    "file": "crates/llm/src/anthropic/exchange.rs",
    "old": "=> \"truncated\"",
    "new": "=> \"fatal\"",
    "run": "cargo test -p llm --test trace",
    "tests": ["cut_off_reply_keeps_its_text_in_the_trace"]
  },
  {
    "break": "the config is not checked when it is loaded",
    "file": "crates/loopr/src/config.rs",
    "old": "config.llm.validate().map_err(LooprError::DaemonStartup)?;",
    "new": "",
    "run": "cargo test -p loopr --lib config::",
    "tests": ["llm_max_tokens_out_of_range_is_refused_with_the_key_and_the_reason"]
  },
  {
    "break": "a user file with only max-tokens is skipped",
    "file": "crates/llm/src/config.rs",
    "old": "deny_unknown_fields, default)]",
    "new": "deny_unknown_fields)]",
    "run": "cargo test -p loopr --lib config::",
    "tests": ["llm_block_with_only_max_tokens_loads"]
  },
  {
    "break": "the template names another default",
    "file": "crates/loopr/src/commands/init.rs",
    "old": "max-tokens: 20000",
    "new": "max-tokens: 8192",
    "run": "cargo test -p loopr --lib config::",
    "tests": ["template_names_the_default_and_the_limit_of_max_tokens"]
  },
  {
    "break": "arrays inside the unfinished action are tried",
    "file": "crates/agents/src/parse.rs",
    "old": "        return Err(ParseError::NoCompleteAction);",
    "new": "        return parse_actions(raw).map(|p| p.actions).map_err(|_| ParseError::NoCompleteAction);",
    "run": "cargo test -p agents --lib cut_off_reply",
    "tests": [
      "cut_off_reply_never_yields_an_array_inside_the_unfinished_action",
      "cut_off_reply_without_a_complete_action_is_asked_again_in_the_turn"
    ]
  },
  {
    "break": "the end of the text counts as invalid",
    "file": "crates/agents/src/parse.rs",
    "old": "if !e.is_eof() =>",
    "new": "if e.is_eof() =>",
    "run": "cargo test -p agents --lib cut_off_reply",
    "tests": [
      "cut_off_reply_yields_its_complete_actions_wherever_it_ends",
      "cut_off_reply_without_an_array_or_a_complete_action_is_an_error",
      "cut_off_reply_with_anything_invalid_yields_nothing",
      "cut_off_reply_runs_exactly_its_complete_actions"
    ]
  },
  {
    "break": "the old key is not renamed",
    "file": "crates/agents/src/parse.rs",
    "old": "        rename_top_level_action_keys(&mut object);\n",
    "new": "        let _ = &mut object;\n",
    "run": "cargo test -p agents --lib cut_off_reply",
    "tests": ["cut_off_reply_renames_the_old_key_of_an_action_and_nothing_below"]
  },
  {
    "break": "the request becomes a second user message",
    "file": "crates/agents/src/reply.rs",
    "old": "filter(|m| matches!(m.role, MessageRole::User))",
    "new": "filter(|m| matches!(m.role, MessageRole::Assistant))",
    "run": "cargo test -p agents --lib cut_off_reply",
    "tests": [
      "cut_off_reply_adds_the_request_to_the_last_user_message",
      "cut_off_reply_makes_the_reviewer_ask_again",
      "cut_off_reply_makes_the_director_ask_again_without_a_restart"
    ]
  },
  {
    "break": "a whole reply does not go back",
    "file": "crates/agents/src/reply.rs",
    "old": "messages.push(Message::assistant(text));",
    "new": "drop(text);",
    "run": "cargo test -p agents --lib reply::tests",
    "tests": ["whole_reply_goes_back_with_the_request"]
  },
  {
    "break": "the note is not written",
    "file": "crates/agents/src/implementer.rs",
    "old": "log.note(format_cut_off_note(limit, ran));",
    "new": "let _ = (limit, ran);",
    "run": "cargo test -p agents --lib cut_off_reply",
    "tests": [
      "cut_off_reply_runs_exactly_its_complete_actions",
      "cut_off_reply_after_a_complete_array_runs_it_and_says_so",
      "cut_off_reply_note_counts_what_ran_when_a_correction_ends_the_list"
    ]
  },
  {
    "break": "a turn in which every reply was cut off does not say so",
    "file": "crates/agents/src/implementer.rs",
    "old": "log.note(format_cut_off_note(limit, 0));",
    "new": "let _ = limit;",
    "run": "cargo test -p agents --lib cut_off_reply",
    "tests": ["cut_off_reply_uses_up_the_requeries_and_counts_for_the_lifeguard"]
  },
  {
    "break": "the usage of a cut-off reply is dropped",
    "file": "crates/agents/src/reply.rs",
    "old": "Ok((Reply::CutOff { text, limit }, usage))",
    "new": "Ok((Reply::CutOff { text, limit }, Usage { output_tokens: 0, ..usage }))",
    "run": "cargo test -p agents --lib cut_off_reply",
    "tests": ["cut_off_reply_costs_count_toward_the_cap_of_the_work"]
  },
  {
    "break": "a cut-off verdict ends the review",
    "file": "crates/agents/src/reviewer.rs",
    "old": "Err(ParseError::CutOff(cut_off(*limit)))",
    "new": "return Err(ReviewerError::EscalationNeeded(format!(\"limit {limit}\")))",
    "run": "cargo test -p agents --lib cut_off_reply",
    "tests": [
      "cut_off_reply_makes_the_reviewer_ask_again",
      "cut_off_reply_uses_up_the_requeries_of_the_reviewer"
    ]
  },
  {
    "break": "a cut-off reply of the Director is an error of the session",
    "file": "crates/agents/src/director.rs",
    "old": "Err(DirectorError::Parse(cut_off(*limit)))",
    "new": "return Err(DirectorError::Parse(cut_off(*limit)))",
    "run": "cargo test -p agents --lib cut_off_reply",
    "tests": [
      "cut_off_reply_makes_the_director_ask_again_without_a_restart",
      "cut_off_reply_stays_out_of_the_history_of_the_director"
    ]
  },
  {
    "break": "the message of the error is not the sentence",
    "file": "crates/llm/src/error.rs",
    "old": "#[error(\"the reply was cut off at the limit of {limit} output tokens\")]",
    "new": "#[error(\"truncated: {text} {limit}\")]",
    "run": "cargo test -p decomposer --lib cut_off_reply",
    "tests": ["cut_off_reply_is_named_in_the_retry_without_its_text"]
  }
]
```

## Phase 6: The next attempt starts from the failed one

### Design decisions
- `Work.unfinished_attempt` is set once, before the match on the attempt's result: `crates/loopr/src/daemon/context.rs:spawn_implementer_for_work`. The panic, escalation and error arms all save it with their transition to `Blocked`, so no arm can forget it.
- The record is built in `crates/loopr/src/daemon/context/retry/unfinished.rs:unfinished_attempt`. The reason is stored as the prompt shows it: capped at 2,000 bytes per foreign text, indented, and with the paths that were left out.
- `plan_retry` is now the comparison of the newest Bundle with the unfinished attempt. What the Bundle alone means is in `plan_from_bundle`, unchanged.
- Nothing clears the field. A later Bundle wins by its attempt number.
- "Its last edits could not be kept" is said only when the attempt changed something. When only the carried edits could not be committed, the older `changes` still hold them.
- The implementer's system prompt says that work of an attempt that ended before it proposed can be half done.

### Deviations
- `PriorWork.source` is an enum (`Bundle`, `LastAttempt`, `EarlierAttempt`), not a text: the trace names the Bundle id or the branch, and the prompt says "an earlier attempt" when the last one changed nothing. The doc has only "the last attempt".
- `KeptAttempt` gained `reason`, because `AttemptEnd` is consumed by `finish_attempt`.
- The log line "retry: newest Bundle selected" became two: "retry: newest Bundle read" and "retry: planned".
- The list of conflicting paths goes through `agents::list_paths`, which became public, and is capped now.

### Tradeoffs
- The stored reason is prompt text vs. raw text that is formatted on every retry: stored once, it is capped in the store too.
- The tests start every attempt through `DaemonSpawner::override_work` vs. a whole daemon with a scripted Director: the same writer between two attempts, without polling.

### Open questions
- None.

### Tests proven to fail

```bite
[
  {
    "break": "the failed attempt is not recorded on the Work",
    "file": "crates/loopr/src/daemon/context.rs",
    "old": "work.unfinished_attempt = Some(unfinished_attempt(work.unfinished_attempt.take(), kept));",
    "new": "let _ = unfinished_attempt(work.unfinished_attempt.take(), kept);",
    "run": "cargo test -p loopr --test unfinished_attempt",
    "tests": [
      "unfinished_attempt_hands_its_edits_to_the_next_one",
      "unfinished_attempt_after_a_review_adds_its_reason_and_its_edits",
      "unfinished_attempt_without_edits_does_not_hide_earlier_ones",
      "unfinished_attempt_that_undid_the_carried_edits_leaves_a_clean_start",
      "unfinished_attempt_without_any_changes_still_gives_its_reason",
      "unfinished_attempt_tells_what_it_could_not_hand_over",
      "unfinished_attempt_in_conflict_with_the_base_is_not_carried"
    ]
  },
  {
    "break": "the number of the last failure decides, not the one of the changes",
    "file": "crates/loopr/src/daemon/context/retry.rs",
    "old": "&& attempt_number(&changes.branch_name) > bundle_attempt",
    "new": "&& attempt_number(&unfinished.branch_name) > bundle_attempt",
    "run": "cargo test -p loopr unfinished_attempt_older",
    "tests": ["unfinished_attempt_older_than_a_rejected_bundle_is_not_carried"]
  },
  {
    "break": "the changes win over any Bundle",
    "file": "crates/loopr/src/daemon/context/retry.rs",
    "old": "&& attempt_number(&changes.branch_name) > bundle_attempt",
    "new": "&& attempt_number(&changes.branch_name) != bundle_attempt",
    "run": "cargo test -p loopr --test unfinished_attempt",
    "tests": ["unfinished_attempt_before_a_done_does_not_come_back"]
  },
  {
    "break": "a Bundle always wins",
    "file": "crates/loopr/src/daemon/context/retry.rs",
    "old": "&& attempt_number(&changes.branch_name) > bundle_attempt",
    "new": "&& attempt_number(&changes.branch_name) < bundle_attempt",
    "run": "cargo test -p loopr --lib unfinished_attempt",
    "tests": ["unfinished_attempt_and_bundle_are_compared_by_attempt_number"]
  },
  {
    "break": "a Work without a Bundle gets no reason",
    "file": "crates/loopr/src/daemon/context/retry.rs",
    "old": "feedback: Some(unfinished.reason.clone()),",
    "new": "feedback: None,",
    "run": "cargo test -p loopr --lib unfinished_attempt",
    "tests": ["unfinished_attempt_without_a_bundle_gets_a_plan_of_its_own"]
  },
  {
    "break": "an old row does not load",
    "file": "crates/domain/src/work.rs",
    "old": "    #[serde(default)]\n    pub unfinished_attempt",
    "new": "    #[serde(deserialize_with = \"Option::deserialize\")]\n    pub unfinished_attempt",
    "run": "cargo test -p loopr --test unfinished_attempt old_row",
    "tests": ["unfinished_attempt_is_missing_in_an_old_row_that_still_loads"]
  },
  {
    "break": "an old row does not load",
    "file": "crates/domain/src/work.rs",
    "old": "    #[serde(default)]\n    pub unfinished_attempt",
    "new": "    #[serde(deserialize_with = \"Option::deserialize\")]\n    pub unfinished_attempt",
    "run": "cargo test -p domain --test work unfinished_attempt",
    "tests": ["work_row_without_unfinished_attempt_loads_as_none"]
  },
  {
    "break": "an undone carry is not told from new changes",
    "file": "crates/loopr/src/daemon/context/retry/unfinished.rs",
    "old": "kept.head_commit.filter(|_| !kept.equals_base)",
    "new": "kept.head_commit",
    "run": "cargo test -p loopr --lib unfinished_attempt",
    "tests": ["unfinished_attempt_replaces_the_changes_only_with_changes_of_its_own"]
  },
  {
    "break": "lost edits are not told",
    "file": "crates/loopr/src/daemon/context/retry/unfinished.rs",
    "old": "reason.push_str(&quote(why));",
    "new": "let _ = why;",
    "run": "cargo test -p loopr unfinished_attempt",
    "tests": ["unfinished_attempt_says_when_its_edits_could_not_be_kept"]
  },
  {
    "break": "foreign text is not indented",
    "file": "crates/loopr/src/daemon/context/retry/unfinished.rs",
    "old": "indent(head(text, CAUSE_BYTES).trim_end())",
    "new": "text.to_string()",
    "run": "cargo test -p loopr --lib unfinished_attempt",
    "tests": ["unfinished_attempt_reason_is_capped_and_no_heading_of_the_prompt"]
  },
  {
    "break": "every source reads as the last attempt",
    "file": "crates/context/src/implementer.rs",
    "old": "\"an earlier attempt, which",
    "new": "\"the last attempt, which",
    "run": "cargo test -p context --lib unfinished_attempt",
    "tests": ["user_message_names_an_unfinished_attempt_as_the_source"]
  }
]
```

## Phase 2: fixes from the audit

### Design decisions
- `IntegratorDeps::removed_env`, `DaemonContext.removed_env` and `daemon/env.rs` are gone. Validation commands go through `tools::env::scrubbed`, as every other subprocess does (see "Phase 6: fixes from the audit").

### Deviations
- The unit test of the removed list went with it. `validation_env_lacks_the_removed_variables_and_keeps_the_others` holds the rule of names, and the plan with a retry in `trace_stages.rs` holds the configured name.

### Tradeoffs
- None.

### Open questions
- The one above about `MY_KEY` and `LaneRouter::spawn` is closed: the name is registered.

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
    "tests": [
      "trace_stage_shows_what_went_into_and_out_of_a_plan_with_a_retry"
    ]
  },
  {
    "break": "a panic loses its message",
    "file": "crates/llm/src/stage.rs",
    "old": "Err(panic) => self.end(\"panic\", Some(panic_message(&**panic))),",
    "new": "Err(_) => self.end(\"panic\", Some(String::new())),",
    "run": "cargo test -p loopr --test trace_stages an_agent_panics",
    "tests": [
      "trace_stage_ends_when_an_agent_panics"
    ]
  },
  {
    "break": "the error of the decomposer is lost",
    "file": "crates/loopr/src/transport/handler.rs",
    "old": "stage.fail(&e);",
    "new": "stage.fail(\"\");",
    "run": "cargo test -p loopr --test trace_stages an_agent_fails",
    "tests": [
      "trace_stage_ends_when_an_agent_fails"
    ]
  },
  {
    "break": "the Director's actions are not recorded",
    "file": "crates/agents/src/director.rs",
    "old": "        stage.output(\"actions\", &actions);\n",
    "new": "",
    "run": "cargo test -p loopr --test trace_stages gives_up",
    "tests": [
      "trace_stage_of_a_director_that_gives_up_holds_its_action_and_the_error"
    ]
  },
  {
    "break": "a stopped stage passes for a good one",
    "file": "crates/llm/src/stage.rs",
    "old": "self.end(\"stopped\",",
    "new": "self.end(\"ok\",",
    "run": "cargo test -p loopr --test trace_stages task_is_stopped",
    "tests": [
      "trace_stage_ends_when_the_task_is_stopped"
    ]
  },
  {
    "break": "a worktree that cannot be made is not recorded",
    "file": "crates/loopr/src/daemon/context.rs",
    "old": "                stage.fail(format!(\"the worktree could not be created: {e}\"));\n",
    "new": "",
    "run": "cargo test -p loopr --test trace_stages the_worktree_cannot",
    "tests": [
      "trace_stage_ends_when_the_worktree_cannot_be_made"
    ]
  },
  {
    "break": "a carry that failed is not recorded",
    "file": "crates/loopr/src/daemon/context.rs",
    "old": "                stage.fail(&reason);\n",
    "new": "",
    "run": "cargo test -p loopr --test trace_stages cannot_be_carried",
    "tests": [
      "trace_stage_ends_when_the_prior_work_cannot_be_carried"
    ]
  },
  {
    "break": "the end of a review is not recorded",
    "file": "crates/loopr/src/daemon/context.rs",
    "old": "stage.finish(\"verdict\", &reviewer_result);",
    "new": "let _ = &reviewer_result;",
    "run": "cargo test -p loopr --test trace_stages the_checkout_cannot",
    "tests": [
      "trace_stage_ends_when_the_checkout_cannot_be_made"
    ]
  },
  {
    "break": "the tries are not counted from 1",
    "file": "crates/loopr/src/daemon/context/integration.rs",
    "old": "attempt as u32 + 1)",
    "new": "attempt as u32 + 2)",
    "run": "cargo test -p loopr --test trace_stages each_try",
    "tests": [
      "trace_stage_has_one_pair_for_each_try_of_the_integrator"
    ]
  },
  {
    "break": "whole check output goes to the temp folder",
    "file": "crates/loopr/src/daemon/context.rs",
    "old": "                    self.check_output_dir(&bundle),\n",
    "new": "                    None,\n",
    "run": "cargo test -p loopr --test trace_stages long_output",
    "tests": [
      "trace_stage_check_with_a_long_output_names_a_file_in_the_run_directory"
    ]
  },
  {
    "break": "validation commands get the whole environment of the daemon",
    "file": "crates/integrator/src/validation.rs",
    "old": "let mut command = scrubbed(Command::new(\"sh\"));",
    "new": "let mut command = Command::new(\"sh\");",
    "run": "cargo test -p integrator --test validation_wiring validation_env",
    "tests": [
      "validation_env_lacks_the_removed_variables_and_keeps_the_others"
    ]
  },
  {
    "break": "the configured name of the key is not registered",
    "file": "crates/loopr/src/daemon.rs",
    "old": "    tools::env::register_secret(&config.llm.api_key_env);\n",
    "new": "",
    "run": "cargo test -p loopr --test trace_stages with_a_retry",
    "tests": [
      "trace_stage_shows_what_went_into_and_out_of_a_plan_with_a_retry"
    ]
  }
]
```

## Phase 6: fixes from the audit

### Design decisions
- `crates/tools/src/env.rs` has two public functions. `scrubbed(cmd)` strips a std or a tokio command. `register_secret(name)` adds a name to the rule for the whole process. `build_context` registers `llm.api-key-env` before the first subprocess, so the lanes, `git` and validation all lose it.
- `worktree`, `integrator` and `decomposer` now depend on `tools`, which depends on `telemetry` only. There is no cycle, and `cargo tree -p integrator -e normal` shows no `llm`.
- `crates/loopr/tests/subprocesses.rs` reads the source of every crate and fails on a `Command::new` without `scrubbed`. All of them, by crate:
  - `agents`, scrubbed: `dispatch.rs`, `implementer.rs`, `reviewer.rs`, `evidence/snapshot.rs`, `changes/git.rs`. The last one also serves `attempt/keep.rs` and `changes/patch.rs`.
  - `integrator`, scrubbed: `git.rs`, `validation.rs`.
  - `worktree`, scrubbed: `ops.rs:git_cmd`, which `carry.rs` uses too.
  - `decomposer`, scrubbed: `tree.rs`.
  - `loopr`, scrubbed: `target.rs`, `daemon/git.rs`, `daemon/context.rs`, `daemon/context/checkout.rs`, `daemon/sentinel.rs` (`ps`).
  - `tools`, scrubbed: the `bwrap` probe in `sandbox.rs`.
  - Built for `LaneRouter::spawn`, which strips them after the wrap: `agents/check.rs`, `tools/shell.rs`, `tools/builtin/grep.rs`, and `bwrap_command` in `tools/sandbox.rs`.
  - Not covered: `loopr/build.rs`, which runs at compile time, and two `git config --local` calls inside the `taskstore` library. Only `loopr init` makes those, they run no hook, and the daemon never does.
- The error of a failed `git` in `changes/git.rs` printed the `Debug` form of the command. With removed variables that form is `env -u NAME ...` with every name, and it goes into the next prompt. It prints the arguments only now.
- The hook is `taskstore sync` in `post-checkout`. Run in a scratch repo, it makes `.taskstore/.gitignore`, `.taskstore/.version` and `.taskstore/taskstore.db`. The first hides the third, so `git status` lists the first two.
- An attempt that ended equal to the base has lost nothing, so `lost` is `None` for it, whatever the commit did.

### Deviations
- The two `.taskstore/` files are hidden through `ensure_loopr_excludes` (`.git/info/exclude`), not through `scope.rs`. All the lists come from git, so the snapshots, `left_out`, the patch and a commit without a scope lose them in one place. Two more readers had the same defect and are fixed by it: `Worktree::carry` blocked the Work as `NotClean` after a conflict, and the integrator's `working_tree_dirty` counted them as the operator's files. Exact paths only: a store that the target keeps in `.taskstore/` stays visible.

### Tradeoffs
- Tests register `CARGO_MANIFEST_DIR`, which `cargo test` sets, as the name of the key vs setting a fake key: nothing changes the environment while other tests run.
- Hooks lose tokens they may want, such as a `GITHUB_TOKEN` for `git lfs`, vs a list of allowed hooks: agent commands lose them already. `SSH_AUTH_SOCK`, `PATH`, `HOME`, `GNUPGHOME` and the `GIT_*` variables stay, so identity and signing work.

### Open questions
- A process of the same user can read the environment of the daemon in `/proc`. The rule stops what is inherited, not that.

### Tests proven to fail

```bite
[
  {
    "break": "the failed attempt is not recorded on the Work",
    "file": "crates/loopr/src/daemon/context.rs",
    "old": "work.unfinished_attempt = Some(unfinished_attempt(work.unfinished_attempt.take(), kept));",
    "new": "let _ = unfinished_attempt(work.unfinished_attempt.take(), kept);",
    "run": "cargo test -p loopr --test unfinished_attempt",
    "tests": [
      "unfinished_attempt_hands_its_edits_to_the_next_one",
      "unfinished_attempt_after_a_review_adds_its_reason_and_its_edits",
      "unfinished_attempt_without_edits_does_not_hide_earlier_ones",
      "unfinished_attempt_that_undid_the_carried_edits_leaves_a_clean_start",
      "unfinished_attempt_without_any_changes_still_gives_its_reason",
      "unfinished_attempt_tells_what_it_could_not_hand_over",
      "unfinished_attempt_in_conflict_with_the_base_is_not_carried"
    ]
  },
  {
    "break": "the number of the last failure decides, not the one of the changes",
    "file": "crates/loopr/src/daemon/context/retry.rs",
    "old": "&& attempt_number(&changes.branch_name) > bundle_attempt",
    "new": "&& attempt_number(&unfinished.branch_name) > bundle_attempt",
    "run": "cargo test -p loopr unfinished_attempt_older",
    "tests": [
      "unfinished_attempt_older_than_a_rejected_bundle_is_not_carried"
    ]
  },
  {
    "break": "the changes win over any Bundle",
    "file": "crates/loopr/src/daemon/context/retry.rs",
    "old": "&& attempt_number(&changes.branch_name) > bundle_attempt",
    "new": "&& attempt_number(&changes.branch_name) != bundle_attempt",
    "run": "cargo test -p loopr --test unfinished_attempt",
    "tests": [
      "unfinished_attempt_before_a_done_does_not_come_back"
    ]
  },
  {
    "break": "a Bundle always wins",
    "file": "crates/loopr/src/daemon/context/retry.rs",
    "old": "&& attempt_number(&changes.branch_name) > bundle_attempt",
    "new": "&& attempt_number(&changes.branch_name) < bundle_attempt",
    "run": "cargo test -p loopr --lib unfinished_attempt",
    "tests": [
      "unfinished_attempt_and_bundle_are_compared_by_attempt_number"
    ]
  },
  {
    "break": "a Work without a Bundle gets no reason",
    "file": "crates/loopr/src/daemon/context/retry.rs",
    "old": "feedback: Some(unfinished.reason.clone()),",
    "new": "feedback: None,",
    "run": "cargo test -p loopr --lib unfinished_attempt",
    "tests": [
      "unfinished_attempt_without_a_bundle_gets_a_plan_of_its_own"
    ]
  },
  {
    "break": "an old row does not load",
    "file": "crates/domain/src/work.rs",
    "old": "    #[serde(default)]\n    pub unfinished_attempt",
    "new": "    #[serde(deserialize_with = \"Option::deserialize\")]\n    pub unfinished_attempt",
    "run": "cargo test -p loopr --test unfinished_attempt old_row",
    "tests": [
      "unfinished_attempt_is_missing_in_an_old_row_that_still_loads"
    ]
  },
  {
    "break": "an old row does not load",
    "file": "crates/domain/src/work.rs",
    "old": "    #[serde(default)]\n    pub unfinished_attempt",
    "new": "    #[serde(deserialize_with = \"Option::deserialize\")]\n    pub unfinished_attempt",
    "run": "cargo test -p domain --test work unfinished_attempt",
    "tests": [
      "work_row_without_unfinished_attempt_loads_as_none"
    ]
  },
  {
    "break": "an undone carry is not told from new changes",
    "file": "crates/loopr/src/daemon/context/retry/unfinished.rs",
    "old": "kept.head_commit.filter(|_| !kept.equals_base)",
    "new": "kept.head_commit",
    "run": "cargo test -p loopr --lib unfinished_attempt",
    "tests": [
      "unfinished_attempt_replaces_the_changes_only_with_changes_of_its_own"
    ]
  },
  {
    "break": "lost edits are not told",
    "file": "crates/loopr/src/daemon/context/retry/unfinished.rs",
    "old": "reason.push_str(&quote(why));",
    "new": "let _ = why;",
    "run": "cargo test -p loopr unfinished_attempt",
    "tests": [
      "unfinished_attempt_says_when_its_edits_could_not_be_kept"
    ]
  },
  {
    "break": "foreign text is not indented",
    "file": "crates/loopr/src/daemon/context/retry/unfinished.rs",
    "old": "indent(head(text, CAUSE_BYTES).trim_end())",
    "new": "text.to_string()",
    "run": "cargo test -p loopr --lib unfinished_attempt",
    "tests": [
      "unfinished_attempt_reason_is_capped_and_no_heading_of_the_prompt"
    ]
  },
  {
    "break": "every source reads as the last attempt",
    "file": "crates/context/src/implementer.rs",
    "old": "\"an earlier attempt, which",
    "new": "\"the last attempt, which",
    "run": "cargo test -p context --lib unfinished_attempt",
    "tests": [
      "user_message_names_an_unfinished_attempt_as_the_source"
    ]
  },
  {
    "break": "a failed commit brings an undone carry back",
    "file": "crates/loopr/src/daemon/context/retry/unfinished.rs",
    "old": "!kept.changed || kept.equals_base",
    "new": "!kept.changed",
    "run": "cargo test -p loopr --lib unfinished_attempt",
    "tests": [
      "unfinished_attempt_replaces_the_changes_only_with_changes_of_its_own"
    ]
  },
  {
    "break": "a failed commit brings an undone carry back",
    "file": "crates/loopr/src/daemon/context/retry/unfinished.rs",
    "old": "!kept.changed || kept.equals_base",
    "new": "!kept.changed",
    "run": "cargo test -p loopr --test unfinished_attempt",
    "tests": [
      "unfinished_attempt_that_undid_the_carried_edits_wins_over_a_failed_commit"
    ]
  },
  {
    "break": "the files of the taskstore hook show up in git",
    "file": "crates/worktree/src/excludes.rs",
    "old": "    \".taskstore/.version\",\n",
    "new": "",
    "run": "cargo test -p worktree --lib excludes",
    "tests": [
      "hides_the_files_of_the_taskstore_hook_and_no_others"
    ]
  },
  {
    "break": "the files of the taskstore hook show up in git",
    "file": "crates/worktree/src/excludes.rs",
    "old": "    \".taskstore/.version\",\n",
    "new": "",
    "run": "cargo test -p loopr --test unfinished_attempt",
    "tests": [
      "unfinished_attempt_is_not_blamed_for_the_files_of_the_taskstore_hook"
    ]
  },
  {
    "break": "nothing is stripped",
    "file": "crates/tools/src/env.rs",
    "old": "cmd.std_mut().env_remove(&name);",
    "new": "cmd.std_mut();",
    "run": "cargo test -p tools --lib scrubbed",
    "tests": [
      "scrubbed_strips_both_kinds_of_command_and_keeps_what_was_set"
    ]
  },
  {
    "break": "the registered name is not part of the rule",
    "file": "crates/tools/src/env.rs",
    "old": "    names.insert(name.to_string());\n",
    "new": "    names.remove(name);\n",
    "run": "cargo test -p tools --lib registered_name",
    "tests": [
      "registered_name_does_not_reach_a_lane_command"
    ]
  },
  {
    "break": "the daemon does not register the name of the key",
    "file": "crates/loopr/src/daemon.rs",
    "old": "    tools::env::register_secret(&config.llm.api_key_env);\n",
    "new": "",
    "run": "cargo test -p loopr --test unfinished_attempt",
    "tests": [
      "unfinished_attempt_does_not_hold_the_key_that_a_git_hook_prints"
    ]
  },
  {
    "break": "the commit of the agent runs hooks with the key",
    "file": "crates/agents/src/dispatch.rs",
    "old": "let output = scrubbed(Command::new(\"git\"))\n        .arg(\"-C\")\n        .arg(path)\n        .args(args)",
    "new": "let output = Command::new(\"git\")\n        .arg(\"-C\")\n        .arg(path)\n        .args(args)",
    "run": "cargo test -p agents --lib dispatch::",
    "tests": [
      "git_hook_does_not_get_the_key_from_an_agent_commit"
    ]
  },
  {
    "break": "the error lists the removed variables",
    "file": "crates/agents/src/changes/git.rs",
    "old": "let args: Vec<_> = cmd.as_std().get_args().collect();",
    "new": "let args = cmd.as_std();",
    "run": "cargo test -p agents --lib changes::",
    "tests": [
      "error_of_a_failed_git_does_not_list_the_removed_variables"
    ]
  },
  {
    "break": "git of the worktree crate gets the key",
    "file": "crates/worktree/src/ops.rs",
    "old": "let mut cmd = scrubbed(Command::new(\"git\"));",
    "new": "let mut cmd = Command::new(\"git\");",
    "run": "cargo test -p worktree --lib git_hook",
    "tests": [
      "git_hook_does_not_get_the_key_from_a_new_worktree"
    ]
  },
  {
    "break": "git of the integrator gets the key",
    "file": "crates/integrator/src/git.rs",
    "old": "let mut cmd = scrubbed(Command::new(\"git\"));",
    "new": "let mut cmd = Command::new(\"git\");",
    "run": "cargo test -p integrator --lib git_hook",
    "tests": [
      "git_hook_does_not_get_the_key_from_the_integrator"
    ]
  },
  {
    "break": "git of the decomposer gets the key",
    "file": "crates/decomposer/src/tree.rs",
    "old": "let output = scrubbed(Command::new(\"git\"))",
    "new": "let output = Command::new(\"git\")",
    "run": "cargo test -p decomposer --lib git_hook",
    "tests": [
      "git_hook_does_not_get_the_key_from_the_decomposer"
    ]
  },
  {
    "break": "the review checkout gets the key",
    "file": "crates/loopr/src/daemon/context/checkout.rs",
    "old": "let out = scrubbed(Command::new(\"git\"))",
    "new": "let out = Command::new(\"git\")",
    "run": "cargo test -p loopr --lib git_hook",
    "tests": [
      "git_hook_does_not_get_the_key_from_a_review_checkout"
    ]
  },
  {
    "break": "one git command is forgotten",
    "file": "crates/loopr/src/target.rs",
    "old": "let output = scrubbed(Command::new(\"git\"))",
    "new": "let output = Command::new(\"git\")",
    "run": "cargo test -p loopr --test subprocesses",
    "tests": [
      "every_subprocess_is_started_without_the_secrets"
    ]
  }
]
```

## Phase 3: fixes from the second audit

### Design decisions
- The `attempt` line has a new field `not_utf8`: files that the patch lacks because their diff is not UTF-8. `loopr logs trace` shows it. The code is under "Phase 6: fixes from the second audit".

### Deviations
- None.

### Tradeoffs
- None.

### Open questions
- None.

### Tests proven to fail

The block replaces the one above. Phase 6 had changed the line in `attempt.rs` that one of its breaks names, and `keep.rs` has two commits now, so the break of the trailers names one line more.

```bite
[
  {
    "break": "changed files are listed as created",
    "file": "crates/agents/src/changes.rs",
    "old": "lists.changed.push(name(path))",
    "new": "lists.created.push(name(path))",
    "run": "cargo test -p agents --lib changes::",
    "tests": [
      "trace_files_lists_do_not_depend_on_what_is_committed",
      "trace_files_lists_a_file_that_comes_back"
    ]
  },
  {
    "break": "the executable bit is not looked at",
    "file": "crates/agents/src/evidence/snapshot.rs",
    "old": "executable: meta.permissions().mode() & 0o111 != 0",
    "new": "executable: false",
    "run": "cargo test -p agents --lib changes::",
    "tests": [
      "trace_files_lists_a_changed_executable_bit"
    ]
  },
  {
    "break": "the harness's own store counts as the agent's",
    "file": "crates/agents/src/changes.rs",
    "old": "!scope::is_harness_store(&name(path))",
    "new": "!name(path).is_empty()",
    "run": "cargo test -p agents --lib changes::",
    "tests": [
      "trace_files_leaves_out_the_harness_store_and_ignored_files"
    ]
  },
  {
    "break": "a path that only left the index counts as changed",
    "file": "crates/agents/src/changes.rs",
    "old": "restored.push(path.clone());",
    "new": "drop(path.clone());",
    "run": "cargo test -p agents --lib changes::",
    "tests": [
      "trace_files_ignores_a_path_that_only_left_the_index"
    ]
  },
  {
    "break": "new files are not in the patch",
    "file": "crates/agents/src/changes/patch.rs",
    "old": "entry.untracked && matches!",
    "new": "!entry.untracked && matches!",
    "run": "cargo test -p agents --lib changes::",
    "tests": [
      "trace_files_patch_holds_everything_and_leaves_the_index_alone"
    ]
  },
  {
    "break": "large files are in the patch",
    "file": "crates/agents/src/changes/patch.rs",
    "old": "1024 * 1024;",
    "new": "1024 * 1024 * 1024;",
    "run": "cargo test -p agents --lib changes::",
    "tests": [
      "trace_files_patch_names_a_large_file_without_its_content"
    ]
  },
  {
    "break": "a git that fails counts as one that printed nothing",
    "file": "crates/agents/src/changes/git.rs",
    "old": "if !done.status.success() {",
    "new": "if done.status.code().is_none() {",
    "run": "cargo test -p agents --lib changes::",
    "tests": [
      "trace_files_snapshot_without_a_base_is_an_error"
    ]
  },
  {
    "break": "turns leave no line",
    "file": "crates/agents/src/attempt.rs",
    "old": "self.context.record(TURN_KIND, files(&touched, &lists));",
    "new": "drop((touched, lists));",
    "run": "cargo test -p agents --lib attempt::",
    "tests": [
      "trace_files_of_each_turn_and_of_the_attempt",
      "trace_files_has_a_line_for_a_turn_that_ends_in_an_error"
    ]
  },
  {
    "break": "carried edits count as the agent's",
    "file": "crates/agents/src/attempt.rs",
    "old": "let lists = lists(&files.start, &now);",
    "new": "let lists = now.clone().map(|n| n.since(&n)).map(|_| FileLists::default());",
    "run": "cargo test -p agents --lib attempt::",
    "tests": [
      "trace_files_of_each_turn_and_of_the_attempt",
      "kept_attempt_says_whether_anything_changed_and_what_is_left"
    ]
  },
  {
    "break": "a dispatch error passes for a tool error",
    "file": "crates/agents/src/attempt.rs",
    "old": "\"dispatch_error\"",
    "new": "\"error\"",
    "run": "cargo test -p agents --lib attempt::",
    "tests": [
      "trace_files_keeps_an_action_that_ends_in_a_dispatch_error"
    ]
  },
  {
    "break": "the output of a tool is not recorded",
    "file": "crates/agents/src/attempt.rs",
    "old": "\"output\": output,",
    "new": "\"output\": output.is_null(),",
    "run": "cargo test -p agents --lib attempt::",
    "tests": [
      "trace_files_tool_line_holds_the_whole_action_and_output"
    ]
  },
  {
    "break": "a forced Bundle leaves no line",
    "file": "crates/agents/src/implementer.rs",
    "old": "files.force_proposed(&result, started.elapsed());",
    "new": "let _ = started;",
    "run": "cargo test -p agents --lib attempt::",
    "tests": [
      "trace_files_force_propose_has_its_own_tool_line"
    ]
  },
  {
    "break": "a cut list passes for a whole one",
    "file": "crates/agents/src/attempt.rs",
    "old": "touched.matched_partial = found.truncated;",
    "new": "touched.matched_partial = false;",
    "run": "cargo test -p agents --lib attempt::",
    "tests": [
      "trace_files_says_that_a_cut_grep_output_gives_a_partial_list"
    ]
  },
  {
    "break": "the single file is looked for in the output",
    "file": "crates/agents/src/attempt.rs",
    "old": "Some(file) if file.is_file()",
    "new": "Some(file) if file.is_dir()",
    "run": "cargo test -p agents --lib attempt::",
    "tests": [
      "trace_files_names_the_single_file_that_grep_searched"
    ]
  },
  {
    "break": "the notice about a binary file is not read",
    "file": "crates/agents/src/attempt.rs",
    "old": ".strip_prefix(\"grep: \")",
    "new": ".strip_prefix(\"rg: \")",
    "run": "cargo test -p agents --lib attempt::",
    "tests": [
      "trace_files_grep_path_is_read_from_the_line"
    ]
  },
  {
    "break": "left out paths count as a difference from the base",
    "file": "crates/agents/src/attempt.rs",
    "old": "!now.paths().any(|p| counts(&p))",
    "new": "now.paths().next().is_none()",
    "run": "cargo test -p agents --lib attempt::",
    "tests": [
      "kept_attempt_says_whether_anything_changed_and_what_is_left"
    ]
  },
  {
    "break": "a file that was staged and deleted is committed too",
    "file": "crates/agents/src/attempt/keep.rs",
    "old": ".args(&staged)",
    "new": ".args(paths)",
    "run": "cargo test -p agents --lib attempt::",
    "tests": [
      "kept_attempt_commits_deleted_and_staged_files"
    ]
  },
  {
    "break": "the commit has no trailers",
    "file": "crates/agents/src/attempt/keep.rs",
    "old": ".args(commit_ctx.commit_args())\n            .arg(\"--\")",
    "new": ".args([if commit_ctx.gpg_sign { \"--gpg-sign\" } else { \"--no-gpg-sign\" }])\n            .arg(\"--\")",
    "run": "cargo test -p agents --lib attempt::",
    "tests": [
      "kept_attempt_commit_carries_the_trailers_of_the_agent"
    ]
  },
  {
    "break": "need_help commits by itself again",
    "file": "crates/agents/src/dispatch.rs",
    "old": "AgentAction::NeedHelp { reason } => Ok(ActionResult::NeedHelp(reason)),",
    "new": "AgentAction::NeedHelp { reason } => {\n            commit_changes(worktree.path(), &work.files, \"partial\", commit_ctx).await?;\n            Ok(ActionResult::NeedHelp(reason))\n        }",
    "run": "cargo test -p agents --lib need_help",
    "tests": [
      "need_help_returns_the_reason_and_commits_nothing",
      "need_help_escalates_and_leaves_the_edits_to_its_caller"
    ]
  },
  {
    "break": "the edits of a failed attempt are not committed",
    "file": "crates/agents/src/attempt.rs",
    "old": "let commit = if reason.is_some() {",
    "new": "let commit = if reason.is_some() && work.files.is_empty() {",
    "run": "cargo test -p loopr --test failed_attempt",
    "tests": [
      "failed_attempt_leaves_its_edits_on_the_branch_whatever_ended_it",
      "failed_attempt_names_what_is_out_of_scope_and_does_not_commit_it"
    ]
  },
  {
    "break": "the hooks of the target run",
    "file": "crates/agents/src/changes/git.rs",
    "old": "core.hooksPath=/dev/null",
    "new": "core.abbrev=40",
    "run": "cargo test -p loopr --test failed_attempt",
    "tests": [
      "failed_attempt_is_kept_against_a_hook_that_refuses"
    ]
  },
  {
    "break": "the limits are not applied",
    "file": "crates/agents/src/attempt/keep.rs",
    "old": "over_commit_limit(worktree, &in_scope, config).await",
    "new": "over_commit_limit(worktree, &[], config).await",
    "run": "cargo test -p loopr --test failed_attempt",
    "tests": [
      "failed_attempt_over_a_limit_is_in_the_trace_only"
    ]
  },
  {
    "break": "the base is given as the head",
    "file": "crates/agents/src/attempt.rs",
    "old": "data[\"head_commit\"] = json!(commit.head);",
    "new": "data[\"head_commit\"] = json!(files.base);",
    "run": "cargo test -p loopr --test failed_attempt",
    "tests": [
      "failed_attempt_that_committed_by_itself_returns_that_commit"
    ]
  }
]
```

## Phase 6: fixes from the second audit

### Design decisions
- `parse_cut_off_actions` looks at the first `{` only. It has to follow a `[`, whitespace aside.
- `keep.rs:committed_out_of_scope` compares base and HEAD with the scope after the last commit. `put_back` makes one more commit through an index of its own, so the files on disk and the worktree's index stay as they are. Hooks are off for it.
- `changed` and `equals_base` leave out the paths in `left_out`, and the paths that were put back are in it. So both describe the kept head, and a test holds them against it.
- When the last commit and the put back both fail, `not_kept` gives the first reason.
- A Lifeguard reason gets the same note as the next turn would, but only when the last reply was cut off.
- `Patch` cuts the output of git before each `diff --git` line. A part that is not UTF-8 is dropped and its file is named. The name comes from `git diff --name-only`, once quoted and once with `-z`. That runs only when the patch is not UTF-8.

### Deviations
- None.

### Tradeoffs
- A file with one byte that is not UTF-8 in its diff is left out whole vs base64 in the trace: a patch that git can apply stays one.
- Prose with a `{` before the array costs one more call vs a parser that knows about nesting in unfinished text.

### Open questions
- None.

### Tests proven to fail

```bite
[
  {
    "break": "the failed attempt is not recorded on the Work",
    "file": "crates/loopr/src/daemon/context.rs",
    "old": "work.unfinished_attempt = Some(unfinished_attempt(work.unfinished_attempt.take(), kept));",
    "new": "let _ = unfinished_attempt(work.unfinished_attempt.take(), kept);",
    "run": "cargo test -p loopr --test unfinished_attempt",
    "tests": [
      "unfinished_attempt_hands_its_edits_to_the_next_one",
      "unfinished_attempt_after_a_review_adds_its_reason_and_its_edits",
      "unfinished_attempt_without_edits_does_not_hide_earlier_ones",
      "unfinished_attempt_that_undid_the_carried_edits_leaves_a_clean_start",
      "unfinished_attempt_without_any_changes_still_gives_its_reason",
      "unfinished_attempt_tells_what_it_could_not_hand_over",
      "unfinished_attempt_in_conflict_with_the_base_is_not_carried"
    ]
  },
  {
    "break": "the number of the last failure decides, not the one of the changes",
    "file": "crates/loopr/src/daemon/context/retry.rs",
    "old": "&& attempt_number(&changes.branch_name) > bundle_attempt",
    "new": "&& attempt_number(&unfinished.branch_name) > bundle_attempt",
    "run": "cargo test -p loopr unfinished_attempt_older",
    "tests": [
      "unfinished_attempt_older_than_a_rejected_bundle_is_not_carried"
    ]
  },
  {
    "break": "the changes win over any Bundle",
    "file": "crates/loopr/src/daemon/context/retry.rs",
    "old": "&& attempt_number(&changes.branch_name) > bundle_attempt",
    "new": "&& attempt_number(&changes.branch_name) != bundle_attempt",
    "run": "cargo test -p loopr --test unfinished_attempt",
    "tests": [
      "unfinished_attempt_before_a_done_does_not_come_back"
    ]
  },
  {
    "break": "a Bundle always wins",
    "file": "crates/loopr/src/daemon/context/retry.rs",
    "old": "&& attempt_number(&changes.branch_name) > bundle_attempt",
    "new": "&& attempt_number(&changes.branch_name) < bundle_attempt",
    "run": "cargo test -p loopr --lib unfinished_attempt",
    "tests": [
      "unfinished_attempt_and_bundle_are_compared_by_attempt_number"
    ]
  },
  {
    "break": "a Work without a Bundle gets no reason",
    "file": "crates/loopr/src/daemon/context/retry.rs",
    "old": "feedback: Some(unfinished.reason.clone()),",
    "new": "feedback: None,",
    "run": "cargo test -p loopr --lib unfinished_attempt",
    "tests": [
      "unfinished_attempt_without_a_bundle_gets_a_plan_of_its_own"
    ]
  },
  {
    "break": "an old row does not load",
    "file": "crates/domain/src/work.rs",
    "old": "    #[serde(default)]\n    pub unfinished_attempt",
    "new": "    #[serde(deserialize_with = \"Option::deserialize\")]\n    pub unfinished_attempt",
    "run": "cargo test -p loopr --test unfinished_attempt old_row",
    "tests": [
      "unfinished_attempt_is_missing_in_an_old_row_that_still_loads"
    ]
  },
  {
    "break": "an old row does not load",
    "file": "crates/domain/src/work.rs",
    "old": "    #[serde(default)]\n    pub unfinished_attempt",
    "new": "    #[serde(deserialize_with = \"Option::deserialize\")]\n    pub unfinished_attempt",
    "run": "cargo test -p domain --test work unfinished_attempt",
    "tests": [
      "work_row_without_unfinished_attempt_loads_as_none"
    ]
  },
  {
    "break": "an undone carry is not told from new changes",
    "file": "crates/loopr/src/daemon/context/retry/unfinished.rs",
    "old": "kept.head_commit.filter(|_| !kept.equals_base)",
    "new": "kept.head_commit",
    "run": "cargo test -p loopr --lib unfinished_attempt",
    "tests": [
      "unfinished_attempt_replaces_the_changes_only_with_changes_of_its_own"
    ]
  },
  {
    "break": "lost edits are not told",
    "file": "crates/loopr/src/daemon/context/retry/unfinished.rs",
    "old": "reason.push_str(&quote(why));",
    "new": "let _ = why;",
    "run": "cargo test -p loopr unfinished_attempt",
    "tests": [
      "unfinished_attempt_says_when_its_edits_could_not_be_kept"
    ]
  },
  {
    "break": "foreign text is not indented",
    "file": "crates/loopr/src/daemon/context/retry/unfinished.rs",
    "old": "indent(head(text, CAUSE_BYTES).trim_end())",
    "new": "text.to_string()",
    "run": "cargo test -p loopr --lib unfinished_attempt",
    "tests": [
      "unfinished_attempt_reason_is_capped_and_no_heading_of_the_prompt"
    ]
  },
  {
    "break": "every source reads as the last attempt",
    "file": "crates/context/src/implementer.rs",
    "old": "\"an earlier attempt, which",
    "new": "\"the last attempt, which",
    "run": "cargo test -p context --lib unfinished_attempt",
    "tests": [
      "user_message_names_an_unfinished_attempt_as_the_source"
    ]
  },
  {
    "break": "a failed commit brings an undone carry back",
    "file": "crates/loopr/src/daemon/context/retry/unfinished.rs",
    "old": "!kept.changed || kept.equals_base",
    "new": "!kept.changed",
    "run": "cargo test -p loopr --lib unfinished_attempt",
    "tests": [
      "unfinished_attempt_replaces_the_changes_only_with_changes_of_its_own"
    ]
  },
  {
    "break": "a failed commit brings an undone carry back",
    "file": "crates/loopr/src/daemon/context/retry/unfinished.rs",
    "old": "!kept.changed || kept.equals_base",
    "new": "!kept.changed",
    "run": "cargo test -p loopr --test unfinished_attempt",
    "tests": [
      "unfinished_attempt_that_undid_the_carried_edits_wins_over_a_failed_commit"
    ]
  },
  {
    "break": "the files of the taskstore hook show up in git",
    "file": "crates/worktree/src/excludes.rs",
    "old": "    \".taskstore/.version\",\n",
    "new": "",
    "run": "cargo test -p worktree --lib excludes",
    "tests": [
      "hides_the_files_of_the_taskstore_hook_and_no_others"
    ]
  },
  {
    "break": "the files of the taskstore hook show up in git",
    "file": "crates/worktree/src/excludes.rs",
    "old": "    \".taskstore/.version\",\n",
    "new": "",
    "run": "cargo test -p loopr --test unfinished_attempt",
    "tests": [
      "unfinished_attempt_is_not_blamed_for_the_files_of_the_taskstore_hook"
    ]
  },
  {
    "break": "nothing is stripped",
    "file": "crates/tools/src/env.rs",
    "old": "cmd.std_mut().env_remove(&name);",
    "new": "cmd.std_mut();",
    "run": "cargo test -p tools --lib scrubbed",
    "tests": [
      "scrubbed_strips_both_kinds_of_command_and_keeps_what_was_set"
    ]
  },
  {
    "break": "the registered name is not part of the rule",
    "file": "crates/tools/src/env.rs",
    "old": "    names.insert(name.to_string());\n",
    "new": "    names.remove(name);\n",
    "run": "cargo test -p tools --lib registered_name",
    "tests": [
      "registered_name_does_not_reach_a_lane_command"
    ]
  },
  {
    "break": "the daemon does not register the name of the key",
    "file": "crates/loopr/src/daemon.rs",
    "old": "    tools::env::register_secret(&config.llm.api_key_env);\n",
    "new": "",
    "run": "cargo test -p loopr --test unfinished_attempt",
    "tests": [
      "unfinished_attempt_does_not_hold_the_key_that_a_git_hook_prints"
    ]
  },
  {
    "break": "the commit of the agent runs hooks with the key",
    "file": "crates/agents/src/dispatch.rs",
    "old": "let output = scrubbed(Command::new(\"git\"))\n        .arg(\"-C\")\n        .arg(path)\n        .args(args)",
    "new": "let output = Command::new(\"git\")\n        .arg(\"-C\")\n        .arg(path)\n        .args(args)",
    "run": "cargo test -p agents --lib dispatch::",
    "tests": [
      "git_hook_does_not_get_the_key_from_an_agent_commit"
    ]
  },
  {
    "break": "the error lists the removed variables",
    "file": "crates/agents/src/changes/git.rs",
    "old": "let args: Vec<_> = cmd.as_std().get_args().collect();",
    "new": "let args = cmd.as_std();",
    "run": "cargo test -p agents --lib changes::",
    "tests": [
      "error_of_a_failed_git_does_not_list_the_removed_variables"
    ]
  },
  {
    "break": "git of the worktree crate gets the key",
    "file": "crates/worktree/src/ops.rs",
    "old": "let mut cmd = scrubbed(Command::new(\"git\"));",
    "new": "let mut cmd = Command::new(\"git\");",
    "run": "cargo test -p worktree --lib git_hook",
    "tests": [
      "git_hook_does_not_get_the_key_from_a_new_worktree"
    ]
  },
  {
    "break": "git of the integrator gets the key",
    "file": "crates/integrator/src/git.rs",
    "old": "let mut cmd = scrubbed(Command::new(\"git\"));",
    "new": "let mut cmd = Command::new(\"git\");",
    "run": "cargo test -p integrator --lib git_hook",
    "tests": [
      "git_hook_does_not_get_the_key_from_the_integrator"
    ]
  },
  {
    "break": "git of the decomposer gets the key",
    "file": "crates/decomposer/src/tree.rs",
    "old": "let output = scrubbed(Command::new(\"git\"))",
    "new": "let output = Command::new(\"git\")",
    "run": "cargo test -p decomposer --lib git_hook",
    "tests": [
      "git_hook_does_not_get_the_key_from_the_decomposer"
    ]
  },
  {
    "break": "the review checkout gets the key",
    "file": "crates/loopr/src/daemon/context/checkout.rs",
    "old": "let out = scrubbed(Command::new(\"git\"))",
    "new": "let out = Command::new(\"git\")",
    "run": "cargo test -p loopr --lib git_hook",
    "tests": [
      "git_hook_does_not_get_the_key_from_a_review_checkout"
    ]
  },
  {
    "break": "one git command is forgotten",
    "file": "crates/loopr/src/target.rs",
    "old": "let output = scrubbed(Command::new(\"git\"))",
    "new": "let output = Command::new(\"git\")",
    "run": "cargo test -p loopr --test subprocesses",
    "tests": [
      "every_subprocess_is_started_without_the_secrets"
    ]
  },
  {
    "break": "an array inside an unfinished object is taken",
    "file": "crates/agents/src/parse.rs",
    "old": ".filter(|&at| raw[..at].trim_end().ends_with('['))\n        .map(|at| &raw[at..])",
    "new": ".filter(|&at| at < raw.len())\n        .and_then(|_| bracket_start_positions(raw).map(|at| raw[at + 1..].trim_start()).find(|r| r.starts_with('{')))",
    "run": "cargo test -p agents --lib cut_off_reply_that_starts",
    "tests": [
      "cut_off_reply_that_starts_with_an_object_yields_nothing"
    ]
  },
  {
    "break": "committed files out of scope stay in the kept head",
    "file": "crates/agents/src/attempt/keep.rs",
    "old": "Ok(paths) if paths.is_empty() => {}",
    "new": "Ok(paths) if paths.len() < 1000 => {}",
    "run": "cargo test -p agents --lib attempt::",
    "tests": [
      "kept_attempt_puts_committed_files_out_of_scope_back",
      "kept_attempt_says_when_files_out_of_scope_could_not_be_put_back"
    ]
  },
  {
    "break": "a put back that failed is not told",
    "file": "crates/agents/src/attempt/keep.rs",
    "old": "if let Err(e) = put_back(worktree, base, &paths, commit_ctx).await {",
    "new": "if let Err(e) = put_back(worktree, base, &paths, commit_ctx).await\n                && e.to_string().is_empty()\n            {",
    "run": "cargo test -p agents --lib attempt::",
    "tests": [
      "kept_attempt_says_when_files_out_of_scope_could_not_be_put_back"
    ]
  },
  {
    "break": "a Work without a scope loses files",
    "file": "crates/agents/src/attempt/keep.rs",
    "old": "if scope_files.is_empty() {",
    "new": "if scope_files.len() > 1000 {",
    "run": "cargo test -p agents --lib attempt::",
    "tests": [
      "kept_attempt_with_no_scope_keeps_every_committed_file"
    ]
  },
  {
    "break": "the escalation does not name the limit",
    "file": "crates/agents/src/implementer.rs",
    "old": "Some(limit) => format!(\"{reason}. {}\", format_cut_off_note(limit, 0)),",
    "new": "Some(_) => reason,",
    "run": "cargo test -p agents --lib cut_off_reply",
    "tests": [
      "cut_off_reply_uses_up_the_requeries_and_counts_for_the_lifeguard"
    ]
  },
  {
    "break": "the escalation does not name the limit",
    "file": "crates/agents/src/implementer.rs",
    "old": "Some(limit) => format!(\"{reason}. {}\", format_cut_off_note(limit, 0)),",
    "new": "Some(_) => reason,",
    "run": "cargo test -p loopr --test unfinished_attempt cut_off",
    "tests": [
      "unfinished_attempt_whose_replies_were_cut_off_tells_the_limit"
    ]
  },
  {
    "break": "every escalation blames the limit",
    "file": "crates/agents/src/implementer.rs",
    "old": "                                None => reason,",
    "new": "                                None => format!(\"{reason}. {}\", format_cut_off_note(0, 0)),",
    "run": "cargo test -p agents --lib cut_off_reply",
    "tests": [
      "cut_off_reply_is_not_blamed_when_the_last_one_was_whole"
    ]
  },
  {
    "break": "bytes that are not UTF-8 are changed",
    "file": "crates/agents/src/changes/patch.rs",
    "old": "Err(e) => self.without_not_utf8(e.as_bytes()).await,",
    "new": "Err(e) => Ok((String::from_utf8_lossy(e.as_bytes()).into_owned(), Vec::new())),",
    "run": "cargo test -p agents --lib changes::",
    "tests": [
      "trace_files_patch_names_a_file_that_is_not_utf8"
    ]
  },
  {
    "break": "the timeline does not show files that are not UTF-8",
    "file": "crates/loopr/src/logs/trace/events.rs",
    "old": "names(&data[\"not_utf8\"])",
    "new": "names(&data[\"not_utf\"])",
    "run": "cargo test -p loopr --lib logs::trace",
    "tests": [
      "attempt_names_the_files_that_its_patch_lacks"
    ]
  }
]
```
