//! `SummaryFanout<S>`: per-transition summary-write decorator.
//!
//! Phase 5 of the Tier-1 cleanup. Wraps an inner sink and the target
//! path, implementing all three sink traits (`WorkUpdateSink`,
//! `BundleUpdateSink`, `PlanUpdateSink`) when the inner type does. On
//! every successful inner update, the decorator writes the matching
//! per-record summary file under
//! `<target>/.loopr/records/<kind>/<id>/summary.md`.
//!
//! Per design Alternatives §4 option (c-extended), the
//! `WorkUpdateSink` impl additionally re-renders the parent Plan
//! summary on every Work transition: a Work whose `parent_id` resolves
//! to a Plan triggers a `summary::write_plan(target, plan, &siblings)`
//! call so the on-disk Plan summary reflects the new child state.
//! That requires the decorator to hold an `Arc<Store>` for the
//! parent-Plan + siblings reads; the trait-purity of plain option (c)
//! is preserved at the `PlanUpdateSink` boundary.
//!
//! A summary-write failure emits `warn!` and the impl returns
//! `Ok(())` so a per-summary error never rolls back a successful FSM
//! transition (or its OCC version bump). Likewise, missing-or-non-Plan
//! parents on the c-extended Work-update path emit `debug!` and skip
//! silently — Plan-summary refresh is best-effort.

use std::path::PathBuf;
use std::sync::Arc;

use agents::{AttemptStore, AttemptStoreError, DirectorStore};
use domain::{
    Amendment, Audit, Bundle, BundleId, CheckRun, CheckRunId, FileRequest, NoteId, OperatorNote, Plan, PlanId,
    PlanStatus, Review, ReviewId, Role, TargetKind, Work, WorkId, WorkStatus,
};
use ipc::{DaemonEvent, ShownAudit, ShownFinding};
use store::{
    BundleUpdateError, BundleUpdateSink, CheckRunSink, PlanUpdateError, PlanUpdateSink, ReviewSink, Store, StoreError,
    WorkHistory, WorkUpdateError, WorkUpdateSink,
};
use tokio::sync::broadcast;
use tracing::{debug, warn};

use crate::summary;

/// Per-transition summary-write decorator. Constructed once at daemon
/// boot and passed into every `transition_and_persist_*` call site.
///
/// The `store` field is shared with the daemon for the c-extended
/// Work-update path's parent-Plan + siblings reads. `inner` is the
/// underlying sink (also typically the same `Arc<Store>` in
/// production; tests inject `MockStore` fakes). The split exists so
/// the decorator can swap test fakes per-trait without re-coupling
/// every impl to the concrete `Store` type.
pub struct SummaryFanout<S> {
    inner: S,
    target: PathBuf,
    store: Arc<Store>,
    /// Broadcast bus for `DaemonEvent`s. `None` in tests (the `new`
    /// constructor); production wires the daemon's `events` sender via
    /// `with_events` so terminal/Blocked Work transitions and
    /// terminal/Stalled Plan transitions reach connected clients. The bus
    /// previously had a single sender (`budget.exceeded`); this is the
    /// other documented sender the vision promised.
    events: Option<broadcast::Sender<DaemonEvent>>,
}

impl<S> SummaryFanout<S> {
    /// Test/standalone constructor: no event bus wired.
    pub fn new(inner: S, target: PathBuf, store: Arc<Store>) -> Self {
        Self {
            inner,
            target,
            store,
            events: None,
        }
    }

    /// Production constructor: wires the daemon's `DaemonEvent` broadcast
    /// sender so lifecycle transitions emit on the bus.
    pub fn with_events(inner: S, target: PathBuf, store: Arc<Store>, events: broadcast::Sender<DaemonEvent>) -> Self {
        Self {
            inner,
            target,
            store,
            events: Some(events),
        }
    }

    /// Emit a `DaemonEvent` on the bus if one is wired. Best-effort: a send
    /// error (no subscribers) is swallowed — events are advisory.
    fn emit(&self, event: &str, data: serde_json::Value) {
        if let Some(tx) = &self.events {
            let _ = tx.send(DaemonEvent {
                event: event.to_string(),
                data,
            });
        }
    }

    /// Emit a Work lifecycle event on a terminal or Blocked transition.
    fn emit_work_event(&self, work: &Work) {
        let event = if work.status == WorkStatus::Blocked {
            "work.blocked"
        } else if work.status.is_terminal() {
            "work.terminal"
        } else {
            return;
        };
        self.emit(
            event,
            serde_json::json!({
                "work_id": work.id.to_string(),
                "plan_id": work.parent_id.to_string(),
                "status": format!("{:?}", work.status),
                "blocked_reason": work.blocked_reason,
                "failure_reason": work.failure_reason.as_ref().map(|r| format!("{r:?}")),
            }),
        );
    }

    /// Say on the bus how the requests for files after the first `known` ones were answered.
    /// The status of the Work stays, so no other event tells it.
    pub(crate) fn emit_file_requests(&self, work: &Work, known: usize) {
        // Without the sentences of the doc: an event is one line of limited length.
        let shown = |request: &FileRequest| {
            serde_json::json!({
                "path": request.path,
                "answer": request.answer,
                "answered_by": request.answered_by,
                "answer_text": request.answer_text,
                "asked_because": request.reason,
                "is_new_file": request.is_new_file(),
            })
        };
        let new: Vec<serde_json::Value> = work.file_requests.iter().skip(known).map(shown).collect();
        if new.is_empty() {
            return;
        }
        self.emit(
            "work.file_requests",
            serde_json::json!({
                "work_id": work.id.to_string(),
                "plan_id": work.parent_id.to_string(),
                "title": work.title,
                "requests": new,
            }),
        );
    }

    /// The final audits of a Plan, the first round first, or why they cannot be read.
    async fn audits_of(&self, plan_id: &PlanId) -> Result<Vec<Audit>, String> {
        let audits = self.store.audits().list_by_plan_id(plan_id).await;
        audits.map_err(|e| e.to_string())
    }

    /// Write the summary of a Plan, best-effort. The result is its final audits.
    async fn write_plan(&self, plan: &Plan, children: &[Work]) -> Result<Vec<Audit>, String> {
        let audits = self.audits_of(&plan.id).await;
        let shown = audits.as_deref().map_err(String::as_str);
        if let Err(e) = summary::write_plan(&self.target, plan, children, shown) {
            warn!(plan_id = %plan.id, error = %e, "summary::write_plan failed (non-fatal)");
        }
        audits
    }

    /// Write the summary of a saved Plan, best-effort, and surface a terminal
    /// or Stalled one on the `DaemonEvent` bus.
    async fn publish_plan(&self, plan: &Plan, children: &[Work]) {
        let audits = self.write_plan(plan, children).await;
        self.emit_plan_event(plan, audits);
    }

    /// Emit a Plan lifecycle event on a terminal or Stalled transition. With the
    /// verdict of its last audit, so that nobody takes a degraded one for a full one, or one
    /// that cannot be read for none.
    fn emit_plan_event(&self, plan: &Plan, audits: Result<Vec<Audit>, String>) {
        let event = if plan.status == PlanStatus::Stalled {
            "plan.stalled"
        } else if plan.status.is_terminal() {
            "plan.terminal"
        } else {
            return;
        };
        let verdict = match audits {
            Ok(audits) => summary::audit::shown(&audits, &[], &plan.amendments)
                .into_iter()
                .next()
                .map(|a| a.verdict),
            Err(why) => Some(format!("it cannot be read: {why}")),
        };
        self.emit(
            event,
            serde_json::json!({
                "plan_id": plan.id.to_string(),
                "status": format!("{:?}", plan.status),
                "final_audit": verdict,
                "stalled_reason": plan.stalled_reason,
            }),
        );
    }

    /// The last audit of a Plan has changed: bring the summary of the Plan up to date,
    /// best-effort. The result is that audit as a person reads it.
    pub(crate) async fn refresh_audit(&self, plan_id: &PlanId) -> Option<ShownAudit> {
        let (plan, children) = self.plan_with_children(plan_id).await?;
        let audits = self.write_plan(&plan, &children).await.ok()?;
        summary::audit::shown(&audits, &children, &plan.amendments)
            .into_iter()
            .next()
    }

    /// Say on the bus that a change to the text of `plan` waits for the author, or that it is
    /// applied. The status of the Plan stays, so no other event tells it.
    pub(crate) fn emit_amendment_event(&self, plan_id: &PlanId, amendment: &Amendment) {
        let event = match amendment.applied_at {
            Some(_) => "plan.amendment.applied",
            None => "plan.amendment.waiting",
        };
        self.emit(
            event,
            serde_json::json!({
                "plan_id": plan_id.to_string(),
                "items": amendment.items(),
                "by": amendment.by,
                "applied_by": amendment.applied_by,
                "protected": amendment.protected,
            }),
        );
    }

    /// Put `audit` on the `DaemonEvent` bus: a line for `loopr watch`, without the
    /// scripts.
    pub(crate) fn emit_audit_event(&self, event: &str, plan_id: &PlanId, audit: &ShownAudit) {
        let named = |findings: &[ShownFinding]| -> Vec<String> {
            let findings = findings.iter();
            findings.map(|f| format!("[{}] {}", f.number, f.defect)).collect()
        };
        let red_checks: Vec<&str> = audit.red_checks.iter().map(|c| c.command.as_str()).collect();
        self.emit(
            event,
            serde_json::json!({
                "plan_id": plan_id.to_string(),
                "audit_id": audit.audit_id.to_string(),
                "round": audit.round,
                "verdict": audit.verdict,
                "degraded": audit.degraded,
                "blocking": named(&audit.blocking),
                "red_checks": red_checks,
                "unanswered": named(&audit.unanswered),
                "dismissed": named(&audit.dismissed),
                "only_recorded": named(&audit.only_recorded),
            }),
        );
    }
}

impl<S> WorkUpdateSink for SummaryFanout<S>
where
    S: WorkUpdateSink,
{
    async fn update(
        &self,
        mut work: Work,
        expected_updated_at: i64,
        role: Role,
        kind: TargetKind,
    ) -> Result<i64, WorkUpdateError> {
        let persisted = self.inner.update(work.clone(), expected_updated_at, role, kind).await?;
        // Reflect the persisted (floored) `updated_at` in the summary so
        // the on-disk record and its summary agree.
        work.updated_at = persisted;
        self.refresh_work(&work).await;
        // Surface terminal/Blocked transitions on the DaemonEvent bus.
        self.emit_work_event(&work);
        Ok(persisted)
    }
}

/// What an attempt saves goes through the summaries as well.
impl<S> AttemptStore for SummaryFanout<S>
where
    S: WorkUpdateSink,
{
    async fn persist(&self, bundle: Bundle) -> Result<BundleId, AttemptStoreError> {
        AttemptStore::persist(&*self.store, bundle).await
    }

    async fn current_work(&self, id: &WorkId) -> Result<Work, AttemptStoreError> {
        self.store.current_work(id).await
    }

    async fn save_work(&self, work: Work, expected: i64) -> Result<i64, WorkUpdateError> {
        let known = match self.store.works().get(&work.id).await {
            Ok(before) => before.file_requests.len(),
            Err(e) => {
                warn!(work_id = %work.id, error = %e, "the Work is not readable; the event has all its requests");
                0
            }
        };
        let saved = work.clone();
        let updated_at = WorkUpdateSink::update(self, work, expected, Role::Implementer, TargetKind::Normal).await?;
        self.emit_file_requests(&saved, known);
        Ok(updated_at)
    }
}

impl<S> SummaryFanout<S> {
    /// Bring the summary of a saved Work up to date, and that of its Plan,
    /// best-effort.
    pub(crate) async fn refresh_work(&self, work: &Work) {
        if let Err(e) = summary::write_work(&self.target, work) {
            warn!(work_id = %work.id, error = %e, "summary::write_work failed (non-fatal)");
        }
        self.refresh_parent_plan(work).await;
    }

    async fn refresh_parent_plan(&self, work: &Work) {
        // `Work::parent_id` is typed as `PlanId` today; the resolve is
        // therefore expected to succeed when the Work is well-formed.
        // Future readers: if the parent-id type widens to a sum of
        // PlanId/SpecId/PhaseId, this is the call site that has to
        // dispatch on the variant.
        if let Some((plan, children)) = self.plan_with_children(&work.parent_id).await {
            // Without an event, only the summary says when the audits cannot be read.
            let _ = self.write_plan(&plan, &children).await;
        }
    }

    async fn plan_with_children(&self, plan_id: &PlanId) -> Option<(Plan, Vec<Work>)> {
        let plan = match self.store.plans().get(plan_id).await {
            Ok(p) => p,
            Err(e) => {
                debug!(
                    parent_id = %plan_id,
                    error = %e,
                    "summary_fanout: parent Plan not resolvable; skipping Plan-summary refresh"
                );
                return None;
            }
        };
        match self.store.works().list_by_parent_id(plan_id).await {
            Ok(children) => Some((plan, children)),
            Err(e) => {
                debug!(
                    plan_id = %plan_id,
                    error = %e,
                    "summary_fanout: list_by_parent_id failed; skipping Plan-summary refresh"
                );
                None
            }
        }
    }
}

impl<S> BundleUpdateSink for SummaryFanout<S>
where
    S: BundleUpdateSink,
{
    async fn update(
        &self,
        mut bundle: Bundle,
        expected_updated_at: i64,
        role: Role,
        kind: TargetKind,
    ) -> Result<i64, BundleUpdateError> {
        let persisted = self
            .inner
            .update(bundle.clone(), expected_updated_at, role, kind)
            .await?;
        bundle.updated_at = persisted;
        let bundle_for_summary = bundle;
        // The Review is saved before the transition that it causes.
        let reviews = self.store.reviews().list_by_bundle(&bundle_for_summary.id).await;
        let reviews = reviews.map_err(|e| e.to_string());
        let last_review = reviews.as_deref().map(Review::last_of).map_err(String::as_str);
        if let Err(e) = summary::write_bundle(&self.target, &bundle_for_summary, last_review) {
            warn!(
                bundle_id = %bundle_for_summary.id,
                error = %e,
                "summary::write_bundle failed (non-fatal)"
            );
        }
        Ok(persisted)
    }
}

/// CheckRun persistence flows through the decorator so `run_reviewer` (Phase
/// 10) can persist executed-check evidence via its single `store` handle. No
/// summary artifact for CheckRuns (they are append-only evidence, not a
/// summarized record); the impl forwards straight to the inner `Store`'s
/// `check_runs` collection. `S: Send + Sync` is all that's required — the
/// inner sink type is irrelevant since CheckRuns write to `self.store`.
impl<S> CheckRunSink for SummaryFanout<S>
where
    S: Send + Sync,
{
    async fn create_check_run(&self, check_run: CheckRun) -> Result<CheckRunId, StoreError> {
        self.store.check_runs().create(check_run).await
    }
}

/// `ReviewSink` (Phase 11): like `CheckRunSink`, there is no summary artifact
/// for Reviews (append-only evidence, not a summarized record); the impl
/// forwards straight to the inner `Store`'s `reviews` collection. The Reviewer
/// persists one `Review` per round through this and reads prior rounds to
/// compute the next round number.
impl<S> ReviewSink for SummaryFanout<S>
where
    S: Send + Sync,
{
    async fn create_review(&self, review: Review) -> Result<ReviewId, StoreError> {
        self.store.reviews().create(review).await
    }

    async fn list_reviews_by_bundle(&self, bundle_id: &BundleId) -> Result<Vec<Review>, StoreError> {
        self.store.reviews().list_by_bundle(bundle_id).await
    }
}

impl<S> WorkHistory for SummaryFanout<S>
where
    S: Send + Sync,
{
    async fn list_reviews_by_work(&self, work_id: &WorkId) -> Result<Vec<Review>, StoreError> {
        self.store.list_reviews_by_work(work_id).await
    }

    async fn list_works_by_plan(&self, plan_id: &PlanId) -> Result<Vec<Work>, StoreError> {
        self.store.list_works_by_plan(plan_id).await
    }
}

impl<S> PlanUpdateSink for SummaryFanout<S>
where
    S: PlanUpdateSink,
{
    async fn update(
        &self,
        mut plan: Plan,
        children: Vec<Work>,
        expected_updated_at: i64,
        role: Role,
        kind: TargetKind,
    ) -> Result<i64, PlanUpdateError> {
        let children_for_summary = children.clone();
        let persisted = self
            .inner
            .update(plan.clone(), children, expected_updated_at, role, kind)
            .await?;
        plan.updated_at = persisted;
        self.publish_plan(&plan, &children_for_summary).await;
        Ok(persisted)
    }
}

/// The Director writes a Plan only to stall it. Through the decorator, its
/// reason reaches the summary and the event bus, like that of every other step
/// that stalls a Plan. Everything else goes straight to the `Store`.
impl<S> DirectorStore for SummaryFanout<S>
where
    S: Send + Sync + 'static,
{
    async fn list_works_for_plan(&self, plan_id: &PlanId) -> Result<Vec<Work>, StoreError> {
        self.store.list_works_for_plan(plan_id).await
    }

    async fn list_bundles_for_plan(&self, plan_id: &PlanId) -> Result<Vec<Bundle>, StoreError> {
        self.store.list_bundles_for_plan(plan_id).await
    }

    async fn get_work(&self, work_id: &WorkId) -> Result<Work, StoreError> {
        self.store.get_work(work_id).await
    }

    async fn get_plan(&self, plan_id: &PlanId) -> Result<Plan, StoreError> {
        self.store.get_plan(plan_id).await
    }

    async fn update_plan(&self, plan: Plan, expected_updated_at: i64) -> Result<(), StoreError> {
        self.store.update_plan(plan.clone(), expected_updated_at).await?;
        match self.store.list_works_for_plan(&plan.id).await {
            Ok(children) => self.publish_plan(&plan, &children).await,
            Err(e) => {
                warn!(plan_id = %plan.id, error = %e, "Works not readable; Plan summary not refreshed (non-fatal)");
                self.emit_plan_event(&plan, self.audits_of(&plan.id).await);
            }
        }
        Ok(())
    }

    async fn list_unread_notes_for_plan(&self, plan_id: &PlanId) -> Result<Vec<OperatorNote>, StoreError> {
        self.store.list_unread_notes_for_plan(plan_id).await
    }

    async fn mark_notes_read(&self, note_ids: &[NoteId]) -> Result<(), StoreError> {
        self.store.mark_notes_read(note_ids).await
    }

    async fn list_reviews_for_bundle(&self, bundle_id: &BundleId) -> Result<Vec<Review>, StoreError> {
        self.store.list_reviews_for_bundle(bundle_id).await
    }

    async fn list_check_runs_for_bundle(&self, bundle_id: &BundleId) -> Result<Vec<CheckRun>, StoreError> {
        self.store.list_check_runs_for_bundle(bundle_id).await
    }
}

#[cfg(test)]
mod tests;
