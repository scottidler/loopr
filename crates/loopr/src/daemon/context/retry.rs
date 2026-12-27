//! What a retry starts from. The changes come from the Work's newest Bundle or
//! from a later attempt that ended without one, whichever has the higher
//! attempt number. The feedback is chosen on its own: what became of the newest
//! Bundle, then why a later attempt ended without one.

use std::sync::Arc;

use agents::{THE_STORE, list_paths};
use context::{PriorWork, PriorWorkSource, PriorWorkState};
use domain::{
    Bundle, BundleId, BundleStatus, CheckRun, FailureCause, FailureReason, Guidance, PlanId, Review, Role, TargetKind,
    UnfinishedAttempt, UnfinishedChanges, Verdict, Work, WorkId, WorkStatus,
};
use llm::LlmClient;
use store::{BundleUpdateSink, StoreError};
use tracing::{debug, info, instrument, warn};
use worktree::{CarryOutcome, Worktree, WorktreeError, attempt_number, newest_bundle};

use super::attempt::read_again;
use super::{DaemonContext, Failure, TransitionError, retry_and_persist_work};

mod unfinished;
pub(super) use unfinished::unfinished_attempt;

/// Bytes of a failed validation's output shown to the retry. The tail is kept:
/// test runners print the failure last.
const VALIDATION_TAIL_BYTES: usize = 4000;

/// Bytes of an integration error kept on the Bundle.
const INTEGRATION_REASON_BYTES: usize = 2000;

const NEVER_JUDGED: &str = "This work was never judged: the reviewer reached no verdict on it. \
     Nothing is known to be wrong with it, and nothing is confirmed either.";

const DISCARDED: &str = "The Director ordered a clean start since then, so this attempt starts without them.";

const UNDONE: &str = "That attempt put everything back to the base, so this attempt starts clean.";

/// What the earlier attempts mean for the next one.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct RetryPlan {
    /// Whose changes `carry` is about.
    source: PriorWorkSource,
    pub(super) feedback: Option<String>,
    carry: CarryPlan,
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum CarryPlan {
    Carry {
        base: String,
        head: String,
    },
    StartClean {
        reason: &'static str,
    },
    /// No attempt left any changes.
    Nothing,
}

/// Decide the retry. `judged` is what the newest Bundle alone would mean, with
/// the number of its attempt. No code of an attempt up to `carry_after` is
/// carried. `None` when no earlier attempt left anything.
fn plan_retry(
    judged: Option<(Option<u32>, RetryPlan)>,
    unfinished: Option<&UnfinishedAttempt>,
    carry_after: u32,
) -> Option<RetryPlan> {
    let (made_by, mut plan) = newest_changes(judged, unfinished)?;
    let discarded = carry_after > 0 && made_by.is_none_or(|attempt| attempt <= carry_after);
    if discarded && matches!(plan.carry, CarryPlan::Carry { .. }) {
        plan.carry = CarryPlan::StartClean { reason: DISCARDED };
    }
    Some(plan)
}

/// The plan of the newest changes, with the number of the attempt that made them.
/// That is not always the last one, which can have ended without a change.
fn newest_changes(
    judged: Option<(Option<u32>, RetryPlan)>,
    unfinished: Option<&UnfinishedAttempt>,
) -> Option<(Option<u32>, RetryPlan)> {
    let Some(unfinished) = unfinished else {
        return judged;
    };
    let changed_by = unfinished.changes.as_ref().and_then(|c| attempt_number(&c.branch_name));
    let Some((bundle_attempt, mut plan)) = judged else {
        let (source, carry) = match &unfinished.changes {
            Some(changes) => plan_of_changes(unfinished, changes),
            None => (
                PriorWorkSource::LastAttempt(unfinished.branch_name.clone()),
                CarryPlan::Nothing,
            ),
        };
        let plan = RetryPlan {
            source,
            feedback: Some(unfinished.reason.clone()),
            carry,
        };
        return Some((changed_by, plan));
    };
    let mut made_by = bundle_attempt;
    if let Some(changes) = &unfinished.changes
        && changed_by > bundle_attempt
    {
        made_by = changed_by;
        (plan.source, plan.carry) = plan_of_changes(unfinished, changes);
    }
    if attempt_number(&unfinished.branch_name) > bundle_attempt {
        let feedback = plan.feedback.into_iter().chain([unfinished.reason.clone()]);
        plan.feedback = Some(feedback.collect::<Vec<_>>().join("\n\n"));
    }
    Some((made_by, plan))
}

fn plan_of_changes(unfinished: &UnfinishedAttempt, changes: &UnfinishedChanges) -> (PriorWorkSource, CarryPlan) {
    let branch = changes.branch_name.clone();
    let source = if branch == unfinished.branch_name {
        PriorWorkSource::LastAttempt(branch)
    } else {
        PriorWorkSource::EarlierAttempt(branch)
    };
    let carry = match &changes.head_commit {
        Some(head) => CarryPlan::Carry {
            base: changes.base_commit.clone(),
            head: head.clone(),
        },
        None => CarryPlan::StartClean { reason: UNDONE },
    };
    (source, carry)
}

/// What the newest Bundle alone means for the next attempt.
fn plan_from_bundle(bundle: &Bundle, reviews: &[Review], check_runs: &[CheckRun]) -> RetryPlan {
    let review = reviews.iter().max_by_key(|r| (r.round, r.created_at));
    let (feedback, start_clean) = if bundle.status == BundleStatus::IntegrationFailed {
        (
            Some(integration_feedback(bundle, check_runs)),
            Some("They failed at integration, so this attempt starts clean."),
        )
    } else {
        match review {
            Some(review) => {
                let start_clean = matches!(review.verdict, Verdict::Reject { .. })
                    .then_some("The reviewer rejected the approach, so this attempt starts clean.");
                let feedback = match &review.verdict {
                    // Accepted and still retried: the integration broke off
                    // before it could judge the Bundle.
                    Verdict::Accept { .. } => Some(format!(
                        "The reviewer accepted this work, but it was not integrated.\n{}",
                        integration_feedback(bundle, check_runs)
                    )),
                    _ => agents::render_review_feedback(review).or_else(|| verification(bundle)),
                };
                (feedback, start_clean)
            }
            // Carrying might revive an approach that the reviewer rejected.
            None if bundle.status == BundleStatus::Rejected => (
                verification(bundle),
                Some("The review of that Bundle is gone, so this attempt starts clean."),
            ),
            None => (Some(NEVER_JUDGED.to_string()), None),
        }
    };

    let carry = match (start_clean, &bundle.base_commit, &bundle.head_commit) {
        (Some(reason), _, _) => CarryPlan::StartClean { reason },
        (None, _, None) => CarryPlan::StartClean {
            reason: "That Bundle held no commit, so there is nothing to carry over.",
        },
        (None, None, Some(_)) => CarryPlan::StartClean {
            reason: "That Bundle does not say what it was based on, so its changes cannot be carried over.",
        },
        (None, Some(base), Some(head)) => CarryPlan::Carry {
            base: base.clone(),
            head: head.clone(),
        },
    };
    RetryPlan {
        source: PriorWorkSource::Bundle(bundle.id.to_string()),
        feedback,
        carry,
    }
}

/// The one-line outcome the reviewer left on the Bundle.
fn verification(bundle: &Bundle) -> Option<String> {
    Some(bundle.verification.clone()).filter(|v| !v.trim().is_empty())
}

/// The failed validation when one ran, else the recorded reason.
fn integration_feedback(bundle: &Bundle, check_runs: &[CheckRun]) -> String {
    let failed = check_runs
        .iter()
        .filter(|c| c.executor == Role::Integrator && !c.passed())
        .max_by_key(|c| c.created_at);
    if let Some(run) = failed {
        return format!(
            "Integration failed: after the merge, the validation command `{}` {}. Its output ended with:\n{}",
            run.command,
            integrator::how_it_ended(run),
            indent(tail(&run.output_excerpt, VALIDATION_TAIL_BYTES)),
        );
    }
    match &bundle.failure_reason {
        Some(FailureReason::Other(detail)) => format!("Integration failed:\n{}", indent(detail)),
        Some(reason) => format!("Integration failed: {reason:?}"),
        None => "Integration failed. No reason was recorded.".to_string(),
    }
}

/// Command output goes into the prompt indented, so no line of it can read as
/// a heading of the prompt.
fn indent(text: &str) -> String {
    text.lines().map(|l| format!("    {l}")).collect::<Vec<_>>().join("\n")
}

fn tail(text: &str, cap: usize) -> &str {
    let mut start = text.len().saturating_sub(cap);
    while !text.is_char_boundary(start) {
        start += 1;
    }
    &text[start..]
}

fn head(text: &str, cap: usize) -> &str {
    let mut end = text.len().min(cap);
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    &text[..end]
}

/// What the implementer is told about a carry. `Err` is the reason the Work
/// must go `Blocked`: the worktree is not equal to its base and must not be used.
fn prior_work_state(result: Result<CarryOutcome, WorktreeError>) -> Result<PriorWorkState, String> {
    let reason = match result {
        Ok(CarryOutcome::Carried { paths }) => return Ok(PriorWorkState::Carried { paths }),
        Ok(CarryOutcome::AlreadyOnBase) => return Ok(PriorWorkState::AlreadyOnBase),
        Ok(CarryOutcome::Conflict { paths }) => {
            format!(
                "They conflict with changes merged since, in {}, so this attempt starts clean.",
                list_paths(&paths)
            )
        }
        Ok(CarryOutcome::BaseRolledBack) => {
            "They were built on a merge that has been undone since, so this attempt starts clean.".to_string()
        }
        Err(e @ WorktreeError::NotClean { .. }) => return Err(e.to_string()),
        Err(_) => "They could not be restored, so this attempt starts clean.".to_string(),
    };
    Ok(PriorWorkState::NotCarried { reason })
}

impl<L: LlmClient + Send + Sync + 'static> DaemonContext<L> {
    /// Carry out a retry that the Director of `plan_id` has ordered. `attempt` is
    /// the one that it saw fail: when the Work is not blocked on it any more, the order is about
    /// a state that is gone.
    #[instrument(name = "daemon.order_retry", level = "debug", skip_all, fields(plan_id = %plan_id, work_id = %work_id, attempt))]
    pub(super) async fn order_retry(
        self: &Arc<Self>,
        plan_id: &PlanId,
        work_id: &WorkId,
        attempt: u32,
        guidance: Guidance,
    ) {
        let mut work = match self.store.works().get(work_id).await {
            Ok(work) => work,
            Err(e) => {
                warn!(error = %e, "a retry was ordered for a Work that cannot be read");
                return;
            }
        };
        if work.parent_id != *plan_id {
            warn!(parent_id = %work.parent_id, "retry refused: the Work is of another Plan");
            return;
        }
        if work.status != WorkStatus::Blocked || work.attempt_count != attempt {
            warn!(status = %work.status, attempt_count = work.attempt_count, "retry refused: the Work has moved on");
            return;
        }
        match self.why_it_waits(&work).await {
            Ok(None) => {}
            Ok(Some(why)) => {
                warn!(%why, "retry refused: the Work cannot start yet");
                return;
            }
            Err(e) => {
                warn!(error = %e, "retry refused: the phases before the Work cannot be read");
                return;
            }
        }
        info!(work_id = %work_id, attempt, start = ?guidance.start, guidance = %guidance.text, "the Director orders the next attempt");
        match retry_and_persist_work(&*self.summary_fanout, &mut work, guidance, &self.snapshot).await {
            Ok(()) => {}
            Err(e @ TransitionError::Stale { .. }) => {
                debug!(error = %e, "another writer moved the Work; no attempt started");
                return;
            }
            Err(e) => {
                warn!(error = %e, "the retry could not be saved; no attempt started");
                return;
            }
        }
        // Else the next start of the daemon starts it.
        if !self.shutting_down.load(std::sync::atomic::Ordering::Relaxed) {
            self.spawn_implementer_registered(work).await;
        }
    }

    /// The plan for the next attempt of `work`, or `None` when no attempt of it
    /// has ended yet. `Err` is the reason the Work must go `Blocked`: when the
    /// Bundles or the review of the newest one cannot be read, a retry would lose
    /// the prior work without a word.
    #[instrument(name = "daemon.retry_plan", level = "debug", skip_all, fields(work_id = %work.id))]
    pub(super) async fn retry_plan(&self, work: &Work) -> Result<Option<RetryPlan>, Failure> {
        let bundles = match self.store.bundles().list_by_work_id(&work.id).await {
            Ok(bundles) => bundles,
            Err(e) => {
                return Err(Failure::new(
                    FailureCause::environment(THE_STORE),
                    format!("cannot read this Work's prior Bundles: {e}"),
                ));
            }
        };
        let judged = match newest_bundle(bundles) {
            Some(bundle) => Some((attempt_number(&bundle.branch_name), self.judge(&bundle).await?)),
            None => None,
        };
        let plan = plan_retry(judged, work.unfinished_attempt.as_ref(), work.carry_after);
        if let Some(plan) = &plan {
            info!(source = ?plan.source, carry = ?plan.carry, "retry: planned");
        }
        Ok(plan)
    }

    /// What the newest Bundle and its evidence mean for the next attempt.
    async fn judge(&self, bundle: &Bundle) -> Result<RetryPlan, Failure> {
        let reviews = match read_again(|| async { self.store.reviews().list_by_bundle(&bundle.id).await }).await {
            Ok(reviews) => reviews,
            // Its failure decides, and not the review.
            Err(_) if bundle.status == BundleStatus::IntegrationFailed => Vec::new(),
            Err(e) => {
                return Err(Failure::new(
                    FailureCause::environment(THE_STORE),
                    format!(
                        "cannot read the review of Bundle {}, which says whether its code is carried on: {e}",
                        bundle.id
                    ),
                ));
            }
        };
        let check_runs = self
            .store
            .check_runs()
            .list_by_bundle(&bundle.id)
            .await
            .unwrap_or_else(|e| {
                warn!(error = %e, bundle_id = %bundle.id, "check-run lookup failed; feedback omits the validation run");
                Vec::new()
            });
        let plan = plan_from_bundle(bundle, &reviews, &check_runs);
        info!(
            bundle_id = %bundle.id,
            branch = %bundle.branch_name,
            bundle_status = ?bundle.status,
            "retry: newest Bundle read"
        );
        Ok(plan)
    }

    /// Bring the planned work into the fresh worktree. No `PriorWork` when there
    /// is none to speak of. `Err` holds the reason
    /// the Work must go `Blocked`; the worktree is removed in that case.
    #[instrument(name = "daemon.carry_prior_work", level = "debug", skip_all, fields(source = ?plan.source))]
    pub(super) async fn carry_prior_work(
        &self,
        mut worktree: Worktree,
        plan: &RetryPlan,
    ) -> Result<(Worktree, Option<PriorWork>), Failure> {
        let prior_work = |state| {
            Some(PriorWork {
                source: plan.source.clone(),
                state,
            })
        };
        let (base, head) = match &plan.carry {
            CarryPlan::StartClean { reason } => {
                let reason = reason.to_string();
                return Ok((worktree, prior_work(PriorWorkState::NotCarried { reason })));
            }
            CarryPlan::Nothing => return Ok((worktree, None)),
            CarryPlan::Carry { base, head } => (base.clone(), head.clone()),
        };
        let carried = tokio::task::spawn_blocking(move || {
            let state = match prior_work_state(worktree.carry(&base, &head)) {
                Ok(state) => state,
                Err(reason) => {
                    if let Err(e) = worktree.cleanup() {
                        warn!(error = %e, "cleanup of an unusable worktree failed (reconcile will sweep)");
                    }
                    return Err(reason);
                }
            };
            Ok((worktree, state))
        })
        .await
        .map_err(|e| {
            Failure::new(
                FailureCause::Crashed,
                format!("carrying the prior attempt's work broke off: {e}"),
            )
        })?;
        let (worktree, state) = carried
            .map_err(|reason| Failure::new(FailureCause::GitError, format!("retry worktree unusable: {reason}")))?;
        Ok((worktree, prior_work(state)))
    }

    /// Record on an `IntegrationFailed` Bundle why it failed, for the retry to
    /// read. A Bundle in any other state is left alone.
    pub(super) async fn record_integration_failure(&self, bundle_id: &BundleId, error: &str, cause: &FailureCause) {
        if let Err(e) = self.try_record_integration_failure(bundle_id, error, cause).await {
            warn!(error = %e, bundle_id = %bundle_id, "integration failure reason not recorded; the retry will not see it");
        }
    }

    async fn try_record_integration_failure(
        &self,
        bundle_id: &BundleId,
        error: &str,
        cause: &FailureCause,
    ) -> Result<(), String> {
        let mut bundle = self
            .store
            .bundles()
            .get(bundle_id)
            .await
            .map_err(|e: StoreError| e.to_string())?;
        if bundle.status != BundleStatus::IntegrationFailed {
            debug!(bundle_id = %bundle_id, status = ?bundle.status, "integration ended without failing the Bundle");
            return Ok(());
        }
        let expected = bundle.updated_at;
        bundle.failure_cause = Some(cause.clone());
        bundle.failure_reason = Some(FailureReason::Other(
            head(error, INTEGRATION_REASON_BYTES).trim_end().to_string(),
        ));
        self.summary_fanout
            .update(bundle, expected, Role::Integrator, TargetKind::Normal)
            .await
            .map(|_| ())
            .map_err(|e| e.to_string())
    }
}

#[cfg(test)]
mod tests;
