# Implementation Notes: The implementer sees the files that it reads

## Phase 1: The history keeps what the agent read

### Design decisions
- `crates/agents/src/implementer/turns.rs:TurnLog` records each action once for the next prompt and once, uncut, for the transcript. Both the main path and the corrected path go through its `record`.
- `crates/context/src/implementer/history.rs:ToolResult::new` cuts an output when it is stored, and `select` places the marker. The stored text is its first and last half with nothing between them, so the place of the cut is always the middle.
- `crates/context/src/implementer/history.rs:select`: sizes are characters, not bytes. The settings are named `-chars`, and a cut then never falls inside a character.
- A command that ran and exited nonzero counts as a success. So a later failing `cargo test` replaces an older passing one, which is the current truth.
- `TurnLog::failed_first_try`: a failed action that gets corrected leaves no result, except when it changed in-scope files. Without the exception the old reads of those files would stay.
- Results without a body are in one list, "Prior Results Not Shown", newest first, across all turns. The limit of 50 covers all of them, also reads of changed files.

### Deviations
- No type `FileUse`. The phase's bullet names it, but the doc's data model replaced it with `ToolResult.read` and `ToolResult.changed`.
- One word outside the three crates: `DEFAULT_LIMIT` in `crates/tools/src/builtin/read.rs` is now `pub`. The `call` of a `read` needs the default of the tool, and a second 500 in `agents` could drift.
- The labels say "changed in iteration N", not "changed in turn N", because the headings in the prompt say "Iteration N".
- The rule about the same call applies to results of older turns only, as the doc words it. Two equal calls in the last turn both stay.
- `drop_note_survives_summary_cap_in_next_prompt` is now `drop_note_is_shown_when_a_result_is_cut`, since the summary and its cap are gone.

### Tradeoffs
- Labels, notes and markers do not count against the limits vs counting them: they are short and bounded, and a small limit must not hide what ran.
- Paths are cleaned as text vs resolved on disk: a file that is read through a symlink inside the worktree and changed under its real name keeps its old read.

### Open questions
- None.

### Tests proven to fail

```bite
[
  {
    "break": "an empty history counts a left-out result",
    "file": "crates/context/src/implementer/history.rs",
    "old": "        return history;\n",
    "new": "        return ShownHistory { unlisted: 1, ..history };\n",
    "run": "cargo test -p context --lib implementer::",
    "tests": [
      "implementer::history::tests::no_turns_show_nothing"
    ]
  },
  {
    "break": "a changed file keeps its old read",
    "file": "crates/context/src/implementer/history.rs",
    "old": "changed_in.insert(path, iteration);",
    "new": "let _ = (path, iteration);",
    "run": "cargo test -p context --lib implementer::",
    "tests": [
      "implementer::history::tests::a_read_from_an_older_turn_loses_its_body_when_the_file_changed",
      "implementer::history::tests::a_read_before_a_change_in_the_same_turn_loses_its_body_and_one_after_it_does_not"
    ]
  },
  {
    "break": "a failed action is not marked",
    "file": "crates/context/src/implementer/history.rs",
    "old": "failed: !result.succeeded",
    "new": "failed: false",
    "run": "cargo test -p context --lib implementer::",
    "tests": [
      "implementer::history::tests::a_failed_edit_keeps_the_read",
      "implementer::tests::user_message_renders_iteration_history"
    ]
  },
  {
    "break": "the smaller results take all the room",
    "file": "crates/context/src/implementer/history.rs",
    "old": "size.min(left / waiting)",
    "new": "size.min(left)",
    "run": "cargo test -p context --lib implementer::",
    "tests": [
      "implementer::history::tests::a_huge_result_does_not_push_out_a_small_one"
    ]
  },
  {
    "break": "nothing is left over for a bigger result",
    "file": "crates/context/src/implementer/history.rs",
    "old": "size.min(left / waiting)",
    "new": "size.min(limit / sizes.len())",
    "run": "cargo test -p context --lib implementer::",
    "tests": [
      "implementer::history::tests::what_a_small_result_leaves_over_goes_to_a_bigger_one"
    ]
  },
  {
    "break": "a cut result keeps only its start",
    "file": "crates/context/src/implementer/history.rs",
    "old": "let head = keep / 2;",
    "new": "let head = keep;",
    "run": "cargo test -p context --lib implementer::",
    "tests": [
      "implementer::history::tests::a_cut_result_keeps_its_start_and_end_and_says_what_is_missing",
      "implementer::history::tests::text_of_many_byte_characters_is_cut_by_characters"
    ]
  },
  {
    "break": "a whole result gets a marker",
    "file": "crates/context/src/implementer/history.rs",
    "old": "if kept == self.original_chars {",
    "new": "if kept > self.original_chars {",
    "run": "cargo test -p context --lib implementer::",
    "tests": [
      "implementer::history::tests::a_result_at_the_exact_limit_is_whole"
    ]
  },
  {
    "break": "older results do not use up the room",
    "file": "crates/context/src/implementer/history.rs",
    "old": "                room -= size;\n",
    "new": "",
    "run": "cargo test -p context --lib implementer::",
    "tests": [
      "implementer::history::tests::older_results_are_whole_from_the_newest_until_the_room_is_used"
    ]
  },
  {
    "break": "there is no room for older results",
    "file": "crates/context/src/implementer/history.rs",
    "old": "let mut room = limits.older_turns_chars;",
    "new": "let mut room = 0;",
    "run": "cargo test -p context --lib implementer::",
    "tests": [
      "implementer::history::tests::a_turn_without_results_pushes_nothing_out"
    ]
  },
  {
    "break": "an older run of the same call is shown again",
    "file": "crates/context/src/implementer/history.rs",
    "old": "} else if shown_later.contains(result.call.as_str()) {",
    "new": "} else if shown_later.len() > 1000 {",
    "run": "cargo test -p context --lib implementer::",
    "tests": [
      "implementer::history::tests::an_older_result_gives_way_to_a_later_whole_one_of_the_same_call"
    ]
  },
  {
    "break": "a failed later run hides the older one",
    "file": "crates/context/src/implementer/history.rs",
    "old": "            if result.succeeded {\n                shown_later",
    "new": "            if true {\n                shown_later",
    "run": "cargo test -p context --lib implementer::",
    "tests": [
      "implementer::history::tests::an_older_result_stays_when_the_later_one_was_cut_or_failed"
    ]
  },
  {
    "break": "more than fifty left-out results are listed",
    "file": "crates/context/src/implementer/history.rs",
    "old": "const LEFT_OUT_CAP: usize = 50;",
    "new": "const LEFT_OUT_CAP: usize = 60;",
    "run": "cargo test -p context --lib implementer::",
    "tests": [
      "implementer::history::tests::zero_for_older_turns_leaves_labels_only_and_counts_past_fifty",
      "implementer::tests::user_message_lists_the_results_that_it_leaves_out"
    ]
  },
  {
    "break": "an older result that was cut when stored is shown",
    "file": "crates/context/src/implementer/history.rs",
    "old": "size == result.original_chars && size <= room",
    "new": "size <= room",
    "run": "cargo test -p context --lib implementer::",
    "tests": [
      "implementer::history::tests::a_stored_output_is_cut_to_the_larger_limit_and_still_says_so"
    ]
  },
  {
    "break": "the fence has a fixed length",
    "file": "crates/context/src/implementer/history.rs",
    "old": "dynamic_fence(&result.shown(keep))",
    "new": "format!(\"```\\n{}\\n```\\n\", result.shown(keep))",
    "run": "cargo test -p context --lib implementer::",
    "tests": [
      "implementer::history::tests::an_output_cannot_close_its_own_fence"
    ]
  },
  {
    "break": "a label keeps its line breaks and length",
    "file": "crates/context/src/implementer/history.rs",
    "old": "label: one_line(label)",
    "new": "label: label.to_string()",
    "run": "cargo test -p context --lib implementer::",
    "tests": [
      "implementer::history::tests::a_label_is_one_line_of_at_most_200_characters"
    ]
  },
  {
    "break": "the agent is not told when to read again",
    "file": "crates/context/prompts/agents/implementer/system.pmt",
    "old": " Read it again when its output is no longer shown, or when it changed.",
    "new": "",
    "run": "cargo test -p context --lib implementer::",
    "tests": [
      "implementer::tests::system_prompt_lets_the_agent_read_what_it_cannot_see"
    ]
  },
  {
    "break": "the cut results are not on the span",
    "file": "crates/context/src/implementer.rs",
    "old": "span.record(\"results_cut\", shown.cut_count);",
    "new": "",
    "run": "cargo test -p context --test instrumentation",
    "tests": [
      "context_smoke_spans_implementer_and_reviewer"
    ]
  },
  {
    "break": "a parent directory stays in a path",
    "file": "crates/agents/src/implementer/turns.rs",
    "old": "plain.pop();",
    "new": "plain.push(\"..\");",
    "run": "cargo test -p agents --lib implementer::",
    "tests": [
      "implementer::turns::tests::one_file_has_one_name_however_the_agent_wrote_it"
    ]
  },
  {
    "break": "no offset is another call than offset 0",
    "file": "crates/agents/src/implementer/turns.rs",
    "old": "number(\"offset\").unwrap_or(0)",
    "new": "number(\"offset\").unwrap_or(1)",
    "run": "cargo test -p agents --lib implementer::",
    "tests": [
      "implementer::turns::tests::a_read_call_is_its_path_and_lines_with_the_defaults_filled_in"
    ]
  },
  {
    "break": "the label of a read does not say read",
    "file": "crates/agents/src/implementer/turns.rs",
    "old": "format!(\"read {path}\")",
    "new": "format!(\"tool {path}\")",
    "run": "cargo test -p agents --lib implementer::",
    "tests": [
      "implementer::turns::tests::labels_say_what_ran",
      "implementer::tests::a_corrected_read_is_recorded_once_as_a_success"
    ]
  },
  {
    "break": "a failed write counts as a change",
    "file": "crates/agents/src/implementer/turns.rs",
    "old": "Some(FileAccess::Change(path)) if succeeded",
    "new": "Some(FileAccess::Change(path))",
    "run": "cargo test -p agents --lib implementer::",
    "tests": [
      "implementer::turns::tests::only_a_successful_read_or_change_names_its_file"
    ]
  },
  {
    "break": "a command that changes files drops no read",
    "file": "crates/agents/src/implementer/turns.rs",
    "old": "result.changed.extend(self.in_scope_reads());",
    "new": "let _ = self.in_scope_reads();",
    "run": "cargo test -p agents --lib implementer::",
    "tests": [
      "implementer::turns::tests::a_command_that_changed_the_scope_changes_every_read_inside_it",
      "implementer::tests::a_corrected_command_that_changes_a_file_drops_the_old_read"
    ]
  },
  {
    "break": "every failed first try leaves a result",
    "file": "crates/agents/src/implementer/turns.rs",
    "old": "        if scope_changed {\n            self.record",
    "new": "        if !error.is_empty() {\n            self.record",
    "run": "cargo test -p agents --lib implementer::",
    "tests": [
      "implementer::turns::tests::a_first_try_leaves_a_result_only_when_it_changed_files",
      "implementer::tests::a_corrected_read_is_recorded_once_as_a_success"
    ]
  },
  {
    "break": "the transcript repeats earlier turns",
    "file": "crates/agents/src/implementer/turns.rs",
    "old": "self.outcomes.clear();",
    "new": "",
    "run": "cargo test -p agents --lib implementer::",
    "tests": [
      "implementer::turns::tests::outcomes_hold_the_current_turn_uncut_and_in_order"
    ]
  },
  {
    "break": "a failed correction is recorded as a success",
    "file": "crates/agents/src/implementer/turns.rs",
    "old": "self.record(action, false, &error, scope_changed);",
    "new": "self.record(action, true, &error, scope_changed);",
    "run": "cargo test -p agents --lib implementer::",
    "tests": [
      "implementer::tests::a_correction_that_fails_too_is_shown_as_failed"
    ]
  },
  {
    "break": "the note about dropped arrays is not recorded",
    "file": "crates/agents/src/implementer.rs",
    "old": "log.note(format_drop_note(&dropped));",
    "new": "let _ = format_drop_note(&dropped);",
    "run": "cargo test -p agents --lib implementer::",
    "tests": [
      "implementer::tests::drop_note_is_shown_when_a_result_is_cut"
    ]
  },
  {
    "break": "the last turn has the old size",
    "file": "crates/agents/src/config.rs",
    "old": "latest_turn_chars: 100_000,",
    "new": "latest_turn_chars: 4_000,",
    "run": "cargo test -p agents --lib implementer::",
    "tests": [
      "implementer::tests::large_reads_reach_the_next_turn",
      "implementer::tests::large_reads_over_the_old_turn_size",
      "implementer::tests::large_reads_lead_to_an_edit"
    ]
  },
  {
    "break": "the last turn has 50,000 characters",
    "file": "crates/agents/src/config.rs",
    "old": "latest_turn_chars: 100_000,",
    "new": "latest_turn_chars: 50_000,",
    "run": "cargo test -p agents --lib implementer::",
    "tests": [
      "implementer::tests::large_reads_over_the_old_turn_size"
    ]
  },
  {
    "break": "older turns are never shown",
    "file": "crates/agents/src/config.rs",
    "old": "older_turns_chars: 100_000,",
    "new": "older_turns_chars: 0,",
    "run": "cargo test -p agents --lib implementer::",
    "tests": [
      "implementer::tests::large_reads_survive_a_small_turn"
    ]
  },
  {
    "break": "the configured size is ignored",
    "file": "crates/agents/src/config.rs",
    "old": "latest_turn_chars: self.latest_turn_chars,",
    "new": "latest_turn_chars: 100_000 + 0 * self.latest_turn_chars,",
    "run": "cargo test -p agents --lib implementer::",
    "tests": [
      "implementer::tests::the_configured_limit_changes_the_next_prompt"
    ]
  },
  {
    "break": "any size of the last turn is accepted",
    "file": "crates/agents/src/config.rs",
    "old": "self.latest_turn_chars < MIN_LATEST_TURN_CHARS",
    "new": "self.latest_turn_chars < MIN_LATEST_TURN_CHARS / 4",
    "run": "cargo test -p agents --lib config::",
    "tests": [
      "config::tests::validate_refuses_a_latest_turn_that_shows_too_little"
    ]
  },
  {
    "break": "both limits come from one key",
    "file": "crates/agents/src/config.rs",
    "old": "older_turns_chars: self.older_turns_chars,",
    "new": "older_turns_chars: self.latest_turn_chars,",
    "run": "cargo test -p agents --lib config::",
    "tests": [
      "config::tests::history_limits_come_from_the_kebab_case_keys"
    ]
  }
]
```

## Phase 2: The settings and the visible warning
### Design decisions
- One reader of the user layer: `crates/loopr/src/config.rs:Config::read_user_layer`. `Config::load` warns from its error and `skipped_user_config` returns that same error, so the log and the terminal cannot disagree.
- One printer: `config.rs:announce_skipped_user_config`, called by `daemon.rs:ensure_daemon` before the fork and by the foreground branch in `lib.rs:run`.
- The template lines show the two defaults, and `commands/init/tests.rs` compares them with `ImplementerConfig::default()`.
### Deviations
- None.
### Tradeoffs
- The foreground test uses a target config that the daemon refuses, so the command returns after the warning. The alternative was to spawn a serving daemon and read its stderr until a line appears.
- The target-file, environment and refused-value tests cover code that Phase 1 wrote. Phase 1 tested only `validate` itself.
### Open questions
- None.
### Tests proven to fail

```bite
[
  {
    "break": "the user layer is read and not merged",
    "file": "crates/loopr/src/config.rs",
    "old": "deep_merge(&mut merged, value);\n                have_layer = true;\n            }\n            Ok(None) => {}",
    "new": "drop(value);\n            }\n            Ok(None) => {}",
    "run": "cargo test -p loopr --lib user_config",
    "tests": [
      "user_config_sets_both_history_sizes",
      "user_config_history_size_loses_to_the_target_file"
    ]
  },
  {
    "break": "environment overrides are not applied",
    "file": "crates/loopr/src/config.rs",
    "old": "let env_applied = apply_env_overrides(&mut merged);",
    "new": "let env_applied = false;",
    "run": "cargo test -p loopr --lib user_config",
    "tests": [
      "user_config_history_size_loses_to_the_environment"
    ]
  },
  {
    "break": "a tiny latest-turn-chars passes validation",
    "file": "crates/agents/src/config.rs",
    "old": "self.latest_turn_chars < MIN_LATEST_TURN_CHARS",
    "new": "self.latest_turn_chars < 1",
    "run": "cargo test -p loopr --lib user_config",
    "tests": [
      "user_config_latest_turn_chars_of_100_is_refused"
    ]
  },
  {
    "break": "the message leaves out the reason",
    "file": "crates/loopr/src/config.rs",
    "old": "self.reason.replace('\\n', \" \")",
    "new": "\"\"",
    "run": "cargo test -p loopr --lib user_config",
    "tests": [
      "user_config_that_is_skipped_yields_a_one_line_message"
    ]
  },
  {
    "break": "an empty user file counts as skipped",
    "file": "crates/loopr/src/config.rs",
    "old": "return Ok(None);\n        }\n        // Validate",
    "new": "return Err(\"empty\".to_string());\n        }\n        // Validate",
    "run": "cargo test -p loopr --lib user_config",
    "tests": [
      "user_config_that_is_valid_empty_or_missing_yields_no_message"
    ]
  },
  {
    "break": "something is said about a usable user config",
    "file": "crates/loopr/src/config.rs",
    "old": "eprintln!(\"{skipped}\");\n    }",
    "new": "eprintln!(\"{skipped}\");\n    } else {\n        eprintln!(\"user config read\");\n    }",
    "run": "cargo test -p loopr --test daemon user_config",
    "tests": [
      "user_config_that_is_valid_is_not_mentioned_by_daemon_start"
    ]
  },
  {
    "break": "the background start does not announce",
    "file": "crates/loopr/src/daemon.rs",
    "old": "    announce_skipped_user_config();\n",
    "new": "",
    "run": "cargo test -p loopr --test daemon user_config",
    "tests": [
      "user_config_that_is_skipped_is_named_by_daemon_start"
    ]
  },
  {
    "break": "the foreground start does not announce",
    "file": "crates/loopr/src/lib.rs",
    "old": "            config::announce_skipped_user_config();\n",
    "new": "",
    "run": "cargo test -p loopr --test daemon user_config",
    "tests": [
      "user_config_that_is_skipped_is_named_by_foreground_start"
    ]
  },
  {
    "break": "the template shows a wrong default",
    "file": "crates/loopr/src/commands/init.rs",
    "old": "#       older-turns-chars: 100000",
    "new": "#       older-turns-chars: 1000",
    "run": "cargo test -p loopr --lib user_config",
    "tests": [
      "user_config_history_sizes_are_in_the_template_with_their_defaults"
    ]
  }
]
```

## After Phase 2

- The install and the rerun are Steps A and B of the doc now, not Phases 3 and 4. They have no code, and `plan-bite status --final` waited for commits that cannot exist. No criterion was dropped or changed.
- Criteria 1 to 4 pass. Criterion 5 (the rerun changes at least one file) is UNVERIFIED until Step B.
- Criterion 4, run with the built binary: `latest-turn-chars: 100000` gives `daemon started`; `100` gives `agents.implementer config: latest-turn-chars must be at least 4000, got 100`.

## Phase 1: The history keeps what the agent read, fixes after the audit

Replaces what the first Phase 1 section says about `ToolResult.changed`, `failed_first_try`, and paths cleaned as text.

### Design decisions
- `crates/agents/src/implementer/turns.rs:TurnLog::compare_with_disk`: a read is old when its file no longer has the hash taken right after the read. One check covers tools, commands, commit hooks, symlinks, ignored files and files outside the scope.
- `TurnLog::outdated_in_prompt`: a correction request names a file only when the turn's prompt shows its text and it has changed since. `context::shown_read_paths` runs the same `select` as the prompt, so the two agree on what is shown.
- `TurnLog::ran`: a command that timed out counts as failed. It is marked "(failed)" in the prompt, and by the existing rule it does not replace an earlier run.
- `crates/agents/src/implementer.rs:list_paths` caps the path list of every note, and of the old-text message, at 20.
- `crates/context/src/implementer/history.rs:FileRead.lines`: for a `read` with one line of file content the marker names `cut -c` instead of `offset` and `limit`.

### Deviations
- None from the audit's list. The label names the iteration of the read, which the list "Prior Results Not Shown" prints for every entry, and not the iteration of the change.

### Tradeoffs
- Hash the files that were read before every prompt vs watch what each action does: the cost is one read of each such file per turn, and nothing has to be guessed.
- An unreadable file counts as changed vs as unchanged: a wrong "old" costs one `read`, a wrong "current" can undo an edit.

### Known limits
- Text from a command, such as `cat`, is not checked for later changes. The system prompt says so.
- Two paths whose first 200 characters are equal get the same label.
- When one very long line sits among others, the marker still names `offset` and `limit`, which cannot split that line.

### Open questions
- None.

### Tests proven to fail

```bite
[
  {
    "break": "an empty history counts a left-out result",
    "file": "crates/context/src/implementer/history.rs",
    "old": "        return history;\n",
    "new": "        return ShownHistory { unlisted: 1, ..history };\n",
    "run": "cargo test -p context --lib implementer::",
    "tests": [
      "implementer::history::tests::no_turns_show_nothing"
    ]
  },
  {
    "break": "the smaller results take all the room",
    "file": "crates/context/src/implementer/history.rs",
    "old": "size.min(left / waiting)",
    "new": "size.min(left)",
    "run": "cargo test -p context --lib implementer::",
    "tests": [
      "implementer::history::tests::a_huge_result_does_not_push_out_a_small_one"
    ]
  },
  {
    "break": "nothing is left over for a bigger result",
    "file": "crates/context/src/implementer/history.rs",
    "old": "size.min(left / waiting)",
    "new": "size.min(limit / sizes.len())",
    "run": "cargo test -p context --lib implementer::",
    "tests": [
      "implementer::history::tests::what_a_small_result_leaves_over_goes_to_a_bigger_one"
    ]
  },
  {
    "break": "a cut result keeps only its start",
    "file": "crates/context/src/implementer/history.rs",
    "old": "let head = keep / 2;",
    "new": "let head = keep;",
    "run": "cargo test -p context --lib implementer::",
    "tests": [
      "implementer::history::tests::a_cut_result_keeps_its_start_and_end_and_says_what_is_missing",
      "implementer::history::tests::text_of_many_byte_characters_is_cut_by_characters"
    ]
  },
  {
    "break": "a whole result gets a marker",
    "file": "crates/context/src/implementer/history.rs",
    "old": "if kept == self.original_chars {",
    "new": "if kept > self.original_chars {",
    "run": "cargo test -p context --lib implementer::",
    "tests": [
      "implementer::history::tests::a_result_at_the_exact_limit_is_whole"
    ]
  },
  {
    "break": "older results do not use up the room",
    "file": "crates/context/src/implementer/history.rs",
    "old": "                room -= size;\n",
    "new": "",
    "run": "cargo test -p context --lib implementer::",
    "tests": [
      "implementer::history::tests::older_results_are_whole_from_the_newest_until_the_room_is_used"
    ]
  },
  {
    "break": "there is no room for older results",
    "file": "crates/context/src/implementer/history.rs",
    "old": "let mut room = limits.older_turns_chars;",
    "new": "let mut room = 0;",
    "run": "cargo test -p context --lib implementer::",
    "tests": [
      "implementer::history::tests::a_turn_without_results_pushes_nothing_out"
    ]
  },
  {
    "break": "an older run of the same call is shown again",
    "file": "crates/context/src/implementer/history.rs",
    "old": "} else if shown_later.contains(result.call.as_str()) {",
    "new": "} else if shown_later.len() > 1000 {",
    "run": "cargo test -p context --lib implementer::",
    "tests": [
      "implementer::history::tests::an_older_result_gives_way_to_a_later_whole_one_of_the_same_call"
    ]
  },
  {
    "break": "more than fifty left-out results are listed",
    "file": "crates/context/src/implementer/history.rs",
    "old": "const LEFT_OUT_CAP: usize = 50;",
    "new": "const LEFT_OUT_CAP: usize = 60;",
    "run": "cargo test -p context --lib implementer::",
    "tests": [
      "implementer::history::tests::zero_for_older_turns_leaves_labels_only_and_counts_past_fifty",
      "implementer::tests::user_message_lists_the_results_that_it_leaves_out"
    ]
  },
  {
    "break": "an older result that was cut when stored is shown",
    "file": "crates/context/src/implementer/history.rs",
    "old": "size == result.original_chars && size <= room",
    "new": "size <= room",
    "run": "cargo test -p context --lib implementer::",
    "tests": [
      "implementer::history::tests::a_stored_output_is_cut_to_the_larger_limit_and_still_says_so"
    ]
  },
  {
    "break": "the fence has a fixed length",
    "file": "crates/context/src/implementer/history.rs",
    "old": "dynamic_fence(&result.shown(keep))",
    "new": "format!(\"```\\n{}\\n```\\n\", result.shown(keep))",
    "run": "cargo test -p context --lib implementer::",
    "tests": [
      "implementer::history::tests::an_output_cannot_close_its_own_fence"
    ]
  },
  {
    "break": "a label keeps its line breaks and length",
    "file": "crates/context/src/implementer/history.rs",
    "old": "label: one_line(label)",
    "new": "label: label.to_string()",
    "run": "cargo test -p context --lib implementer::",
    "tests": [
      "implementer::history::tests::a_label_is_one_line_of_at_most_200_characters"
    ]
  },
  {
    "break": "the agent is not told when to read again",
    "file": "crates/context/prompts/agents/implementer/system.pmt",
    "old": " Read it again when its output is no longer shown, or when it changed.",
    "new": "",
    "run": "cargo test -p context --lib implementer::",
    "tests": [
      "implementer::tests::system_prompt_lets_the_agent_read_what_it_cannot_see"
    ]
  },
  {
    "break": "the cut results are not on the span",
    "file": "crates/context/src/implementer.rs",
    "old": "span.record(\"results_cut\", shown.cut_count);",
    "new": "",
    "run": "cargo test -p context --test instrumentation",
    "tests": [
      "context_smoke_spans_implementer_and_reviewer"
    ]
  },
  {
    "break": "no offset is another call than offset 0",
    "file": "crates/agents/src/implementer/turns.rs",
    "old": "number(\"offset\").unwrap_or(0)",
    "new": "number(\"offset\").unwrap_or(1)",
    "run": "cargo test -p agents --lib implementer::",
    "tests": [
      "implementer::turns::tests::a_read_call_is_its_path_and_lines_with_the_defaults_filled_in"
    ]
  },
  {
    "break": "the label of a read does not say read",
    "file": "crates/agents/src/implementer/turns.rs",
    "old": "format!(\"read {path}\")",
    "new": "format!(\"tool {path}\")",
    "run": "cargo test -p agents --lib implementer::",
    "tests": [
      "implementer::turns::tests::labels_say_what_ran",
      "implementer::tests::a_corrected_read_is_recorded_once_as_a_success"
    ]
  },
  {
    "break": "the transcript repeats earlier turns",
    "file": "crates/agents/src/implementer/turns.rs",
    "old": "self.outcomes.clear();",
    "new": "",
    "run": "cargo test -p agents --lib implementer::",
    "tests": [
      "implementer::turns::tests::outcomes_hold_the_current_turn_uncut_and_in_order"
    ]
  },
  {
    "break": "the note about dropped arrays is not recorded",
    "file": "crates/agents/src/implementer.rs",
    "old": "log.note(format_drop_note(&dropped));",
    "new": "let _ = format_drop_note(&dropped);",
    "run": "cargo test -p agents --lib implementer::",
    "tests": [
      "implementer::tests::drop_note_is_shown_when_a_result_is_cut"
    ]
  },
  {
    "break": "the last turn has the old size",
    "file": "crates/agents/src/config.rs",
    "old": "latest_turn_chars: 100_000,",
    "new": "latest_turn_chars: 4_000,",
    "run": "cargo test -p agents --lib implementer::",
    "tests": [
      "implementer::tests::large_reads_reach_the_next_turn",
      "implementer::tests::large_reads_over_the_old_turn_size",
      "implementer::tests::large_reads_lead_to_an_edit"
    ]
  },
  {
    "break": "the last turn has 50,000 characters",
    "file": "crates/agents/src/config.rs",
    "old": "latest_turn_chars: 100_000,",
    "new": "latest_turn_chars: 50_000,",
    "run": "cargo test -p agents --lib implementer::",
    "tests": [
      "implementer::tests::large_reads_over_the_old_turn_size"
    ]
  },
  {
    "break": "older turns are never shown",
    "file": "crates/agents/src/config.rs",
    "old": "older_turns_chars: 100_000,",
    "new": "older_turns_chars: 0,",
    "run": "cargo test -p agents --lib implementer::",
    "tests": [
      "implementer::tests::large_reads_survive_a_small_turn"
    ]
  },
  {
    "break": "the configured size is ignored",
    "file": "crates/agents/src/config.rs",
    "old": "latest_turn_chars: self.latest_turn_chars,",
    "new": "latest_turn_chars: 100_000 + 0 * self.latest_turn_chars,",
    "run": "cargo test -p agents --lib implementer::",
    "tests": [
      "implementer::tests::the_configured_limit_changes_the_next_prompt"
    ]
  },
  {
    "break": "any size of the last turn is accepted",
    "file": "crates/agents/src/config.rs",
    "old": "self.latest_turn_chars < MIN_LATEST_TURN_CHARS",
    "new": "self.latest_turn_chars < MIN_LATEST_TURN_CHARS / 4",
    "run": "cargo test -p agents --lib config::",
    "tests": [
      "config::tests::validate_refuses_a_latest_turn_that_shows_too_little"
    ]
  },
  {
    "break": "both limits come from one key",
    "file": "crates/agents/src/config.rs",
    "old": "older_turns_chars: self.older_turns_chars,",
    "new": "older_turns_chars: self.latest_turn_chars,",
    "run": "cargo test -p agents --lib config::",
    "tests": [
      "config::tests::history_limits_come_from_the_kebab_case_keys"
    ]
  },
  {
    "break": "an old read is shown",
    "file": "crates/context/src/implementer/history.rs",
    "old": "is_some_and(|read| read.changed)",
    "new": "is_some_and(|_| false)",
    "run": "cargo test -p context --lib implementer::",
    "tests": [
      "implementer::history::tests::an_old_read_loses_its_body_in_an_older_turn_and_in_the_latest",
      "implementer::history::tests::an_old_read_takes_no_room_from_the_others",
      "implementer::history::tests::an_old_read_does_not_hide_an_earlier_result_of_the_same_call",
      "implementer::history::tests::shown_read_paths_names_whole_and_cut_reads_only"
    ]
  },
  {
    "break": "the shown reads are not collected",
    "file": "crates/context/src/implementer/history.rs",
    "old": "self.read_paths.insert(read.path.clone());",
    "new": "let _ = read;",
    "run": "cargo test -p context --lib implementer::",
    "tests": [
      "implementer::history::tests::shown_read_paths_names_whole_and_cut_reads_only"
    ]
  },
  {
    "break": "a failed action is not marked",
    "file": "crates/context/src/implementer/history.rs",
    "old": "failed: !result.succeeded",
    "new": "failed: false",
    "run": "cargo test -p context --lib implementer::",
    "tests": [
      "implementer::history::tests::a_failed_result_is_marked",
      "implementer::tests::user_message_renders_iteration_history"
    ]
  },
  {
    "break": "a failed later run hides the older one",
    "file": "crates/context/src/implementer/history.rs",
    "old": "if share == result.original_chars && result.succeeded {",
    "new": "if share == result.original_chars {",
    "run": "cargo test -p context --lib implementer::",
    "tests": [
      "implementer::history::tests::an_older_result_stays_when_the_later_one_was_cut_or_failed"
    ]
  },
  {
    "break": "the marker promises offset and limit for one line",
    "file": "crates/context/src/implementer/history.rs",
    "old": "if read.lines > 1",
    "new": "if read.lines > 0",
    "run": "cargo test -p context --lib implementer::",
    "tests": [
      "implementer::history::tests::a_cut_result_keeps_its_start_and_end_and_says_what_is_missing"
    ]
  },
  {
    "break": "the agent is not told to use read instead of cat",
    "file": "crates/context/prompts/agents/implementer/system.pmt",
    "old": "- Use `read`, not `cat`, to look at a file.",
    "new": "-",
    "run": "cargo test -p context --lib implementer::",
    "tests": [
      "implementer::tests::system_prompt_lets_the_agent_read_what_it_cannot_see"
    ]
  },
  {
    "break": "a path keeps the spelling of the agent",
    "file": "crates/agents/src/implementer/turns.rs",
    "old": "asked.canonicalize().unwrap_or(asked)",
    "new": "asked",
    "run": "cargo test -p agents --lib implementer::",
    "tests": [
      "implementer::turns::tests::a_file_is_named_by_where_it_is_on_disk",
      "implementer::tests::two_files_with_the_same_spelling_as_text_are_two_reads"
    ]
  },
  {
    "break": "a failed read names its file",
    "file": "crates/agents/src/implementer/turns.rs",
    "old": "            && succeeded\n",
    "new": "",
    "run": "cargo test -p agents --lib implementer::",
    "tests": [
      "implementer::turns::tests::only_a_successful_read_names_its_file"
    ]
  },
  {
    "break": "no file counts as changed",
    "file": "crates/agents/src/implementer/turns.rs",
    "old": "read.digest.is_none() || now[read.file.as_path()] != read.digest",
    "new": "false",
    "run": "cargo test -p agents --lib implementer::",
    "tests": [
      "implementer::turns::tests::a_read_is_old_while_the_file_holds_something_else",
      "implementer::turns::tests::outdated_in_prompt_names_only_text_that_the_prompt_shows",
      "implementer::tests::a_changed_file_is_noticed_whatever_changed_it",
      "implementer::tests::a_commit_hook_that_changes_a_file_makes_its_read_old",
      "implementer::tests::a_corrected_command_that_changes_a_file_drops_the_old_read",
      "implementer::tests::a_correction_request_says_which_text_in_it_is_old"
    ]
  },
  {
    "break": "a read that could not be hashed is current",
    "file": "crates/agents/src/implementer/turns.rs",
    "old": "read.digest.is_none() || ",
    "new": "",
    "run": "cargo test -p agents --lib implementer::",
    "tests": [
      "implementer::turns::tests::a_read_that_could_not_be_hashed_is_old"
    ]
  },
  {
    "break": "a changed file stays changed for good",
    "file": "crates/agents/src/implementer/turns.rs",
    "old": "file.changed = changed;",
    "new": "file.changed |= changed;",
    "run": "cargo test -p agents --lib implementer::",
    "tests": [
      "implementer::turns::tests::a_read_is_old_while_the_file_holds_something_else"
    ]
  },
  {
    "break": "every changed file is named, shown or not",
    "file": "crates/agents/src/implementer/turns.rs",
    "old": ".filter(|read| read.in_prompt)",
    "new": ".filter(|_| true)",
    "run": "cargo test -p agents --lib implementer::",
    "tests": [
      "implementer::turns::tests::outdated_in_prompt_names_only_text_that_the_prompt_shows"
    ]
  },
  {
    "break": "the correction request does not name the old text",
    "file": "crates/agents/src/implementer.rs",
    "old": "{old_text_note}Return one",
    "new": "Return one",
    "run": "cargo test -p agents --lib implementer::",
    "tests": [
      "implementer::tests::a_correction_request_says_which_text_in_it_is_old"
    ]
  },
  {
    "break": "two pages of a file are the same call",
    "file": "crates/agents/src/implementer/turns.rs",
    "old": "format!(\"read {offset} {limit} {path}\")",
    "new": "format!(\"read {limit} {path}\")",
    "run": "cargo test -p agents --lib implementer::",
    "tests": [
      "implementer::turns::tests::a_read_call_is_its_path_and_lines_with_the_defaults_filled_in",
      "implementer::tests::two_pages_of_a_file_are_two_results_and_the_same_page_is_one"
    ]
  },
  {
    "break": "a command that timed out counts as finished",
    "file": "crates/agents/src/implementer/turns.rs",
    "old": "let finished = !timed_out(action, &output);",
    "new": "let finished = true;",
    "run": "cargo test -p agents --lib implementer::",
    "tests": [
      "implementer::turns::tests::a_command_that_timed_out_did_not_succeed",
      "implementer::tests::a_run_that_timed_out_does_not_replace_a_finished_one"
    ]
  },
  {
    "break": "a path list is cut at ten",
    "file": "crates/agents/src/implementer.rs",
    "old": "const LISTED_PATHS_CAP: usize = 20;",
    "new": "const LISTED_PATHS_CAP: usize = 10;",
    "run": "cargo test -p agents --lib implementer::",
    "tests": [
      "implementer::tests::the_note_about_dropped_paths_lists_twenty_and_counts_the_rest",
      "implementer::tests::a_short_path_list_is_not_counted"
    ]
  },
  {
    "break": "a failed correction is recorded as a success",
    "file": "crates/agents/src/implementer/turns.rs",
    "old": "self.record(action, false, &error).await;",
    "new": "self.record(action, true, &error).await;",
    "run": "cargo test -p agents --lib implementer::",
    "tests": [
      "implementer::tests::a_correction_that_fails_too_is_shown_as_failed"
    ]
  }
]
```

## Phase 2: The settings and the visible warning, fixes after the audit

### Design decisions
- `crates/loopr/src/commands/init.rs:CONFIG_TEMPLATE` has one `implementer:` block under `agents:` with the model and both sizes. Two blocks could not be enabled together. The test in `config/tests.rs` uncomments the block and loads it.
- `crates/loopr/src/config.rs:Config::read_user_layer` looks at the link itself, so a symlink whose target is gone gives the skip message.

### Deviations
- None.

### Tradeoffs
- `CONFIG_TEMPLATE` is `pub(crate)` vs a second lock for the environment in the `init` tests: `Config::load` reads the environment, and the lock for that is in `config/tests.rs`.

### Open questions
- None.

### Tests proven to fail

```bite
[
  {
    "break": "the user layer is read and not merged",
    "file": "crates/loopr/src/config.rs",
    "old": "deep_merge(&mut merged, value);\n                have_layer = true;\n            }\n            Ok(None) => {}",
    "new": "drop(value);\n            }\n            Ok(None) => {}",
    "run": "cargo test -p loopr --lib user_config",
    "tests": [
      "user_config_sets_both_history_sizes",
      "user_config_history_size_loses_to_the_target_file"
    ]
  },
  {
    "break": "environment overrides are not applied",
    "file": "crates/loopr/src/config.rs",
    "old": "let env_applied = apply_env_overrides(&mut merged);",
    "new": "let env_applied = false;",
    "run": "cargo test -p loopr --lib user_config",
    "tests": [
      "user_config_history_size_loses_to_the_environment"
    ]
  },
  {
    "break": "a tiny latest-turn-chars passes validation",
    "file": "crates/agents/src/config.rs",
    "old": "self.latest_turn_chars < MIN_LATEST_TURN_CHARS",
    "new": "self.latest_turn_chars < 1",
    "run": "cargo test -p loopr --lib user_config",
    "tests": [
      "user_config_latest_turn_chars_of_100_is_refused"
    ]
  },
  {
    "break": "the message leaves out the reason",
    "file": "crates/loopr/src/config.rs",
    "old": "self.reason.replace('\\n', \" \")",
    "new": "\"\"",
    "run": "cargo test -p loopr --lib user_config",
    "tests": [
      "user_config_that_is_skipped_yields_a_one_line_message"
    ]
  },
  {
    "break": "an empty user file counts as skipped",
    "file": "crates/loopr/src/config.rs",
    "old": "return Ok(None);\n        }\n        // Validate",
    "new": "return Err(\"empty\".to_string());\n        }\n        // Validate",
    "run": "cargo test -p loopr --lib user_config",
    "tests": [
      "user_config_that_is_valid_empty_or_missing_yields_no_message"
    ]
  },
  {
    "break": "something is said about a usable user config",
    "file": "crates/loopr/src/config.rs",
    "old": "eprintln!(\"{skipped}\");\n    }",
    "new": "eprintln!(\"{skipped}\");\n    } else {\n        eprintln!(\"user config read\");\n    }",
    "run": "cargo test -p loopr --test daemon user_config",
    "tests": [
      "user_config_that_is_valid_is_not_mentioned_by_daemon_start"
    ]
  },
  {
    "break": "the background start does not announce",
    "file": "crates/loopr/src/daemon.rs",
    "old": "    announce_skipped_user_config();\n",
    "new": "",
    "run": "cargo test -p loopr --test daemon user_config",
    "tests": [
      "user_config_that_is_skipped_is_named_by_daemon_start"
    ]
  },
  {
    "break": "the foreground start does not announce",
    "file": "crates/loopr/src/lib.rs",
    "old": "            config::announce_skipped_user_config();\n",
    "new": "",
    "run": "cargo test -p loopr --test daemon user_config",
    "tests": [
      "user_config_that_is_skipped_is_named_by_foreground_start"
    ]
  },
  {
    "break": "the template shows a wrong default",
    "file": "crates/loopr/src/commands/init.rs",
    "old": "#       older-turns-chars: 100000",
    "new": "#       older-turns-chars: 1000",
    "run": "cargo test -p loopr --lib user_config",
    "tests": [
      "user_config_history_sizes_are_in_the_template_with_their_defaults"
    ]
  },
  {
    "break": "a dangling symlink counts as no file",
    "file": "crates/loopr/src/config.rs",
    "old": "path.symlink_metadata().is_ok()",
    "new": "path.exists()",
    "run": "cargo test -p loopr --lib user_config",
    "tests": [
      "user_config_that_is_a_dangling_symlink_yields_the_message"
    ]
  },
  {
    "break": "the template has two implementer blocks",
    "file": "crates/loopr/src/commands/init.rs",
    "old": "#       latest-turn-chars: 100000\n",
    "new": "#     implementer:\n#       latest-turn-chars: 100000\n",
    "run": "cargo test -p loopr --lib template_agents_block",
    "tests": [
      "template_agents_block_loads_when_it_is_uncommented"
    ]
  }
]
```
