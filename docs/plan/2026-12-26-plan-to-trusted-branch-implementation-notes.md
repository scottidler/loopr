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
