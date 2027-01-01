# domain

Records + FSM transition tables. The pure symbol layer of v5. No I/O, no persistence, no network.

## In scope

- Record types: `Plan`, `Spec`, `Phase`, `Work`, `Bundle`, `Tick`, and their FSMs
- Const transition tables with role guards via `#[derive(Fsm)]` from `crates/derive/`
- `Record` trait impls (the trait itself lives in `taskstore-traits`)
- `UnfinishedAttempt` on `Work`: why the last attempt without a Bundle ended, and where its changes are
- `FailureCause`: why a Work is blocked or an attempt failed. A closed set, and two equal causes are the same failure. `IntegrationFailed` with an unknown `kind` or `validated` is the exception: "not recorded" twice is not known to be the same. `Work.blocked_cause` has the cause of the last block, also `operator-abort` and `dependency-gave-up`, which end no attempt. Never derive it from `failure_reason`: the start of the daemon overwrites that one.
- `FailedAttempt` on `Work.failed_attempts`: a list that only grows. `ChangedFiles::Unknown` never means "no edit": ask `own_edit`, which answers `None` then. Which files differ from the attempt before is not stored: `FailedAttempt::differs_from` compares the stored content hashes.
- `Work::no_retry` (`stop.rs`): why the Director may order no further attempt. The last two failed attempts are the same failure, the operator stopped the Work, or a Work that it needs was given up. Before all of these, an open question for the operator. A new `FailureCause` has to decide there. It says something only while the Work is `Blocked`, and it does not bind the operator.
- `Work.guidance` is what the Director said for the current attempt, and `Work.carry_after` the attempt up to which no code is carried. Both are written with `Blocked -> Ready`, by `loopr`. An entry of the list copies the guidance, which the next order replaces.
- `Work.implementer_run` is the daemon process of the current attempt, written when it starts. `Bundle.implementer_run` is the same for the attempt that made the Bundle.
- `BackgroundItem` on `Plan`: an item of the plan that no Work owns, with its headings, its lead-ins and parent bullets, and the reason. `Plan.background` is `None` when it was not recorded, and an empty list when there is none.
- `SourceDoc` on `Plan.doc`: the Plan is from a planning doc, whose whole text is `Plan.goal`. Then each phase is one Work. It has what a person needs to see: the title, the phases with their `Model:` line, which chooses no model, and the operator steps before and after them. `None` is a Plan from a goal.
- `Amendment` (`amendment.rs`): one or more changes to the text of a Plan, with one proof, who wrote it, who was asked and who let it through. `Change.was` is copied from the plan by code. `ProposedChange` is what the Director or the author gives: a number and new words without a mark. `Plan.amendments` has them, the oldest first, and nothing is taken out. `Plan.goal` has the words of every applied one. `Plan::standing_of` is the one place that says whether one is applied, waits or is void. `decomposer::amendment` has the rules. `entry_mark` is the one place that says what a mark is: the reader of a plan in `decomposer` and the reader of the Director's answer in `agents` both ask it.
- `SortedPath` on `Work.sorted_paths`: what a path that the phase names is for. Only `PathUse::Change` is a permission, and those are the `Work.files` of the decomposition.
- `FileRequest` on `Work.file_requests`: a file that was asked for or added later, with its answer. A list that only grows. An allowed one is in `Work.files` too, written at once with its entry. `FileRequest.sentences` has what the Director says about each goal, non-goal and decision that names the file.
- `Work::open_questions`: an `ask` of the current attempt whose file is still not on the list by its own name. A folder does not close it, because below one only a file that another phase lists is asked for. It is read from the entries and never from the cause of the attempt. So another attempt and a file that is added close it, and nothing has to be marked.
- `Work.unsorted_paths`: paths that the phase names and the model did not sort. They give no permission.
- `BackgroundItem.checked_by_no_work`: an acceptance criterion, a goal, a non-goal or a decision of the whole plan that no Work owns.
- `Plan.branch` is the branch that its Works start from and are merged into, and `Plan.base_commit` where that branch was at the start. Both are `None` on a Plan from before them. `own_plan_branch` makes the name of a branch that loopr creates.
- `PlanStatus`: `Complete` is reached from `Auditing` alone, and only by the Reactor. No override skips the audit. `PlanStatus::is_live` (`Active` or `Auditing`) says that the Plan needs a runner; ask `Active` only for what builds Works.
- `Audit`: one round of the final audit of a Plan. `outcome` is `None` until it is finished, and `Audit::allows_completion_at` is the one check before `Auditing -> Complete`. `Work.fixes_audit` names the audit whose findings a Work fixes.
- `AuditSentence` on `Audit.sentences`: an item of the plan that binds the branch, with who looked at it (`looks`) or why nobody did (`unseen`). `SentenceKind::Rule` is a goal or a non-goal, and the Plan cannot complete while nobody has looked at one.
- `AuditReviewer` on `Audit.reviewers`: a reviewer with its outcome and what it cost. `Audit::spent_micros` is the sum. `Audit.degraded` says why an audit is worth less than a full one, one line each.
- `AuditFinding::judge` is the one place that sets `blocking`, from the proof and the `Opinion`. Proven on the new code, it blocks when the old code held, or when another reviewer says that the plan demands it (`needs_opinion`). One that blocked in the round before (`repeats`) is gone only when its proof holds. `Audit::is_blocked` counts the red `Audit.checks` too, which nobody can dismiss.
- `Direction` on `Audit.directions`: an answer of the Director after a repair that failed, with the findings and red checks that were open. A list that only grows, because `Work.direction` is a place in it. The answer does not say whether a repair was ordered from it: the Work does. `DirectionAnswer::Design` can have `changes`, new texts for items of the plan, with their `proof`. A row without a change has neither field.
- `Audit.follows` is the commit of the round before, whose proofs run again. It does not say what is due: `Audit::due` does. With `AuditDue::Broken`, only a sentence with `was_broken` needs a look of its own (`Audit::needs_own_look`), and `ReviewerJob::Fix` takes the place of `Branch` (`Audit::job_at_once`). `AuditDue::All` is the first round and the one after a change to the plan. A row from before the field is read from `follows`, so never read the field itself. `Audit.amendments` is how many changes were applied when the round began, and a `SentenceKind::Amended` is an item with new words. `ReviewerJob::Confirmation` is the cost and the end of a question, and no look, and so is `ReviewerJob::Direction` (`ReviewerJob::is_look`).
- `Audit::go_on_at`: an audit that goes on at the same commit keeps its looks and findings. At another one it loses them, and keeps the cost.
- `Proof`: the script of an `AuditFinding`, and its runs on the old and on the new code. They are no `CheckRun` records. `ProofRuns::verdict` computes what they say.
- Stalling a Plan goes through `Plan::stall`, which takes the reason. `transition` would leave `stalled_reason` empty. The reason goes when the Plan is active again.
- `BreakResult` on `Review.breaks`: one edit that removes the behaviour of a new test, and whether a check failed. Its checks are no `CheckRun` records, because `decide_accept` reads a red one as a failure. `Review.breaks_notes` says what the breaks leave open, or why none ran. `BreakResult.withdrawn` is the reason why the reviewer took back a break that no test can catch, and `BreakResult.blocking` says whether the break turned the accept into `ChangeRequested`. An old row does not say it, so read it with `Review::blocked`, which answers `None` when the verdict leaves it open. `Review::last_of` picks the newest of the reviews of one Bundle.
- `Work.plan_requirements` and `Work.plan_criteria`: the numbers of the plan items that the Work owns, never one in both. `Work.rules` (`PlanRule`): the goals and non-goals among them, with number, text and heading. All three are empty on a Work from before them and for a goal of one item.
- `RuleResult` on `Review.rules`: what a review found out about one of these. `proof` is the edit that violates the rule, with its own outcome. They are not in `Review.breaks`, because a break there can block and a rule never does.
- Shared enums: `Status`, `Role`, `Tier`
- Typed IDs: `PlanId`, `WorkId`, `SessionId`, `BundleId`, etc.
- Serde types with `deny_unknown_fields`
- This crate's own `Config` struct (composed into the top-level `Config` by `loopr`)

## Out of scope

- **Persistence / `Store`.** That lives in `store`. `domain` defines the types; `store` handles JSONL + SQLite + git hooks.
- LLM calls — those live in `llm`
- Tool execution — that's `tools`
- Git operations, worktree lifecycle — that's `worktree`
- Plan decomposition (`decomposer`), agent execution (`agents`), integration (`integrator`)
- Any orchestration decision (that's `loopr`)

## Rule

Source code in this crate must not `use` anything from `tokio`, `reqwest`, `ureq`, `rusqlite`, or any I/O-bound dependency. The Round 1 Architect critique — "a pure symbol layer should not host SQLite caches and JSONL files" — is what drove extracting `Store` into its own crate; don't re-introduce the coupling.

## Dependency on `taskstore-traits`

`domain` depends on `taskstore-traits` only (not the full `taskstore` crate). The traits crate holds `Record`, `IndexValue`, `Filter`, `FilterOp` — pure `serde` + `std`, no I/O. This is a foundational dep, same category as `serde::Serialize`: it's what makes domain records persistable by downstream layers.

The dep is declared in the root `[workspace.dependencies]` block as a git source pinned to a flat tag (`tag = "v0.5.0"`; all three taskstore crates share the same workspace tag) and inherited here via `workspace = true`. Never declare a second independent source for `taskstore-traits` in this crate — the root declaration is load-bearing for the same-commit guarantee (see `../../docs/taskstore-integration.md` for the split-brain failure mode and why branch-tracking is rejected here).

## Instrumentation

Every FSM transition method (`Plan::transition`, `Plan::override_status`, `Work::transition`, `Work::override_status`, `Bundle::transition`, `Bundle::override_status`) opens a `debug` span with `ret` + `err` carrying `record_kind`, `record_id`, `from`, `target`, `role`. Override variants additionally carry `override_ = true`. A rejected transition's `err` line records the FSM failure with both states present, so the caller's `warn!`/`error!` does not need to re-format the FSM error to be useful.

This is the only crate-internal instrumentation in `domain`. The crate stays I/O-free: events emit through the caller's tracing subscriber via `tracing` (workspace dep, no I/O of its own at this layer).

## See also

- [../../CLAUDE.md](../../CLAUDE.md): project-wide rules and crate map
- [../../docs/vision.md](../../docs/vision.md): architectural shape, "Target Repo Layout" for how `domain` types land on disk via `store`
- [.otto.yml](.otto.yml): scoped CI for this crate (`otto ci` inside this dir)
