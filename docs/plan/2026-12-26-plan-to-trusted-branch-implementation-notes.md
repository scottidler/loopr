# Implementation notes: From a plan to a branch I can trust

## Phase 1: One runner per Plan, and no missed shutdown

### Design decisions

- One module owns every runner: `daemon/runner.rs`. `start` replaces the two copies of the code that started a Director (`transport/handler.rs`, `daemon/startup.rs`), and `plan.create` uses it too.
- What follows a job is read from the store alone (`runner.rs:look`): no Works, a decomposition; Works, a Director; all finished, `Complete`. The job itself only says whether it is done, gave up, or broke (`Ended`).
- A revival holds the lock of the registry from before its write until "run again" is set (`handler.rs:handle_plan_override`). With only `start` under the lock, the Director that has just stalled the Plan could see it active again without "run again", and stall it once more.
- The three results: a job that broke starts again, at most `agents.director.max-restarts` times in a row, after the pause that the Director uses between its restarts. A job that gave up stalls the Plan. Over the budget, nothing runs.
- A stall that cannot be saved is a job of its own, tried until it is saved or the daemon ends. It costs no model call.
- A decomposition no longer stalls the Plan itself. It returns the reason, and the runner stalls. So a decomposition whose Plan was stalled and revived in the meantime does not stall it with an old reason.
- `agents::Shutdown` holds the flag and the `Notify` together, so that nobody can wait on the bare `Notify`. The daemon's signal watcher, `DaemonHandle` and the stand-in of the tests all end a run through `Shutdown::request`.
- The status is read again before the notes of the operator are marked as read (`director.rs:iterate`). Otherwise a note would be lost with the reply that is not carried out.
- A start of the daemon that cannot read the Plans fails (`daemon/startup.rs`). It used to log a warning and go on, with active Plans and no Director.
- The trace and its timeline say when a pass did nothing because the Plan is not active or the daemon ends.

### Deviations

- `implementer_abort_handles` keeps a list per Work. A revival now starts `Ready` Works, and one of them can have an order in the queue already. The store lets only one begin, but the second order replaced the abort handle of the first, so `loopr work override <id> --status blocked` could have missed the running one.
- A Plan whose old background cannot be cleared at a start of the daemon stalls. Before, it stayed active without a runner until the next start, and `restart_waits_when_the_old_background_cannot_be_cleared` pinned that. The test is now `restart_stalls_when_the_old_background_cannot_be_cleared`.
- `budget.reset` resumes every active Plan and not only those that wait. A Plan with a running Director can have Works that the budget held back.
- `rusqlite` is a new dev-dependency of `loopr`, for the tests that need Works which cannot be read. The doc says "no new crate". It was in `Cargo.lock` already, through taskstore, in the same version.
- The log lines of a decomposition have no `request_id` any more, because a runner has no request. They have the `plan_id`, and `ipc.plan_create` logs both.
- `trace_stages.rs` waited for the pass of the Director that finds the goal done. The integrator can complete the Plan first, and then the last pass finds a Plan that is not active. The test takes either.

### Tradeoffs

- "Run again" makes the runner look into the store when it ends, vs. a second runner that waits for the first: one place decides, and a needless look costs two reads.
- One lock for all Plans vs. one per Plan: it is held for a few reads and at most one write, and never across a model call.
- A `Complete` that fails too often stalls the Plan vs. trying it forever: a Plan with all Works done but no `Complete` should be visible. A revival completes it.

### Open questions

- `loopr budget reset` cannot raise the cap. The cap is read once, at the start of the daemon, and the cost of a process only grows. So the reset wakes the Plan, finds the budget exceeded and lets it wait again. What helps today is a higher cap and a restart of the daemon, which resumes the Plan. Shall `budget reset` read the cap from the config again?
- The pause between two tries of the integrator and the accept loop still wait on the bare `Notify`, with a short gap in which a shutdown can be missed. The doc names only the Director. Shall they use `Shutdown::wait` too?

### Tests proven to fail

None of the bugs had been reproduced before. Each break takes one fix out again.

```bite
[
  {
    "break": "the Director starts a pass on a stalled Plan",
    "file": "crates/agents/src/director.rs",
    "old": "if !plan_is_active(plan_id, &deps.store).await? {\n            stage",
    "new": "if false {\n            stage",
    "run": "cargo test -p agents --lib -- a_pass_on_a_stalled_plan_does_nothing",
    "tests": [
      "a_pass_on_a_stalled_plan_does_nothing"
    ]
  },
  {
    "break": "the Director carries out a reply to a stalled Plan",
    "file": "crates/agents/src/director.rs",
    "old": "if !plan_is_active(plan_id, &deps.store).await? {\n                        stage",
    "new": "if false {\n                        stage",
    "run": "cargo test -p agents --lib -- a_reply_to_a_plan_stalled_during_the_call_is_not_carried_out",
    "tests": [
      "a_reply_to_a_plan_stalled_during_the_call_is_not_carried_out"
    ]
  },
  {
    "break": "the Director does not read the flag before a call",
    "file": "crates/agents/src/director.rs",
    "old": "if deps.shutdown.requested() {",
    "new": "if false {",
    "run": "cargo test -p agents --lib -- a_shutdown_during_a_call_ends_the_director_after_that_call",
    "tests": [
      "a_shutdown_during_a_call_ends_the_director_after_that_call"
    ]
  },
  {
    "break": "a wait does not read the flag, so it misses an earlier request",
    "file": "crates/agents/src/shutdown.rs",
    "old": "if self.requested() {",
    "new": "if false {",
    "run": "cargo test -p agents --lib -- a_request_before_the_wait_is_heard",
    "tests": [
      "a_request_before_the_wait_is_heard"
    ]
  },
  {
    "break": "a wait ends without a request",
    "file": "crates/agents/src/shutdown.rs",
    "old": "if self.requested() {",
    "new": "if true {",
    "run": "cargo test -p agents --lib -- only_a_request_ends_the_wait",
    "tests": [
      "only_a_request_ends_the_wait"
    ]
  },
  {
    "break": "the Director of the daemon sleeps on after a shutdown during its call",
    "file": "crates/agents/src/shutdown.rs",
    "old": "if self.requested() {",
    "new": "if false {",
    "run": "cargo test -p loopr --test one_runner -- a_shutdown_during_a_model_call_ends_the_director_after_that_call",
    "tests": [
      "a_shutdown_during_a_model_call_ends_the_director_after_that_call"
    ]
  },
  {
    "break": "a start next to a running runner starts a second one",
    "file": "crates/loopr/src/daemon/runner.rs",
    "old": "if runners.run_again(&plan_id) {",
    "new": "if runners.run_again(&plan_id) && false {",
    "run": "cargo test -p loopr --test one_runner -- a_stall_and_a_revival_during_a_model_call_leave_one_director a_revival_during_a_decomposition_leaves_one_set_of_works",
    "tests": [
      "a_stall_and_a_revival_during_a_model_call_leave_one_director",
      "a_revival_during_a_decomposition_leaves_one_set_of_works"
    ]
  },
  {
    "break": "the runner that ends does not see that it has to run again",
    "file": "crates/loopr/src/daemon/runner.rs",
    "old": "let again = runners.take_again(plan_id);",
    "new": "let again = runners.take_again(plan_id) && false;",
    "run": "cargo test -p loopr --test one_runner -- a_revival_between_the_directors_stall_and_its_end_is_not_lost",
    "tests": [
      "a_revival_between_the_directors_stall_and_its_end_is_not_lost"
    ]
  },
  {
    "break": "a revival takes unreadable Works for no Works",
    "file": "crates/loopr/src/transport/handler.rs",
    "old": "Err(e) if revived => {",
    "new": "Err(e) if revived && false => {",
    "run": "cargo test -p loopr --test one_runner -- a_revival_whose_works_cannot_be_read_is_refused",
    "tests": [
      "a_revival_whose_works_cannot_be_read_is_refused"
    ]
  },
  {
    "break": "nobody checks whether the Works are finished",
    "file": "crates/loopr/src/daemon/runner.rs",
    "old": "if is_finished(&works) {",
    "new": "if is_finished(&works) && false {",
    "run": "cargo test -p loopr --test one_runner -- a_revival_of_a_plan_whose_works_are_done_completes_it a_complete_that_cannot_be_saved_is_tried_again",
    "tests": [
      "a_revival_of_a_plan_whose_works_are_done_completes_it",
      "a_complete_that_cannot_be_saved_is_tried_again"
    ]
  },
  {
    "break": "nothing follows a `Complete` that failed without a Director",
    "file": "crates/loopr/src/daemon/context/completion.rs",
    "old": "runner::start(&ctx, &work.parent_id).await;",
    "new": "drop(runner::start(&ctx, &work.parent_id));",
    "run": "cargo test -p loopr --test one_runner -- a_complete_that_fails_without_a_director_is_tried_again",
    "tests": [
      "a_complete_that_fails_without_a_director_is_tried_again"
    ]
  },
  {
    "break": "the same job starts again without a limit",
    "file": "crates/loopr/src/daemon/runner.rs",
    "old": "if *failures > limit {",
    "new": "if *failures > limit && false {",
    "run": "cargo test -p loopr --test one_runner -- a_complete_that_fails_too_often_stalls_the_plan a_director_that_panicked_starts_again",
    "tests": [
      "a_complete_that_fails_too_often_stalls_the_plan",
      "a_director_that_panicked_starts_again"
    ]
  },
  {
    "break": "a stall that could not be saved is dropped",
    "file": "crates/loopr/src/daemon/runner.rs",
    "old": "trying again\");\n            Some(Job::Stall(reason))",
    "new": "trying again\");\n            None",
    "run": "cargo test -p loopr --test one_runner -- a_stall_that_cannot_be_saved_is_saved_later",
    "tests": [
      "a_stall_that_cannot_be_saved_is_saved_later"
    ]
  },
  {
    "break": "a stall that could not be saved is dropped, at a start of the daemon",
    "file": "crates/loopr/src/daemon/runner.rs",
    "old": "trying again\");\n            Some(Job::Stall(reason))",
    "new": "trying again\");\n            None",
    "run": "cargo test -p loopr --test director_reconcile -- restart_stalls_when_the_old_background_cannot_be_cleared",
    "tests": [
      "restart_stalls_when_the_old_background_cannot_be_cleared"
    ]
  },
  {
    "break": "a Director without restarts left just ends",
    "file": "crates/loopr/src/daemon/runner/director.rs",
    "old": "Ended::GaveUp(format!(\"the Director failed after",
    "new": "Ended::Broke(format!(\"the Director failed after",
    "run": "cargo test -p loopr --test one_runner -- a_director_without_restarts_left_stalls_the_plan",
    "tests": [
      "a_director_without_restarts_left_stalls_the_plan"
    ]
  },
  {
    "break": "a panic of the Director is not tried again",
    "file": "crates/loopr/src/daemon/runner/director.rs",
    "old": "Ended::Broke(format!(\"the Director panicked",
    "new": "Ended::GaveUp(format!(\"the Director panicked",
    "run": "cargo test -p loopr --test one_runner -- a_director_that_panicked_starts_again",
    "tests": [
      "a_director_that_panicked_starts_again"
    ]
  },
  {
    "break": "a runner takes unreadable Works for no Works",
    "file": "crates/loopr/src/daemon/runner.rs",
    "old": "Err(e) => return Some(Job::Stall(format!(\"the Works of the Plan could not be read: {e}\"))),",
    "new": "Err(_) => return Some(Job::Decompose(Box::new(plan))),",
    "run": "cargo test -p loopr --test one_runner -- a_plan_whose_works_cannot_be_read_after_a_panic_stalls",
    "tests": [
      "a_plan_whose_works_cannot_be_read_after_a_panic_stalls"
    ]
  },
  {
    "break": "a reset of the budget starts nothing",
    "file": "crates/loopr/src/transport/handler.rs",
    "old": "if let Err(e) = runner::resume_active_plans(ctx).await {",
    "new": "if let Err(e) = Ok::<(), StoreError>(()) {",
    "run": "cargo test -p loopr --test one_runner -- a_plan_over_the_budget_waits_for_the_reset",
    "tests": [
      "a_plan_over_the_budget_waits_for_the_reset"
    ]
  },
  {
    "break": "the budget does not hold back a Director",
    "file": "crates/loopr/src/daemon/runner.rs",
    "old": "if ctx.budget_blocks_spawn(\"director\", plan_id.as_ref()) {",
    "new": "if false {",
    "run": "cargo test -p loopr --test one_runner -- a_plan_over_the_budget_waits_for_the_reset",
    "tests": [
      "a_plan_over_the_budget_waits_for_the_reset"
    ]
  },
  {
    "break": "an Implementer starts without a look at the Plan",
    "file": "crates/loopr/src/daemon/context.rs",
    "old": "if !self.plan_is_active(&work).await {",
    "new": "if !self.plan_is_active(&work).await && false {",
    "run": "cargo test -p loopr --test one_runner -- a_work_marked_ready_on_a_stalled_plan_starts_with_the_revival a_queued_order_does_not_start_a_work_of_a_stalled_plan",
    "tests": [
      "a_work_marked_ready_on_a_stalled_plan_starts_with_the_revival",
      "a_queued_order_does_not_start_a_work_of_a_stalled_plan"
    ]
  },
  {
    "break": "a revival and a start of the daemon leave the Ready Works",
    "file": "crates/loopr/src/daemon/context/siblings.rs",
    "old": "WorkStatus::Ready => ready_too,",
    "new": "WorkStatus::Ready => ready_too && false,",
    "run": "cargo test -p loopr --test one_runner -- a_work_marked_ready_on_a_stalled_plan_starts_with_the_revival a_start_of_the_daemon_starts_the_ready_works",
    "tests": [
      "a_work_marked_ready_on_a_stalled_plan_starts_with_the_revival",
      "a_start_of_the_daemon_starts_the_ready_works"
    ]
  },
  {
    "break": "an abort stops only one of two orders",
    "file": "crates/loopr/src/transport/handler.rs",
    "old": "handles.iter().for_each(",
    "new": "handles.iter().take(1).for_each(",
    "run": "cargo test -p loopr --lib -- work_override_abort_inprogress_fires_handle_and_stamps_operator_abort",
    "tests": [
      "work_override_abort_inprogress_fires_handle_and_stamps_operator_abort"
    ]
  },
  {
    "break": "the timeline does not say that the Plan is not active",
    "file": "crates/loopr/src/logs/trace/events.rs",
    "old": "output[\"plan_inactive\"] == true",
    "new": "output[\"plan_inactive\"] == false",
    "run": "cargo test -p loopr --lib -- a_pass_of_the_director_says_why_it_did_nothing",
    "tests": [
      "a_pass_of_the_director_says_why_it_did_nothing"
    ]
  }
]
```

## Phase 1: answers to the open questions

- `budget reset` stays as it is: `loopr init` already documents that the cap has to be raised too, and a cap that is re-read at runtime is not part of this plan.
- The integrator's backoff, the accept loop, the client connections and the pool reaper keep the bare `Notify`: none of them pays for a model call while it misses a shutdown, and the doc names only the Director.

## Phase 2: An attempt owns its Bundle

### Design decisions

- `daemon/context/attempt.rs` owns the start and the end of an attempt. Every arm that blocked a Work whose attempt can have a Bundle now goes through `fail_attempt`, and the operator's abort and the recovery of a lost Implementer through `end_attempt`. Both writes happen under the git lock.
- Only a Bundle in `Integrating` is looked up in git. The status is saved before the merge begins, so an earlier status proves that nothing landed, also when git does not answer.
- Whether a merge that landed is green comes from the stored `CheckRun`s (`integrator/src/landed.rs:validation_of`), against the commands that are configured now. A command without a run is "unknown". Nothing is validated again while an attempt ends.
- The next sweep tries a Bundle that could not be told by integrating it again. The integrator adopts a merge that landed and validates it, which is also what a restart does. So a revival of a Plan that stalled over a red merge validates it again and goes on when it is green.
- The integrator checks the attempt under the git lock (`lib.rs:refuse_old_attempts`), because it can wait for the lock while the attempt ends. The daemon settles a Bundle that was refused, so that no sweep brings it again.
- A repair reads which tasks are alive before it reads the records. A task that is gone has written its Work.
- `Plan.branch` holds the name also when loopr made the branch, and `integrator::branch_of` is the only place that knows what a Plan without the field had.
- `plan create` reads the name of the branch first and then the commit of that name, not of `HEAD`. The integrator can check out another branch in between, and waiting for the git lock could take longer than the client waits.

### Deviations

- The Reviewer's refusal is in `daemon/context.rs:spawn_reviewer_for_bundle` and not in `agents/src/reviewer.rs`. It has to come before the triage and before the repair of the Work, which would pull a running attempt into `InReview`. `run_reviewer` follows at once, so a second check there would find nothing. `accept_bundle` refuses too.
- "The branch of another Plan" is one that starts with `loopr/plan-`. Without an integration branch, every Plan is on the operator's own branch, and a comparison with `Plan.branch` would refuse each second Plan for ever.
- Without an integration branch, a target with a detached `HEAD` is refused, because a Work could not start from the branch by name. Before, the Plan was merged onto the detached commit.
- A merge that landed for an attempt that is over (possible only in records of an older loopr, or when the operator gives the Work up during the merge) stalls the Plan whatever its validation says, and its Bundle becomes `Superseded`. The table does not name this case. It is said once, because every revival would stall the Plan again.
- The integrator reads the Bundle again between two tries. It tried again with the old version, which was stale for ever after a first write. With the new table, one failed write of a validation run would have stalled the Plan.
- The sweep brings back a Bundle in `Integrating` without an integrator, not only an `Accepted` one.
- `Worktree::seq` is now `attempt`, also in the spans. `Worktree::create` gets the number and no longer looks for a free one. Three tests that pinned the search for a free number are replaced by `create_uses_the_number_it_is_given_or_fails`.
- `change_requested_retry_carries_the_rejected_work` advanced the base through the checkout of the target. It now commits to the Plan's branch. `unrecreatable_checkout_blocks_the_work_without_a_review` pinned a Bundle that stays `Triaged`, and now expects `Superseded`.
- A blocked Work now always has a reason of its own attempt. After a review, or after the integrator, `blocked_reason` kept the one of an earlier attempt.
- `WorkSpawner` moved to `agents/src/director/spawner.rs`, because `director.rs` was close to the line limit.

### Tradeoffs

- A Work that starts during a validation waits for it, vs. a lock only around the merge: the doc asks for the lock, and a worktree from before the merge would miss that Work.
- An `InReview` Work stays there when its records cannot be read, vs. blocking it anyway: a retry would start next to a Bundle that can still be merged.
- The retry reads its feedback from the Review and not from the new status, so the table of `retry.rs` is unchanged.

### Open questions

- After a Plan, the target stays on `loopr/plan-<id>`, so the next `loopr plan create` is refused until the operator checks out another branch. That is what the doc asks for. Shall the integrator go back to the earlier branch when a Plan is complete?

### Tests proven to fail

None of the bugs had been reproduced before. Each break takes one fix out again.

```bite
[
  {
    "break": "every attempt gets the branch of attempt 1",
    "file": "crates/worktree/src/parse.rs",
    "old": "format!(\"{BRANCH_PREFIX}{work_id}-{attempt}\")",
    "new": "format!(\"{BRANCH_PREFIX}{work_id}-{}\", attempt.min(1))",
    "run": "cargo test -p worktree --lib -- create_uses_the_number",
    "tests": [
      "create_uses_the_number_it_is_given_or_fails"
    ]
  },
  {
    "break": "the folder of a worktree does not name its attempt",
    "file": "crates/worktree/src/ops.rs",
    "old": "worktree_root.join(format!(\"{work_id}-{attempt}\"))",
    "new": "worktree_root.join(format!(\"{work_id}\"))",
    "run": "cargo test -p worktree --lib -- create_creates create_succeeds",
    "tests": [
      "try_create_creates_worktree_and_branch",
      "create_succeeds_on_fresh_repo"
    ]
  },
  {
    "break": "every Bundle counts as one of the current attempt",
    "file": "crates/worktree/src/lib.rs",
    "old": "== Some(work.attempt_count)",
    "new": ".is_some()",
    "run": "cargo test -p worktree --lib -- a_bundle_belongs",
    "tests": [
      "a_bundle_belongs_to_the_attempt_in_its_branch_name"
    ]
  },
  {
    "break": "the branch of a Plan has another name",
    "file": "crates/domain/src/plan.rs",
    "old": "pub const PLAN_BRANCH_PREFIX: &str = \"loopr/plan-\";",
    "new": "pub const PLAN_BRANCH_PREFIX: &str = \"loopr/p-\";",
    "run": "cargo test -p domain --test plan -- a_plan_from_before",
    "tests": [
      "a_plan_from_before_the_branch_field_loads"
    ]
  },
  {
    "break": "every ancestor counts as a merge of the Bundle",
    "file": "crates/integrator/src/landed.rs",
    "old": "git::find_adopting_merge(target, head, ref_name, git_timeout).await",
    "new": "Ok(Some(head.to_string()))",
    "run": "cargo test -p integrator --lib -- only_a_merge",
    "tests": [
      "only_a_merge_of_this_bundle_on_the_branch_of_the_plan_counts"
    ]
  },
  {
    "break": "the Tick of an adopted merge does not name it",
    "file": "crates/integrator/src/landed.rs",
    "old": "vec![(bundle.id.clone(), merge_commit.clone())]",
    "new": "vec![(bundle.id.clone(), String::new())]",
    "run": "cargo test -p integrator --lib -- adopting_writes",
    "tests": [
      "adopting_writes_the_tick_and_the_merged_bundle"
    ]
  },
  {
    "break": "the stored branch of a Plan is not used",
    "file": "crates/integrator/src/landed.rs",
    "old": "Some(branch) => Ok(branch.clone()),",
    "new": "Some(_) => Ok(own_plan_branch(&plan.id)),",
    "run": "cargo test -p integrator --lib -- integrate_merges a_plan_from_before",
    "tests": [
      "integrate_merges_into_the_branch_of_the_plan",
      "a_plan_from_before_the_field_has_the_branch_it_had"
    ]
  },
  {
    "break": "the integrator takes a Bundle of any attempt",
    "file": "crates/integrator/src/lib.rs",
    "old": "if !worktree::is_current_attempt(&work, bundle) {",
    "new": "if !worktree::is_current_attempt(&work, bundle) && false {",
    "run": "cargo test -p integrator --lib -- integrate_refuses",
    "tests": [
      "integrate_refuses_a_bundle_that_is_not_from_the_current_attempt"
    ]
  },
  {
    "break": "the oldest run of a command counts",
    "file": "crates/integrator/src/landed.rs",
    "old": ".max_by_key(|r| r.created_at)",
    "new": ".min_by_key(|r| r.created_at)",
    "run": "cargo test -p integrator --lib -- validation_reads",
    "tests": [
      "validation_reads_the_newest_run_of_every_command"
    ]
  },
  {
    "break": "the sweep orders no repair",
    "file": "crates/agents/src/director/reconcile.rs",
    "old": "spawner.repair_work_in_review(w.id.clone());",
    "new": "",
    "run": "cargo test -p agents --lib -- reconcile_repairs",
    "tests": [
      "reconcile_repairs_a_work_in_review_whose_bundle_has_ended"
    ]
  },
  {
    "break": "the sweep leaves an integrating Bundle",
    "file": "crates/agents/src/director/reconcile.rs",
    "old": "matches!(b.status, BundleStatus::Accepted | BundleStatus::Integrating)",
    "new": "matches!(b.status, BundleStatus::Accepted)",
    "run": "cargo test -p agents --lib -- reconcile_brings_back",
    "tests": [
      "reconcile_brings_back_an_integrating_bundle_without_an_integrator"
    ]
  },
  {
    "break": "a detached target is read as a branch",
    "file": "crates/loopr/src/daemon/git.rs",
    "old": "[\"symbolic-ref\", \"--quiet\", \"--short\", \"HEAD\"]",
    "new": "[\"rev-parse\", \"--abbrev-ref\", \"HEAD\"]",
    "run": "cargo test -p loopr --lib -- checked_out_names",
    "tests": [
      "checked_out_names_the_branch_and_its_commit"
    ]
  },
  {
    "break": "a failed validation without a reason is not named",
    "file": "crates/loopr/src/daemon/context/attempt.rs",
    "old": "r.executor == Role::Integrator && !r.passed()",
    "new": "r.executor == Role::Integrator && r.passed()",
    "run": "cargo test -p loopr --lib -- the_cause_of",
    "tests": [
      "the_cause_of_a_repaired_work_comes_from_the_records"
    ]
  },
  {
    "break": "the start of the daemon repairs nothing",
    "file": "crates/loopr/src/daemon/startup.rs",
    "old": "Box::pin(repair_works_in_review(ctx)).await;",
    "new": "drop(Box::pin(repair_works_in_review(ctx)));",
    "run": "cargo test -p loopr --test attempt_ownership -- a_crash_after_the_first_write_is_repaired_at_the_start_once",
    "tests": [
      "a_crash_after_the_first_write_is_repaired_at_the_start_once"
    ]
  },
  {
    "break": "the order of the sweep repairs nothing",
    "file": "crates/loopr/src/daemon/context/spawner.rs",
    "old": "tasks.spawn(async move { repairing.repair_work_in_review(&work_id).await });",
    "new": "tasks.spawn(async move { drop(repairing.repair_work_in_review(&work_id)) });",
    "run": "cargo test -p loopr --test attempt_ownership -- the_sweep_of_the_director_repairs_it_too_once",
    "tests": [
      "the_sweep_of_the_director_repairs_it_too_once"
    ]
  },
  {
    "break": "a failed attempt leaves its Bundles open",
    "file": "crates/loopr/src/daemon/context/attempt.rs",
    "old": "Ok(open) if open.is_empty() => return Ok((None, Settled::All)),",
    "new": "Ok(open) if open.is_empty() || true => return Ok((None, Settled::All)),",
    "run": "cargo test -p loopr --test attempt_ownership -- a_bundle_that_has_not_landed_is_superseded_and_never_merged an_attempt_that_is_stopped_settles_the_bundle_it_had_saved",
    "tests": [
      "a_bundle_that_has_not_landed_is_superseded_and_never_merged",
      "an_attempt_that_is_stopped_settles_the_bundle_it_had_saved"
    ]
  },
  {
    "break": "an abort by the operator settles nothing",
    "file": "crates/loopr/src/transport/handler.rs",
    "old": "let written = if is_abort {",
    "new": "let written = if is_abort && false {",
    "run": "cargo test -p loopr --test attempt_ownership -- an_attempt_that_is_stopped_settles_the_bundle_it_had_saved",
    "tests": [
      "an_attempt_that_is_stopped_settles_the_bundle_it_had_saved"
    ]
  },
  {
    "break": "a green merge that landed is not adopted",
    "file": "crates/loopr/src/daemon/context/attempt.rs",
    "old": "Validation::Green => return self.adopt(work, &bundle, branch, merge_commit).await,",
    "new": "Validation::Green => return Settled::No,",
    "run": "cargo test -p loopr --test attempt_ownership -- a_green_bundle_that_has_landed_is_adopted",
    "tests": [
      "a_green_bundle_that_has_landed_is_adopted"
    ]
  },
  {
    "break": "a red merge that landed stalls nothing",
    "file": "crates/loopr/src/daemon/context/attempt.rs",
    "old": "if !self.stall_plan(&work.parent_id, reason.clone()).await || current {",
    "new": "if current {",
    "run": "cargo test -p loopr --test attempt_ownership -- a_landed_bundle_that_is_red_or_unknown_stalls_the_plan",
    "tests": [
      "a_landed_bundle_that_is_red_or_unknown_stalls_the_plan"
    ]
  },
  {
    "break": "a Bundle that landed and was given up is brought again",
    "file": "crates/loopr/src/daemon/context/attempt.rs",
    "old": "self.supersede(bundle, &reason).await",
    "new": "Settled::No",
    "run": "cargo test -p loopr --test attempt_ownership -- a_landed_bundle_of_a_work_that_was_given_up_stalls_the_plan_once",
    "tests": [
      "a_landed_bundle_of_a_work_that_was_given_up_stalls_the_plan_once"
    ]
  },
  {
    "break": "what cannot be told counts as not landed",
    "file": "crates/loopr/src/daemon/context/attempt.rs",
    "old": "the Bundle stays as it is\");\n                    return Settled::No;",
    "new": "the Bundle stays as it is\");",
    "run": "cargo test -p loopr --test attempt_ownership -- a_bundle_of_which_it_cannot_be_told_waits_for_the_next_sweep",
    "tests": [
      "a_bundle_of_which_it_cannot_be_told_waits_for_the_next_sweep"
    ]
  },
  {
    "break": "the Reviewer takes a Bundle of any attempt",
    "file": "crates/loopr/src/daemon/context.rs",
    "old": "if !worktree::is_current_attempt(&work, &bundle) {",
    "new": "if !worktree::is_current_attempt(&work, &bundle) && false {",
    "run": "cargo test -p loopr --test attempt_ownership -- an_old_bundle_does_not_touch_the_running_attempt",
    "tests": [
      "an_old_bundle_does_not_touch_the_running_attempt"
    ]
  },
  {
    "break": "a refused Bundle stays open",
    "file": "crates/loopr/src/daemon/context/integration.rs",
    "old": "self.refuse_bundle(&bundle.id).await;",
    "new": "",
    "run": "cargo test -p loopr --test attempt_ownership -- an_old_bundle_does_not_touch_the_running_attempt",
    "tests": [
      "an_old_bundle_does_not_touch_the_running_attempt"
    ]
  },
  {
    "break": "the integrator tries again with the old Bundle",
    "file": "crates/loopr/src/daemon/context/integration.rs",
    "old": "Ok(current) => bundle = current,",
    "new": "Ok(_) => {}",
    "run": "cargo test -p loopr --test attempt_ownership -- the_integrator_tries_again_with_the_bundle_as_it_is_now",
    "tests": [
      "the_integrator_tries_again_with_the_bundle_as_it_is_now"
    ]
  },
  {
    "break": "a Work starts from what the target has checked out",
    "file": "crates/loopr/src/daemon/context/attempt.rs",
    "old": "format!(\"refs/heads/{branch}\")",
    "new": "\"HEAD\".to_string()",
    "run": "cargo test -p loopr --test attempt_ownership -- a_work_starts_from_the_branch_of_its_plan",
    "tests": [
      "a_work_starts_from_the_branch_of_its_plan"
    ]
  },
  {
    "break": "the start of a Work does not wait for the git lock",
    "file": "crates/loopr/src/daemon/context/attempt.rs",
    "old": "let _git = self.git_lock.lock().await;\n        let branch",
    "new": "let branch",
    "run": "cargo test -p loopr --test attempt_ownership -- the_start_of_a_work_holds_the_git_lock_until_the_worktree_exists",
    "tests": [
      "the_start_of_a_work_holds_the_git_lock_until_the_worktree_exists"
    ]
  },
  {
    "break": "the lock is given back before the worktree exists",
    "file": "crates/loopr/src/daemon/context/attempt.rs",
    "old": "let _git = self.git_lock.lock().await;\n        let branch",
    "new": "drop(self.git_lock.lock().await);\n        let branch",
    "run": "cargo test -p loopr --test attempt_ownership -- the_start_of_a_work_holds_the_git_lock_until_the_worktree_exists",
    "tests": [
      "the_start_of_a_work_holds_the_git_lock_until_the_worktree_exists"
    ]
  },
  {
    "break": "the number is the next free one",
    "file": "crates/loopr/src/daemon/context/attempt.rs",
    "old": "(work.id.clone(), work.attempt_count);",
    "new": "(work.id.clone(), work.attempt_count.saturating_sub(1).max(1));",
    "run": "cargo test -p loopr --test attempt_ownership -- a_worktree_that_cannot_be_created_does_not_shift_the_numbers",
    "tests": [
      "a_worktree_that_cannot_be_created_does_not_shift_the_numbers"
    ]
  },
  {
    "break": "a Plan starts on the branch of another one",
    "file": "crates/loopr/src/transport/handler.rs",
    "old": "&& branch.starts_with(domain::PLAN_BRANCH_PREFIX)",
    "new": "&& false",
    "run": "cargo test -p loopr --test attempt_ownership -- a_new_plan_keeps_its_branch_and_does_not_start_on_another_plan",
    "tests": [
      "a_new_plan_keeps_its_branch_and_does_not_start_on_another_plan"
    ]
  },
  {
    "break": "a Plan takes a target without a branch",
    "file": "crates/loopr/src/transport/handler.rs",
    "old": "checked_out.branch.ok_or_else(|| {",
    "new": "checked_out.branch.or(Some(\"HEAD\".to_string())).ok_or_else(|| {",
    "run": "cargo test -p loopr --test attempt_ownership -- a_plan_without_any_branch_is_refused",
    "tests": [
      "a_plan_without_any_branch_is_refused"
    ]
  }
]
```
