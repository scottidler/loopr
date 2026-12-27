# decomposer

Goal into validated Plan into Spec/Phase/Work DAG. The middle-end of the pipeline.

## In scope

- `fn plan(goal: &Goal, ctx: &mut Context) -> Result<Plan>`: user intent to validated Plan
- `fn decompose(plan: &Plan, ctx: &mut Context) -> Result<WorkDag>`: Plan to typed Work DAG
- `DecomposeStrategy` trait and impls (e.g. `BriefDecompose`, `FullDecompose`), selected by config name
- Dependency resolution and cycle detection on the produced DAG
- The plan's items (`items.rs`): the goal is split into numbered items, and the model sees each number in its place in the plan. A lead-in, also a bullet such as "**Success criteria:**", is context of what is under it and no item. It binds with each of them (`copy.rs`).
- Their owners (`owners.rs`): the model assigns every item to a Work, as `plan_requirements` or `plan_criteria`, or to `background` with a reason. `assign_items` rejects a reply that leaves one out. It also rejects a goal, non-goal or decision in `background`, by the heading or lead-in above the item (`section.rs`; the innermost one decides), an acceptance criterion of the whole plan in `background`, and a success criterion of a "Phase N" or "Step N" that no Work building that phase owns. Two more cannot be background: an item of a phase that a Work builds, and a fenced block under "Proposed Solution". A line such as "**Model:** opus" builds nothing, and only the labels in `label.rs` are such lines. A goal, non-goal or decision with several owners cannot be in `plan_criteria`, because a criterion has no part. A table, quote or fenced block in `plan_criteria` is no fault: it becomes a requirement of that Work, whole, because the reply already says who owns it. Otherwise, whether an item went to the right Work is not checked. A goal with one item has nothing to assign, so its item gets no number and the check is skipped.
- An acceptance criterion of the whole plan can be background in two cases (`section.rs:is_beyond_a_work`): it is the line that says what was "Observed on main", or it can only be checked after the merge, release or install, or it is about the operator steps of the plan itself ("Operator steps 1 and 2 pass"). What only mentions an operator step belongs to a Work. A Work with such a criterion could never be accepted. Under a "Phase N", "Acceptance criteria" are its success criteria.
- A line that begins with "Observed on main:" is an item of its own, also right under its criterion without a blank line. It binds nobody, also under a goal: `section_of` gives it no section, so the frame, the review and the final audit agree. "**Success criteria:**" begins an item in the same way. The words before the colon can name another place or a date. In a phase that a Work builds it can be background.
- The planning doc (`doc.rs`): `read_doc(text, repo)` reads a `/plan:create` doc without a model. It gives the phases in their order, each with its heading, its model line and the numbers of its tasks, criteria and notes, and the operator steps before and after all phases. Or it gives a `Refused` with every reason, and each `Refusal` names the phase and says what to do. The items are those of `plan_items`, with the same numbers. An item in no phase and in no operator step is about the whole doc, and `frame.rs` finds its owner.
  - `doc/heading.rs`: "Phase 3: ..." begins a phase, "Phase 3 results" does not. Phases under alternatives, risks or an appendix are only talked about. The key of a phase is its heading: two can share a number, and no two can share a heading.
  - `doc/step.rs`: where an operator step belongs. "(after Phase 8)" in its heading counts more than its place in the doc. An item can be a step of its own (`steps_in`). A step between two phases is refused.
  - `doc/wording.rs`: the fixed words for "waits for a person" and "builds nothing". When it is in doubt, it refuses. `doc/repo.rs`: the `Repo:` line of a phase. Part 5 of `docs/plan/2026-12-26-plan-to-trusted-branch.md` has one sentence for each rule.
  - Test a new rule on many docs, not on the one that showed the need.
- The Works of a planning doc (`frame.rs`), for a Plan with `Plan.doc`: one per phase, titled with its heading, each depending on the one before. Code gives a phase its tasks and criteria, and the brief begins with the phases before and after it. The model fills in the rest with `submit_phases` (`frame/reply.rs`), from the prompts `decompose/doc/rules.pmt` and `plan.pmt`.
  - It sees numbers only in front of the items about the whole doc, and assigns only those (`Frame::open`). An item of a phase that the reply gives to another phase or to `background` is a fault.
  - `doc/background.rs` decides what is for no Work whatever the model says: operator steps, the notes of the phases, observations, alternatives, references and the known labels at the head of the doc. Never a goal, a non-goal or a decision.
  - `Frame::merge` puts the reply into the frame, and `owners.rs:assign_open_items` checks the result with the rules of a goal, with four differences. Nothing is checked about phases, because code assigned them. An item that a Work owns is no background, whatever else the reply says. A decision in `background` is accepted after one question (`frame/asked.rs`), and a goal or non-goal at once, because `goals.rs` asks about it. An acceptance criterion of the whole doc may be background: the phases are fixed, and it can be that none of them alone meets it. `BackgroundItem.checked_by_no_work` marks both, for the user. What the reader calls an item counts, not `phase_of`.
  - All faults of a reply come back in one error, up to 8 KiB.
  - **loopr insists once** (`frame/asked.rs`). A refusal has to protect the build from a wrong result. Two gaps cannot make it wrong, so each is refused once per split, and recorded when it comes back: a decision in `background` with a reason, because `binding_sentences` gives it to the final audit whoever owns it (goals and non-goals are asked about in `goals.rs`), and a path without a use, because it has no permission. Everything else is refused as often as it comes: an item that is missing altogether, a path that a task says to change. A question counts only when the model has seen it: not one that was cut off, and not after a call that broke off. With `DecomposerConfig.final_audit` false, no goal is accepted there. Never let code put one there by itself.
  - **Who owns a goal or a non-goal is decided by a call of its own** (`goals.rs:decide_owners`), after the reply about the phases was accepted. It is asked with the goals and the whole doc, where only the goals and the items of the phases have numbers (`decompose/doc/owners.pmt`, `goals.pmt`). For each owner it names items of that phase, and code checks whose items they are (`goals/reply.rs`). An owner without one is dropped. Whether an item fits the goal is not checked: `loopr show` prints it, and the final audit compares the goal with the branch.
    - Each goal is settled by itself. Only those without a usable answer are asked about again, at most twice.
    - A goal without an owner is asked about once and is background after that. With `final_audit` false it is refused.
    - The call never costs a Plan. A goal without a usable answer keeps the owners of the reply about the phases, and `Decomposition.unproven_owners` says so. A prompt of the user that cannot be rendered is still an error.
    - `Work.rule_items` keeps the items of each owner. A goal is never a criterion, wherever the first reply lists it.
    - Decisions and acceptance criteria of the whole doc stay with the reply about the phases.
  - **A reason that names a phase is followed** (`frame/reasons.rs:follow_reasons`). A decision in `background` whose reason says "built by Phase 2" goes to Phase 2, without a question: nothing else would bring it there. The same goes for a goal, and counts only when the call about the goals gives no answer. With several phases, each owner gets a `part` from code. `frame/named.rs` reads such a sentence, and in doubt it names nobody: a negation, "before", "or", a number that the doc does not have or has twice, "Phase 2 of" another doc. Several items with several phases in one reason are not dealt out. When you add a word there, test what it excludes too.
  - **A retry keeps what it leaves out** (`frame/answers.rs`). An item or a named path that the new reply does not mention at all keeps the last answer of the same split, when that one was valid. The new reply always counts where it says anything, and a wrong answer takes an older one away. An item in `background` that was only asked about has no answer yet. A folder is never taken over for a file in it, because a later reply can have narrowed it. All checks run on the completed reply.
  - Paths (`frame/paths.rs`): the reply says for every path that a phase names whether the phase changes, reads or only mentions it. `Work.files` are the ones to change, and `Work.sorted_paths` has them all. A path in backticks that the reply does not sort is a fault the first time, and in `Work.unsorted_paths` after that. The same name as in the doc sorts it, also when several files have that name. It is always a fault to give a change outside the repo or behind a symbolic link, a name to change or to read that can be several files, and a folder to change with a file in it that is only read. `domain::scope_allows` decides here what `agents` enforces later. The checks of a single path are in `tools::path`, because a request for more files uses them too.
  - A table or a fence among the criteria stays in the brief, and one criterion points to it, so that it judges the Work.
  - `max-children` does not count, and the file tree has up to 2,000 entries.
- Each Work keeps the numbers of its items (`plan_requirements`, `plan_criteria`), and its goals and non-goals as `rules`.
- `decompose` returns a `Decomposition`: the Works, and the background with text, headings, context and reason. The caller saves both.
- `binding_sentences` (`binding.rs`): what the final audit compares with the branch. Goals and non-goals, then decisions, then acceptance criteria, whatever the form of the item. A criterion that no Work owns and that `is_beyond_a_work` is left out. In a plan without goals and non-goals, the items that the Works own come first. It is never empty. `numbered_plan` shows the same numbers. `doc_sentences` gives every item with its place and whether it is a goal, a non-goal or a decision, for a request for more files. `sentences_named` gives any item by its number, for what the audit found broken.
- The copies (`copy.rs`): a Work's requirements go behind the model's text in `brief`, as the section "From the Plan", and its plan criteria behind the model's own. Each keeps its number, headings and context. A parent bullet stands there as `(context)`, which means "not a requirement of this Work" to both agents, or as `(criterion [N])` when it is one of the same Work. A lead-in has no number and stands there as `(for all below)`: it binds with what is under it. A criterion loses its line breaks and no other space. `This Work's part` is shown only when several Works own the item: a sole owner builds all of it.
- `tool.rs:read_with_list` also reads the list of a reply (`children`, `phases`) when it comes as a string with JSON in it, and logs a warning. It repairs nothing, and a field that is there twice is an error.
- Each of the two retries shows the model its last rejected reply and every fault of it at once. The error names the missing numbers first, because it is cut at `RETRY_ERROR_MAX_BYTES`.
- The decomposer's prompts, `decompose/work/` for a goal and `decompose/doc/` for a planning doc, each with `rules.pmt` and `plan.pmt`, and `owners.pmt` and `goals.pmt` in `doc/`. The files live in `context`; `prompt.rs` renders them.
- `judge/owners.rs`: the list of expected owners for the paid test `tests/live_plan_items.rs`, and its judge. Not part of the library. It was written before the first paid run, so never change it to fit a result.
- `judge/doc.rs`: the same for planning docs and the paid test `tests/live_plan_doc.rs`. `judge/doc/known.rs` has three docs of other public repos with the files that each phase has to change and the phases that share a goal, `judge/doc/verdict.rs` the pass condition (a missing shared goal or a phase without a Work fails, a missing file is only counted per phase), `judge/doc/others.rs` the docs that `LOOPR_PLAN_DOC_OTHERS` names and that get no verdict, and `judge/doc/tries.rs` saves each try outside the repo. Saved tries count only for the same code, prompts (also those of the user), model, docs and expectations. The docs and the file lists of their targets are in `tests/fixtures/doc`, copied word for word. `tests/live_plan_doc/replay.rs` puts the replies of the first two paid runs of 2026-12-27 through the product again (`tests/fixtures/replies.json`). `tests/live_plan_doc/owners.rs` pays only for the call about the goals, on saved replies. The cost cap is `agents/judge/paid.rs`, included by its path.
- This crate's own `Config` struct

## Out of scope

- Agent execution (`agents`): decomposer produces the plan-of-work and stops
- Bundle review, integration (`agents`, `integrator`)
- LLM transport (`llm`), tool trait + impls (`tools`), worktree lifecycle (`worktree`)
- Record persistence (`store`), record definitions (`domain`)
- Whether to run a decomposer at all (that's the driver's call in `loopr`)

## Rule

Output of this crate is a `WorkDag` that downstream stages can consume without re-validating its structure. If execution-time code is checking "is this DAG well-formed?", the check belongs here, at produce-time.

## Instrumentation

`decompose` is the golden `#[instrument]` example for the workspace: opens at `info` with `plan_id`, `goal_len`, `child_count` (Empty, recorded post-validation), `outcome` (Empty, recorded as `workspace_scan_failed` / `llm_failed` / `ok` / `cycle_detected` / `phases` / `refused` / etc. at the relevant return point). Helper functions all carry `debug` spans:

- `try_llm_once` (debug+err) — `system_chars`, `user_chars`.
- `collect_workspace_tree` — `target`, post-record `tree_chars`.
- `assemble_system` — `tree_chars`.
- `assemble_user` — `goal_len`, `retry`.
- `plan_items` — `plan_len`.
- `assign_items` — `item_count`.
- `decide_owners` (debug+err) — `goal_count`, `final_audit`.
- `resolve_deps` — `child_count`, `title_count`.

Cycle detection moved out of this crate to `domain::WorkGraph::from_edges` (re-keyed from titles to `WorkId`); the former `cycles.rs` is now `resolve.rs`, holding only `resolve_deps` + `normalize`. The `node_count`/`err` span lives on `WorkGraph::detect_cycle` in `domain`. See `docs/design/2026-05-31-workgraph-consolidation.md`.

Acceptance test: `tests/instrumentation.rs::decomposer_smoke_spans_decompose` drives one happy-path decomposition and asserts the outer span carries plan_id/goal_len/child_count/outcome and the helpers all fired.

**Visibility (2026-05-09 sweep).** Inner helpers (`collect_workspace_tree`, `resolve_deps`, `plan_items`, `assign_items`, `assemble_system`, `assemble_user`, `try_llm_once`) each emit a `debug!` on their success path so the span ancestry lands on a real `events.log` line (Phase 4 of `docs/design/2026-05-09-comprehensive-telemetry.md`). Operator grep patterns: [`docs/telemetry-grep-cookbook.md`](../../docs/telemetry-grep-cookbook.md).

## See also

- [../../CLAUDE.md](../../CLAUDE.md): project-wide rules and crate map
- [../../docs/vision.md](../../docs/vision.md): architectural shape
- [.otto.yml](.otto.yml): scoped CI for this crate (`otto ci` inside this dir)
