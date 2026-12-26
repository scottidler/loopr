# context

Prompt assembly — the single source of truth for rendering `domain` records, persisted history from `store`, and `tools` schemas into the `Message` vectors consumed by `llm`. Shared between every LLM-calling crate (`decomposer`, `agents`).

## In scope

- `ContextBuilder` — the main entry point. Takes typed inputs (Plan, Work, Bundle, prior Verdicts, Tool registry snapshot, conversation history) and produces a ready-to-send `Vec<Message>`.
- Template loading: reads `.pmt` files from the three-layer chain `.loopr/prompts/` → `~/.config/loopr/prompts/` → baked-in via `include_dir!()`. Caches compiled templates.
- handlebars-rust as the templating engine. Partials registered from `partials/` for SSOT chunks (`section-ac`, `section-context`, etc.).
- Token budgeting: drops oldest history / largest records first when the rendered context would exceed the budget. Emits telemetry spans with final token counts.
- Tool-schema rendering into system prompts: takes a `&[ToolSchema]` slice from the `tools` crate (or wherever the registry lives) and produces the canonical "tools you have access to" block.
- Per-role and per-stage prompt entry points: `build_for_plan(goal)`, `build_for_decompose(plan)`, `build_for_implementer(work, tools_snapshot)`, `build_for_reviewer(bundle)`, etc. Callers get typed APIs instead of passing raw context dicts.
- What the Reviewer can cite, each by the number shown: a criterion by `Criterion.id` (`Criterion N`), a recorded run as `Run N` (1-based index into `Bundle.recorded_runs.runs`, all of which are rendered), and a configured check as `Check N` (rendered by `agents::reviewer`). `Bundle.dropped_paths` follows the runs, escaped, fenced and capped at `DROPPED_PATHS_CAP`. Claims and the noop justification are fenced. The reviewer's system prompt asks for these numbers in the `evidence` of an `accept`; `agents` checks them.
- `Work.brief`: `build_for_implementer` and `build_for_reviewer` render it as a "Brief" section, fenced with `dynamic_fence`, and omit the section when there is none. The rule for what binds is in both system prompts, word for word; the brief itself never goes there, because a system prompt must stay byte-stable for the cache.
- `cut.rs`: cuts the middle out of a long tool result, with a marker that says how much is missing and how to see it, and shares one limit fairly between several results. `implementer/history.rs` and `agents::conversation` use it. Sizes are characters, and the marker comes on top.
- `implementer/history.rs`: what the Implementer sees of its earlier turns. `select` is a pure function over `TurnRecord`s and `HistoryLimits`; its rules:
  - The latest turn shares `latest_turn_chars` fairly. A cut result keeps its start and its end, with a marker between them.
  - Older results are shown whole or not at all, newest first, within `older_turns_chars`.
  - The output of a `read` whose `FileRead.changed` is set is never shown. `write` has no version check, so a write from the old copy would undo the change. `agents` compares the files with the disk and sets the flag; this crate does no disk access. Text that came from a command, such as `cat`, is not checked, and the system prompt says so.
  - An older result gives way to a later one with the same `call` only when that one succeeded and is shown whole. A command that timed out did not succeed.
  - What is left out is listed by label under "Prior Results Not Shown", up to `LEFT_OUT_CAP`, then counted. Nothing disappears without a word.
  - Notes, labels and markers do not count against the limits, so whoever writes a note bounds it (`list_paths` in `agents`). Sizes are characters, not bytes.
- `StateSummary`: what a retry is told. `rejected_bundle_reason` renders as "Why The Last Attempt Did Not Pass", `prior_work` as "Prior Attempt's Work" (`PriorWorkSource` says whether the changes come from a Bundle or from an attempt that ended without one; then the carried paths, capped at `CARRIED_PATHS_CAP`, or the reason nothing was carried). The user message holds these facts; the rule for carried work is in the implementer's system prompt.

## Out of scope

- **LLM transport.** `context` builds `Message` vectors; `llm` sends them. No network here.
- **Tool execution.** `tools` owns execution. `context` only renders tool *schemas*; it doesn't call them.
- **Ralph loops or orchestration decisions.** Those are in `agents` and `decomposer`.
- **Prompt content authoring.** Prompts are authored by humans and live in `.loopr/prompts/`; this crate loads and renders them.

## Rule

`context` is shared across multiple LLM-calling crates. If you find yourself implementing prompt assembly inside `agents` or `decomposer` directly, extract it into a `context::build_for_<role>` entry point so the other crate can share it.

This crate was extracted after the Architect's Round 3 finding: originally `ContextBuilder` lived in `agents`, but `decomposer` also calls LLMs and couldn't reach `agents` (reverse pipeline dep). Putting assembly into its own crate under both consumers solves the upstream-starvation problem without introducing cycles.

## Dependencies

`domain` (record types), `store` (to fetch historical context like prior Bundles), `tools` (for `ToolSchema`), `telemetry` (for span emission), workspace-shared (`serde`, `eyre`, `handlebars`, `include_dir`). Added via `cargo add` when first consumed.

Notably does NOT depend on `llm` — `context` produces ready-to-send Messages; `llm` consumes them. Keeps the prompt-assembly layer independent of which LLM backend is in use.

## Instrumentation

`InlineContextBuilder::build_for_implementer` opens `context.build_for_implementer` at `debug` with `err` carrying `role = "implementer"`, `work_id`, `iteration`, `history_len`, `tool_count`. After rendering, `system_chars`, `user_chars`, and `token_estimate` are recorded via `Span::current().record()` so a reader sees the budget the assembled context consumed. `results_whole`, `results_cut`, `results_left_out` and `history_chars` are recorded too, and logged once per turn at `info` as `context: implementer history assembled`, so that the log says what the agent was shown without reading the whole prompt in the trace.

`build_for_reviewer` mirrors the shape with `role = "reviewer"`, `bundle_id`, `work_id`, `diff_chars`, `noop_files_count`, `recorded_runs` (how many implementer runs the Bundle carries), plus the same post-render `system_chars` / `user_chars` / `token_estimate`.

Acceptance test: `tests/instrumentation.rs` drives both builders and asserts the spans + post-record fields.

## See also

- [../../CLAUDE.md](../../CLAUDE.md): project-wide rules and crate map
- [../../docs/vision.md](../../docs/vision.md): "Prompts" section for the three-layer override model and themed directory structure
- [.otto.yml](.otto.yml): scoped CI for this crate (`otto ci` inside this dir)
