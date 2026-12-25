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
