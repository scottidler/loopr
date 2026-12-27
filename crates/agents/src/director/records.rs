//! What the Director reads and writes of the store.

use std::sync::Arc;

use domain::{Bundle, BundleId, CheckRun, NoteId, OperatorNote, Plan, PlanId, Review, Role, Work, WorkId, now_millis};
use store::StoreError;

/// Narrow read+write store surface the Director needs. Five methods:
/// the original two list helpers, plus `get_work` / `get_plan` /
/// `update_plan` consumed by the retry-budget enforcement path
/// (`max_work_attempts` -> Plan::Stalled). Kept narrow on purpose so
/// test fakes stay small.
#[trait_variant::make(Send)]
pub trait DirectorStore: Send + Sync + 'static {
    async fn list_works_for_plan(&self, plan_id: &PlanId) -> Result<Vec<Work>, StoreError>;
    async fn list_bundles_for_plan(&self, plan_id: &PlanId) -> Result<Vec<Bundle>, StoreError>;
    async fn get_work(&self, work_id: &WorkId) -> Result<Work, StoreError>;
    async fn get_plan(&self, plan_id: &PlanId) -> Result<Plan, StoreError>;
    /// Persist a Plan change under OCC. `expected_updated_at` is the
    /// snapshot the caller took BEFORE transitioning (Plans have three
    /// concurrent writers; a mismatch returns `StoreError::Stale`).
    async fn update_plan(&self, plan: Plan, expected_updated_at: i64) -> Result<(), StoreError>;
    /// Phase 9: list the unread operator notes for a Plan, oldest-first.
    /// `run_director_inner` calls this at the top of every iteration;
    /// non-empty returns synthesize a `PatternObservation::OperatorNoteArrived`
    /// for the mode FSM and render into the user prompt's `## Operator Notes`
    /// section.
    async fn list_unread_notes_for_plan(&self, plan_id: &PlanId) -> Result<Vec<OperatorNote>, StoreError>;
    /// Phase 9: mark a batch of notes read after a successful LLM round-trip.
    /// Render-then-mark ordering is load-bearing: marking before render
    /// means a daemon crash between mark and render loses the note;
    /// marking after a successful LLM call ensures the note has been
    /// observed before its `read_at` is stamped.
    async fn mark_notes_read(&self, note_ids: &[NoteId]) -> Result<(), StoreError>;
    /// Phase 11: the persisted Review rounds for a Bundle. Used by
    /// `build_director_state` to render the accept-gate evidence per Reviewed
    /// bundle (last verdict kind + red-check count), reading the SAME records
    /// the accept-site code gate reads.
    async fn list_reviews_for_bundle(&self, bundle_id: &BundleId) -> Result<Vec<Review>, StoreError>;
    /// Phase 11: the persisted CheckRuns for a Bundle. Paired with
    /// `list_reviews_for_bundle` so `decide_accept` can count red referenced
    /// checks for the Director summary.
    async fn list_check_runs_for_bundle(&self, bundle_id: &BundleId) -> Result<Vec<CheckRun>, StoreError>;
}

/// `DirectorStore` impl on `store::Store`. `list_bundles_for_plan` walks
/// the Plan's Works and unions their `list_by_work_id` queries — per the
/// design doc, the in-memory join is acceptable for first-gate Plan sizes
/// (single-digit Works per Plan, low-double-digit Bundles per Work).
impl DirectorStore for store::Store {
    async fn list_works_for_plan(&self, plan_id: &PlanId) -> Result<Vec<Work>, StoreError> {
        self.works().list_by_parent_id(plan_id).await
    }

    async fn list_bundles_for_plan(&self, plan_id: &PlanId) -> Result<Vec<Bundle>, StoreError> {
        let works = self.works().list_by_parent_id(plan_id).await?;
        let mut bundles = Vec::new();
        for work in &works {
            let chunk = self.bundles().list_by_work_id(&work.id).await?;
            bundles.extend(chunk);
        }
        Ok(bundles)
    }

    async fn get_work(&self, work_id: &WorkId) -> Result<Work, StoreError> {
        self.works().get(work_id).await
    }

    async fn get_plan(&self, plan_id: &PlanId) -> Result<Plan, StoreError> {
        self.plans().get(plan_id).await
    }

    async fn update_plan(&self, plan: Plan, expected_updated_at: i64) -> Result<(), StoreError> {
        // Phase 9: `DirectorStore::update_plan` is the Director's plan-write
        // seam; its sole caller transitions the Plan via the FSM
        // (`Active -> Stalled`, Director role, normal edge) before calling
        // here, so the store chokepoint re-validates that same normal edge.
        self.plans()
            .update(plan, expected_updated_at, Role::Director, domain::TargetKind::Normal)
            .await
            .map(|_| ())
    }

    async fn list_unread_notes_for_plan(&self, plan_id: &PlanId) -> Result<Vec<OperatorNote>, StoreError> {
        self.notes().list_unread_for_plan(plan_id).await
    }

    async fn mark_notes_read(&self, note_ids: &[NoteId]) -> Result<(), StoreError> {
        self.notes().mark_read(note_ids, now_millis()).await
    }

    async fn list_reviews_for_bundle(&self, bundle_id: &BundleId) -> Result<Vec<Review>, StoreError> {
        self.reviews().list_by_bundle(bundle_id).await
    }

    async fn list_check_runs_for_bundle(&self, bundle_id: &BundleId) -> Result<Vec<CheckRun>, StoreError> {
        self.check_runs().list_by_bundle(bundle_id).await
    }
}

/// Forwarding `DirectorStore` impl for `Arc<S>`. Mirrors the pattern used
/// by `AttemptStore` in this crate. (No `&S` forwarding impl: `DirectorStore`
/// requires `'static` ownership for `tokio::spawn` of the per-Plan task,
/// and a borrowed reference cannot satisfy that bound.)
impl<S: DirectorStore + ?Sized> DirectorStore for Arc<S> {
    async fn list_works_for_plan(&self, plan_id: &PlanId) -> Result<Vec<Work>, StoreError> {
        (**self).list_works_for_plan(plan_id).await
    }

    async fn list_bundles_for_plan(&self, plan_id: &PlanId) -> Result<Vec<Bundle>, StoreError> {
        (**self).list_bundles_for_plan(plan_id).await
    }

    async fn get_work(&self, work_id: &WorkId) -> Result<Work, StoreError> {
        (**self).get_work(work_id).await
    }

    async fn get_plan(&self, plan_id: &PlanId) -> Result<Plan, StoreError> {
        (**self).get_plan(plan_id).await
    }

    async fn update_plan(&self, plan: Plan, expected_updated_at: i64) -> Result<(), StoreError> {
        (**self).update_plan(plan, expected_updated_at).await
    }

    async fn list_unread_notes_for_plan(&self, plan_id: &PlanId) -> Result<Vec<OperatorNote>, StoreError> {
        (**self).list_unread_notes_for_plan(plan_id).await
    }

    async fn mark_notes_read(&self, note_ids: &[NoteId]) -> Result<(), StoreError> {
        (**self).mark_notes_read(note_ids).await
    }

    async fn list_reviews_for_bundle(&self, bundle_id: &BundleId) -> Result<Vec<Review>, StoreError> {
        (**self).list_reviews_for_bundle(bundle_id).await
    }

    async fn list_check_runs_for_bundle(&self, bundle_id: &BundleId) -> Result<Vec<CheckRun>, StoreError> {
        (**self).list_check_runs_for_bundle(bundle_id).await
    }
}
