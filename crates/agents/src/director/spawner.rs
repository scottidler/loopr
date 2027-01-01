//! The orders that the Director gives to the daemon.

use std::future::Future;

use domain::{BundleId, GivenUp, Guidance, PlanId, Work, WorkId, WorkStatus};

/// Fire-and-forget spawn surface injected into `run_director`. Implemented
/// by `Arc<DaemonContext<L>>` in `crates/loopr` (Phase 3). Tests inject a
/// fake.
pub trait WorkSpawner: Send + Sync + 'static {
    /// Transition Bundle Reviewed to Accepted; spawn Integrator task.
    fn accept_bundle(&self, bundle_id: BundleId);
    /// The next attempt of a Blocked Work, with what the Director of `plan_id`
    /// says for it. Refused when the Work is of another Plan, or not blocked on
    /// `attempt` any more.
    fn retry_work(&self, plan_id: &PlanId, work_id: WorkId, attempt: u32, guidance: Guidance);
    /// FSM override on a Work, for the sweep. The impl validates the transition is
    /// permitted before firing.
    fn override_work(&self, work_id: WorkId, target_status: WorkStatus, reason: String);
    /// Dep-gate check + spawn Implementer for a Ready Work. No-op if the
    /// Work's deps are not all Done.
    fn assign_work(&self, work_id: WorkId);

    /// `Blocked -> Abandoned` for `repair`, the repair of an audit, and what follows it.
    /// No order like the others: it is saved when this returns, so that the caller never
    /// goes on with a Work that is given up. `false` when somebody else has moved the Work,
    /// and the error is why it could not be saved.
    fn give_up_repair(&self, repair: Work, why: GivenUp) -> impl Future<Output = Result<bool, String>> + Send;

    /// Whether the daemon would start a Director for this Plan now. Asked before
    /// each restart inside a run, which makes paid calls like a new start.
    fn may_start_director(&self, _plan_id: &PlanId) -> bool {
        true
    }

    // ---------- Phase 2 stuck-state recovery surface ----------
    //
    // These methods support `reconcile_director`'s detection of
    // crash-interrupted FSM states (Proposed- or Triaged-no-Reviewer, Accepted- or
    // Integrating-no-Integrator, InProgress-no-Implementer, InReview with a
    // Bundle that has ended). The `list_running_*_ids`
    // helpers expose the daemon's per-task sidecar maps so the sweep
    // can decide whether a stuck record needs re-firing. The
    // `spawn_reviewer` / `spawn_integrator` methods are the re-fire
    // path itself.
    //
    // Defaults are intentionally narrow so existing test fakes do not
    // break: list helpers default to empty `Vec` (no live tasks),
    // spawn helpers default to no-op. Production impls in `crates/loopr`
    // override all of them.

    /// Re-spawn a Reviewer task for a Bundle stuck in `Proposed` or `Triaged`.
    /// Production impl validates the status; logs and
    /// skips otherwise (re-running a Reviewer on already-Reviewed redoes
    /// work). Default no-op.
    fn spawn_reviewer(&self, _bundle_id: BundleId) {}

    /// Re-spawn an Integrator task for a Bundle stuck in `Accepted` or
    /// `Integrating` with no live Integrator. Production impl validates the
    /// status; logs and skips otherwise. Default no-op.
    fn spawn_integrator(&self, _bundle_id: BundleId) {}

    /// Recover an `InProgress` Work whose Implementer is no longer live.
    /// Reactive recovery, not Director judgment: the reconcile sweep
    /// detected a stuck FSM state and is reverting it so the dep-gate
    /// watcher can re-promote `Ready -> InProgress` and re-spawn the
    /// Implementer. Production impl applies the `InProgress -> Ready`
    /// override under `Role::Reactor` (the override table is
    /// Reactor-only by design) and bumps `attempt_count` via the
    /// Layer-1 increment site in `transition_and_persist_work`. Default
    /// no-op.
    fn recover_in_progress_work(&self, _work_id: WorkId, _reason: String) {}

    /// Finish a Work in `InReview` whose newest Bundle has ended. Default no-op.
    fn repair_work_in_review(&self, _work_id: WorkId) {}

    /// Snapshot of Work IDs currently being worked on by a live
    /// Implementer task. Used by reconcile to detect InProgress Works
    /// whose Implementer panicked. Default empty (test fakes can
    /// override if behavior matters to the test).
    fn list_running_work_ids(&self) -> Vec<WorkId> {
        Vec::new()
    }

    /// Snapshot of Bundle IDs currently being reviewed by a live
    /// Reviewer task. Default empty.
    fn list_running_reviewer_bundle_ids(&self) -> Vec<BundleId> {
        Vec::new()
    }

    /// Snapshot of Bundle IDs currently being integrated by a live
    /// Integrator task. Default empty.
    fn list_running_integrator_bundle_ids(&self) -> Vec<BundleId> {
        Vec::new()
    }
}
