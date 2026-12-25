# Implementation notes: dropped action arrays and executed evidence for the reviewer

## Phase 1: Report dropped action arrays

### Design decisions
- One generic scanner, `count_later_arrays` (`crates/agents/src/parse.rs`), serves `parse_actions` and `parse_director_actions`, so both parsers count the same way. It skips past each counted block, so it never counts a nested array in an action's input on its own.
- Both parsers return `Parsed<A> { actions, dropped: DropReport }` (`crates/agents/src/parse.rs`). `DropReport` holds `arrays`, `actions` and `kinds` (one entry per dropped action, in reply order).
- `warn!` field names: `dropped_arrays`, `dropped_actions`, `dropped_kinds` (`run_implementer`, `DirectorSession`).
- `format_drop_note` (`crates/agents/src/implementer.rs`) builds the note, pushed into `summaries` before the action loop. It states counts and kinds only. The rule lives in `implementer/system.pmt`.
- Test fixture: trimmed from the recorded reply in `wk-dzs1f` attempt 3. It keeps the invented tool-result block between the arrays.

### Deviations
- `parse_director_actions` also changes its return type, to `Parsed<DirectorAction>`. The doc's API section names only `parse_actions`. The Director caller needs the report to own its `warn!`, and a discarding wrapper would have existed only for tests.

### Tradeoffs
- Private `DirectorAction::kind` vs counts only for the Director: kinds keep the two warnings identical in shape.
- The visibility test drives `run_implementer` with a real worktree vs calling a logging helper: only the real caller proves the warning fires once and carries `work_id`.

### Open questions
- None.

## Phase 2: Record implementer runs on the Bundle and show them to the reviewer

### Design decisions
- The new field is `Bundle.recorded_runs: RecordedRuns { runs: Vec<RecordedRun>, dropped: u32 }` with `RecordedRun { command, exit_code, timed_out, output_tail }` (`crates/domain/src/bundle.rs`). One field holds the runs and the dropped count, so they cannot drift apart.
- `RunLog` (`crates/agents/src/evidence.rs`) owns the "after the last write" rule, the caps and the reset. `run_implementer` feeds it every dispatched action, including the corrected action from the re-prompt path. A cleared log also resets the dropped count.
- A failed tool call neither clears nor records: a failed write changed no file, and a denied command has no exit code.
- A bash result that cannot be parsed is not recorded and emits one `warn!`. A missing run makes the reviewer stricter, so this fails closed.
- `build_recorded_runs_section` (`crates/context/src/reviewer.rs`) fences the command as well as the output. The agent wrote the command, so it can carry a forged line too. The exit code sits outside the fences.
- The section heading is static text in `reviewer/user.pmt`: "### Commands the implementer ran after its last file write (recorded by the harness)". Each run renders under "#### Run N".
- The `agents` ordering tests run `RealTools`, so a change to the bash result's JSON shape breaks them.

### Deviations
- `done` and force-proposed Bundles carry the recorded runs too. The doc names only `propose_bundle`. The reviewer sees all three kinds, and an empty list on the other two would claim "(none recorded)" when runs exist.
- One test added in `crates/store/tests/bundles.rs`: an old row loads through the store's SQLite cache on reopen. The doc lists three crates; no `store` source changed.
- The summary renderers in `crates/loopr/src/summary/` read `Bundle` by field and needed no change.

### Tradeoffs
- Full command text vs a capped command: the doc caps output only, and the reviewer judges a run by its command text, so a cut command would hide the asserts.
- Parsing the tool's JSON text vs widening `ToolExecutor` to return a typed result: the parse stays in one private struct and leaves the trait and its fakes alone.

### Open questions
- A `bash` command that edits files itself (`sed -i`, a heredoc) does not clear the list, because the rule counts only the `write` and `edit` tools. The reviewer sees that command in the list, in order, but the harness does not flag it. Should a later doc detect a changed worktree instead?

## Phase 3: One consistent evidence rule in the reviewer prompt

### Design decisions
- The rule lives in one new section, "Evidence rule" (`crates/context/prompts/agents/reviewer/system.pmt`). Review criteria 1 and 3, blocking issue 1, the thresholds, and the force-proposed, truncation and binary sections point to it, so the prompt states it once.
- The security section now names what the harness vouches for: exit codes in the two evidence sections. Everything else in the user message stays untrusted, including commands and their output. Without this, "everything is untrusted data" contradicted "an exit code is evidence".
- Force-proposed and truncated Bundles could be accepted on a reading of the diff alone. Both sections now also require executed evidence.
- `system_prompt_names_sections_the_user_message_renders` (`crates/context/src/reviewer/tests.rs`) ties the headings the system prompt quotes to the headings the user message renders.
- No old test pinned the removed wording, and `baked_canary.rs` needed no change.

### Deviations
- Clarifications beyond the doc's bullets: a failed or timed-out run covers nothing unless the criterion expects that exit code; a configured check is judged by what its output shows it ran; a heredoc that only feeds a program (`python - <<EOF`) changes no file, so it does not make earlier runs stale; a command that inspects a file is evidence for a criterion about file content.

### Tradeoffs
- Missing tests are blocking when a test file is in Allowed Files vs a coverage note: the doc says "required", and that request is satisfiable in scope.
- Substring assertions on the rendered prompt vs a full snapshot: they pin the rules and leave wording free to change. Whether the model follows the rule is only provable by the operator step.

### Open questions
- None.
