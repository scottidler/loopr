//! What the Director is shown of the store.

use context::{AssembledContext, ContextBuilder, ContextError, DirectorState as CtxDirectorState};
use domain::{
    BundleStatus, FailedAttempt, FailureCause, PlanId, Review, Role, Verdict, Work, WorkStatus, decide_accept,
};
use llm::Message;
use store::StoreError;
use tracing::{instrument, warn};

use super::{DirectorError, DirectorStore};
use crate::config::DirectorConfig;
use crate::reviewer::{render_review_feedback, tail_capped};

/// Bytes of a failed validation's output that the Director sees. Test runners
/// print the failure last.
const VALIDATION_TAIL_BYTES: usize = 4000;

/// PascalCase string for a `WorkStatus`. Mirrors the explicit-match style
/// `summary/work.rs` and `summary/plan.rs` already use; Display is
/// lowercase per strum, and Debug format is not a stable API surface.
pub(super) fn work_status_str(status: WorkStatus) -> &'static str {
    use WorkStatus::*;
    match status {
        Draft => "Draft",
        Pending => "Pending",
        Ready => "Ready",
        InProgress => "InProgress",
        Blocked => "Blocked",
        InReview => "InReview",
        Integrated => "Integrated",
        Done => "Done",
        Superseded => "Superseded",
        Abandoned => "Abandoned",
    }
}

/// PascalCase string for a `BundleStatus`. Symmetric with `work_status_str`.
pub(super) fn bundle_status_str(status: BundleStatus) -> &'static str {
    use BundleStatus::*;
    match status {
        Proposed => "Proposed",
        Triaged => "Triaged",
        Reviewed => "Reviewed",
        Accepted => "Accepted",
        Integrating => "Integrating",
        Merged => "Merged",
        Rejected => "Rejected",
        IntegrationFailed => "IntegrationFailed",
        Superseded => "Superseded",
    }
}

/// Build the display-oriented `context::DirectorState` from store snapshots.
/// All `WorkStatus` and `BundleStatus` values are stringified at this seam
/// so `context` does not import `domain` FSM enums.
#[instrument(
    level = "debug",
    skip_all,
    fields(plan_id = %plan_id, work_count = tracing::field::Empty, bundle_count = tracing::field::Empty),
    err,
)]
pub async fn build_director_state<S: DirectorStore>(
    plan_id: &PlanId,
    store: &S,
) -> Result<CtxDirectorState, DirectorError> {
    let works = store.list_works_for_plan(plan_id).await?;
    let bundles = store.list_bundles_for_plan(plan_id).await?;
    let span = tracing::Span::current();
    span.record("work_count", works.len());
    span.record("bundle_count", bundles.len());

    let work_lines = works
        .iter()
        .map(|w| context::WorkLine {
            id: w.id.to_string(),
            title: w.title.clone(),
            status: work_status_str(w.status).to_string(),
            attempt_count: w.attempt_count,
        })
        .collect();
    // Phase 11: enrich each `Reviewed` bundle with accept-gate evidence (last
    // verdict kind + red-check count, or an evidence-broken flag). The Director
    // reads the SAME `decide_accept` verdict the accept-site code gate enforces,
    // so what it sees is exactly what the gate will do. Non-Reviewed bundles
    // carry no evidence (empty string; nothing to render).
    let mut bundle_lines = Vec::with_capacity(bundles.len());
    for b in &bundles {
        let evidence = if b.status == BundleStatus::Reviewed {
            let reviews = store.list_reviews_for_bundle(&b.id).await?;
            let check_runs = store.list_check_runs_for_bundle(&b.id).await?;
            decide_accept(&reviews, &check_runs).evidence_label()
        } else {
            String::new()
        };
        bundle_lines.push(context::BundleLine {
            id: b.id.to_string(),
            work_id: b.work_id.to_string(),
            status: bundle_status_str(b.status).to_string(),
            evidence,
        });
    }

    Ok(CtxDirectorState {
        plan_id: plan_id.to_string(),
        // Phase 6: `run_director_inner` overrides `mode` after this
        // call with the current tracker mode. Empty here means the
        // builder renders "Normal" — the default for fresh state
        // (build_director_state used outside the run loop is a
        // test-only path that doesn't exercise modes).
        mode: String::new(),
        works: work_lines,
        bundles: bundle_lines,
        blocked: blocked_works(&works, store).await,
        // `run_once` overrides this from `deps.config`, like
        // `max_work_attempts` below.
        max_failure_chars: DirectorConfig::default().max_failure_chars,
        // Phase 9: `run_director_inner` overrides `operator_notes`
        // before calling the context builder. Empty here is the
        // test-only path's no-notes baseline.
        operator_notes: Vec::new(),
        omitted_notes: 0,
        // `run_once` overrides this from `deps.config.max_work_attempts`
        // before the context builder runs (mirrors `mode`). The 3 here is
        // the test-only baseline matching the config default.
        max_work_attempts: 3,
    })
}

/// The `Blocked` ones of `works`. A stored reason is capped, so the reasons are
/// read again from the records that they were taken from.
async fn blocked_works<S: DirectorStore>(works: &[Work], store: &S) -> Vec<Work> {
    let mut blocked: Vec<Work> = works
        .iter()
        .filter(|w| w.status == WorkStatus::Blocked)
        .cloned()
        .collect();
    for attempt in blocked.iter_mut().flat_map(|w| &mut w.failed_attempts) {
        match reason_from_records(attempt, store).await {
            Ok(Some(reason)) => attempt.reason = reason,
            Ok(None) => {}
            Err(e) => {
                warn!(error = %e, bundle_id = ?attempt.bundle_id, "director: the records of a failed attempt cannot be read; showing its stored reason")
            }
        }
    }
    blocked
}

/// The issues of the review, or the output of the failed validation. `None` when
/// the attempt ended in another way.
async fn reason_from_records<S: DirectorStore>(
    attempt: &FailedAttempt,
    store: &S,
) -> Result<Option<String>, StoreError> {
    let Some(bundle_id) = &attempt.bundle_id else {
        return Ok(None);
    };
    match attempt.cause {
        FailureCause::ChangesRequested | FailureCause::Rejected => {
            let reviews = store.list_reviews_for_bundle(bundle_id).await?;
            Ok(Review::last_of(&reviews)
                .filter(|review| !matches!(review.verdict, Verdict::Accept { .. }))
                .and_then(render_review_feedback))
        }
        FailureCause::IntegrationFailed { .. } => {
            let runs = store.list_check_runs_for_bundle(bundle_id).await?;
            let failed = runs
                .iter()
                .filter(|run| run.executor == Role::Integrator && !run.passed())
                .max_by_key(|run| run.created_at);
            // The first line names the command and how it ended. The output follows it.
            let outcome = attempt.reason.lines().next().unwrap_or_default();
            Ok(failed.map(|run| {
                format!(
                    "{outcome}\nThe output of `{}` ended with:\n{}",
                    run.command,
                    tail_capped(&run.output_excerpt, VALIDATION_TAIL_BYTES)
                )
            }))
        }
        _ => Ok(None),
    }
}

/// The message with the state, as later passes get it in their history: without
/// the section about the Blocked Works, which every pass would pay for again.
pub(super) fn state_to_keep<C: ContextBuilder>(
    state: CtxDirectorState,
    assembled: &AssembledContext,
    context: &C,
    token_budget: usize,
) -> Result<Option<Message>, ContextError> {
    if state.blocked.is_empty() {
        return Ok(assembled.messages.last().cloned());
    }
    let state = CtxDirectorState {
        blocked: Vec::new(),
        ..state
    };
    Ok(context.build_for_director(&state, &[], token_budget)?.messages.pop())
}
