# context

Prompt assembly — the single source of truth for rendering `domain` records and persisted history from `store` into the `Message` vectors consumed by `llm`. Shared between every LLM-calling crate (`decomposer`, `agents`).

## In scope

- `ContextBuilder` — the main entry point. Takes typed inputs (Plan, Work, Bundle, prior Verdicts, conversation history) and produces a ready-to-send `Vec<Message>`.
- Template loading: reads `.pmt` files from the three-layer chain `.loopr/prompts/` → `~/.config/loopr/prompts/` → baked-in via `include_dir!()`. Caches compiled templates.
- handlebars-rust as the templating engine. Partials registered from `partials/` for SSOT chunks (`section-ac`, `section-context`, etc.).
- Token budgeting: drops oldest history / largest records first when the rendered context would exceed the budget. Emits telemetry spans with final token counts.
- Per-role and per-stage prompt entry points: `build_for_plan(goal)`, `build_for_decompose(plan)`, `build_for_implementer(work, worktree_path, state)`, `build_for_reviewer(bundle)`, etc. Callers get typed APIs instead of passing raw context dicts.
- What the Reviewer can cite, each by the number shown: a criterion by `Criterion.id` (`Criterion N`), a recorded run as `Run N` (1-based index into `Bundle.recorded_runs.runs`, all of which are rendered), and a configured check as `Check N` (rendered by `agents::reviewer`). `Bundle.dropped_paths` follows the runs, escaped, fenced and capped at `DROPPED_PATHS_CAP`. Claims and the noop justification are fenced. The reviewer's system prompt asks for these numbers in the `evidence` of an `accept`; `agents` checks them.
- `Work.brief`: `build_for_implementer` and `build_for_reviewer` render it as a "Brief" section, fenced with `dynamic_fence`, and omit the section when there is none. The rule for what binds is in both system prompts, word for word, and it names the section "From the Plan" that `decomposer` puts at the end of the brief; the brief itself never goes there, because a system prompt must stay byte-stable for the cache.
- `text.rs`: every text that `PromptLoader::render` gets comes out on one line, with its line breaks escaped. A text of several lines has to be a `Block`: `fenced`, `indented`, `hanging` (behind a list marker or a label), or `trusted` for loopr's own text with every foreign part kept apart already, and for the operator's plan. So a new field of a template opens no section without a word about it, and an old copy of a template in a target is as safe. `tests/foreign_text.rs` puts a forged heading into every field of every role.
- `cut.rs`: cuts the middle out of a long tool result, with a marker that says how much is missing and how to see it, and shares one limit fairly between several results. `agents::conversation` uses it. Sizes are characters, and the marker comes on top.
- The Implementer's prompt: `instructions.pmt` is the system prompt, and `assignment.pmt` the first message of the conversation. `build_for_implementer` runs once per attempt. What follows in the conversation is `agents`' job, and so are the schemas of the tools: neither is rendered here. The rule about old file text is in `instructions.pmt`: `write` has no version check, so a write from the old text would undo a change.
- The decomposer's prompts are files here and are rendered by `decomposer/src/prompt.rs`: `decompose/work/` for a goal, `decompose/doc/` for a planning doc.
- The Reviewer's prompt: `rules.pmt` is the system prompt, and `bundle.pmt` the user message, with the brief.
- The Reviewer's request for breaks (`build_for_breaks`): `breaks.pmt` is the system prompt, and `targets.pmt` what follows the message of the review: the new tests and, for a Bundle that changes no code, the source files, and the breaks of an earlier review that fit no longer, lost their test or are still green. The goals and non-goals of the Work stand last. The text of `breaks.pmt`, in both variants, and the request for the rules in `targets.pmt` were measured with paid calls, each in a call of its own, and tests pin them: a changed word needs a new measurement.
- The reviewers of the final audit (`auditor.rs`): for sentences, `rules.pmt` is the system prompt, and the first message has two blocks. `merged.pmt` has the plan, the change and what was given up, and is the same for all sentences of an audit, because it is read from the cache then. `sentences.pmt` has the sentences of one conversation. For the whole branch, `whole.pmt` is the system prompt, with one text for the models of loopr and one for a program with its own shell, and the message is `merged.pmt` alone. `partials/proof.pmt` has the rules of a proof for both, also how a script treats old code without the feature, and `partials/files.pmt` which files a finding names. With `fix_base`, `whole.pmt` and `merged.pmt` are about the last change alone. `opinion.pmt` and `findings.pmt` (`opinion.rs`) ask another reviewer whether the plan demands a finding. The prompts name no kind of defect: a hint about one that a measurement knows would spoil the measurement.
- The question whether a change to a plan keeps its promises (`amendment.rs`): `promises.pmt` is the system prompt, with a last paragraph for a program with its own shell, and `amended.pmt` the message. Its words are the ones that the trials of `docs/plan/2026-12-31-plan-intent-and-amendments.md` measured, so a change to them makes that result void.
- The Intent of a plan: `merged.pmt`, `findings.pmt`, `amended.pmt` and `history.pmt` show it above the plan as "What this plan is for" (`partials/intent.pmt`), fenced, from the `intent` of their request. It is text of a target, so it never goes into a system prompt. Without one the block is left out. `intent_list` is the list inside the fence, and the summary of the Plan uses it too. `tests/intent.rs` pins all of this.
- The Director's prompt (`director.rs`): `orders.pmt` is the system prompt, and `state.pmt` the message with the state. `director/blocked.rs` renders the section "Why these Works are Blocked", from the Works in `DirectorState.blocked`. Its `changed_files` is public, because the summary of a Work shows the same lines. The caller says how a path is quoted.
  - `max_failure_chars` is the limit per Work. The newest attempt gets its room first, then the files and criteria, the older attempts from the newest to the oldest, and the Brief. The headings and the marker of a cut come on top.
  - Foreign text there is indented, also after a cut in the middle of a line, or it stands on one line behind a label. So it opens no heading, and it cannot pass for a note from the operator or for the marker of a cut.
  - What is not recorded is named: an attempt without an entry, and changes that are `Unknown`.
  - The last line is "No further attempt: ..." when `Work::no_retry` has a reason. It is on top of the limit.
  - The state always says how many new notes from the operator there are, `none` included: in the line above all foreign text, and in the section `### Operator Notes`, which always ends the message. So a copy of that section in a foreign text contradicts what loopr says itself. Keep both, and put nothing foreign above that line. The count comes from the records, never from a text.
  - The text about `retry_work`, `open_attempt`, stopping early and the notes of the operator in `orders.pmt` was measured with paid calls, and tests pin it: a changed word needs a new measurement.
- The Director's question about files (`director/requests.rs`, `build_for_files`): `files.pmt` is the system prompt, and `request.pmt` the message, with the doc, the phase, the other phases, the earlier requests, the changes and the files. A sentence that is a goal, a non-goal or a decision is marked `ANSWER THIS`, and `agents` holds the reply to that list. `file_request` renders one request with its answer, for this message, for the section of a Blocked Work and for the summary of a Work.
- The Director's question after a failed repair (`director/direction.rs`, `build_for_direction`): `answer.pmt` is the system prompt, and `history.pmt` the message, with the plan, the findings of all audits, the changes between them, the repairs that were given up, the earlier answers and the files that a repair may change. A finding that an earlier audit had too shows only its new runs and where its script stands. An earlier `design` shows its changes and its proof too. The text of `answer.pmt` is the one of two paid trials, but for two sentences that are newer: what becomes of a change, and when an item with bullets under it can be changed. Any other changed word needs a new measurement.
- `bundle.pmt` has the files that were added while the Work was built, each with the reason of the Implementer and of whoever allowed it. It never shows refusals and their guidance. The new files that the Implementer created stand in a list of their own, one line each.
- `RETIRED_PROMPTS` (`loader.rs`): prompt files of earlier versions, each with the file that took its place. A copy in an override layer is not read, and `retired_prompts` returns both names for the daemon's warning. When a prompt changes its protocol, or a template gets a field that the agent must not miss, give it a new name and add the pair there: `loopr init` copies prompts into the target, and that copy wins.
- `Work.guidance`: `build_for_implementer` renders its text as "Guidance from the Director", indented, and omits the section when there is none. `instructions.pmt` says how it ranks: below the criteria and the Brief, above the failure reasons. `build_for_reviewer` never renders it, so that a loosened criterion still has to pass a review that knows only the criteria.
- `StateSummary`: what a retry is told. `rejected_bundle_reason` renders indented as "Why The Last Attempt Did Not Pass", `prior_work` as "Prior Attempt's Work" (`PriorWorkSource` says whether the changes come from a Bundle or from an attempt that ended without one; then the carried paths, capped at `CARRIED_PATHS_CAP`, or the reason nothing was carried). The user message holds these facts; the rule for carried work is in the implementer's system prompt.

## Out of scope

- **LLM transport.** `context` builds `Message` vectors; `llm` sends them. No network here.
- **Tools.** `tools` runs them, and `agents` describes them to the model.
- **Ralph loops or orchestration decisions.** Those are in `agents` and `decomposer`.
- **Prompt content authoring.** Prompts are authored by humans and live in `.loopr/prompts/`; this crate loads and renders them.

## Rule

`context` is shared across multiple LLM-calling crates. If you find yourself implementing prompt assembly inside `agents` or `decomposer` directly, extract it into a `context::build_for_<role>` entry point so the other crate can share it.

This crate was extracted after the Architect's Round 3 finding: originally `ContextBuilder` lived in `agents`, but `decomposer` also calls LLMs and couldn't reach `agents` (reverse pipeline dep). Putting assembly into its own crate under both consumers solves the upstream-starvation problem without introducing cycles.

## Dependencies

`domain` (record types), `store` (to fetch historical context like prior Bundles), `llm` (for `Message`), `telemetry` (for span emission), workspace-shared (`serde`, `eyre`, `handlebars`, `include_dir`). Added via `cargo add` when first consumed.

It uses the `Message` type of `llm` and nothing else of it: no client, no call. `context` produces the Messages, and `llm` sends them.

## Instrumentation

`InlineContextBuilder::build_for_implementer` opens `context.build_for_implementer` at `debug` with `err` carrying `role = "implementer"` and `work_id`. After rendering, `system_chars`, `user_chars`, and `token_estimate` are recorded via `Span::current().record()` so a reader sees the budget the assembled context consumed.

`build_for_reviewer` mirrors the shape with `role = "reviewer"`, `bundle_id`, `work_id`, `diff_chars`, `noop_files_count`, `recorded_runs` (how many implementer runs the Bundle carries), plus the same post-render `system_chars` / `user_chars` / `token_estimate`.

Acceptance test: `tests/instrumentation.rs` drives both builders and asserts the spans + post-record fields.

## See also

- [../../CLAUDE.md](../../CLAUDE.md): project-wide rules and crate map
- [../../docs/vision.md](../../docs/vision.md): "Prompts" section for the three-layer override model and themed directory structure
- [.otto.yml](.otto.yml): scoped CI for this crate (`otto ci` inside this dir)
