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
