//! `Failure`: why an attempt ends or a Work is blocked. It cannot be made
//! without a cause, and nothing blocks a Work without one.

use domain::{
    Bundle, BundleStatus, ChangedFiles, CheckRun, FailedAttempt, FailureCause, FailureReason, Review, Role, Verdict,
    Work,
};
use integrator::{VALIDATION_FAILED, how_it_ended};

/// Bytes of `FailedAttempt.reason` and of `Guidance.text`.
const TEXT_BYTES: usize = 2000;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Failure {
    pub(super) cause: FailureCause,
    pub(super) reason: String,
    /// `None` leaves it to the Bundle of the attempt.
    changed_files: Option<ChangedFiles>,
}

impl Failure {
    pub fn new(cause: FailureCause, reason: impl Into<String>) -> Self {
        Self {
            cause,
            reason: reason.into(),
            changed_files: None,
        }
    }

    pub(super) fn with_changed_files(self, changed_files: Option<ChangedFiles>) -> Self {
        Self { changed_files, ..self }
    }

    /// The older, coarser form, which `Work.failure_reason` has.
    fn failure_reason(&self) -> FailureReason {
        match self.cause {
            FailureCause::ChangesRequested | FailureCause::Rejected => FailureReason::ReviewerRejection,
            FailureCause::Crashed => FailureReason::Panic,
            FailureCause::OperatorAbort => FailureReason::OperatorAbort,
            _ => FailureReason::Other(self.reason.clone()),
        }
    }

    /// Write on `work` why it is blocked, and end its attempt.
    pub(super) fn block(&self, work: &mut Work, bundle: Option<&Bundle>) {
        work.blocked_cause = Some(self.cause.clone());
        work.blocked_reason = Some(self.reason.clone());
        work.failure_reason = Some(self.failure_reason());
        self.end_attempt(work, bundle);
    }

    /// Add the current attempt of `work` to the failed ones. `bundle` is the one
    /// that this attempt made. Call it before the attempt number moves on.
    pub(super) fn end_attempt(&self, work: &mut Work, bundle: Option<&Bundle>) {
        if !self.cause.is_failed_attempt() {
            return;
        }
        let of_the_bundle = || bundle.map(|b| b.changed_files.clone());
        work.failed_attempts.push(FailedAttempt {
            attempt: work.attempt_count,
            bundle_id: bundle.map(|b| b.id.clone()),
            implementer_run: bundle
                .and_then(|b| b.implementer_run.clone())
                .or_else(|| work.implementer_run.clone()),
            cause: self.cause.clone(),
            reason: capped(&self.reason, "reason"),
            changed_files: self.changed_files.clone().or_else(of_the_bundle).unwrap_or_default(),
            guidance: work.guidance.clone(),
        });
    }

    /// The failure that ended the attempt of `bundle` and was saved with it, before
    /// its Work could be written. `None` when there is none, or when it says only
    /// that the attempt was cut short.
    pub(super) fn saved_with(bundle: &Bundle) -> Option<Self> {
        let says_why = |cause: &FailureCause| *cause != FailureCause::Interrupted;
        let is_saved = bundle.status.is_terminal() && bundle.failure_cause.as_ref().is_some_and(says_why);
        is_saved.then(|| Self::from_records(bundle, &[], &[]))
    }

    /// Why the attempt of an ended Bundle failed, from the records alone. Records
    /// that could not be read are not empty ones: ask again instead.
    pub(super) fn from_records(bundle: &Bundle, reviews: &[Review], runs: &[CheckRun]) -> Self {
        let not_recorded = || format!("the Bundle is {}, and no reason is recorded", bundle.status);
        if bundle.status == BundleStatus::Rejected {
            let cause = match Review::last_of(reviews).map(|r| &r.verdict) {
                Some(Verdict::ChangeRequested { .. }) => FailureCause::ChangesRequested,
                _ => FailureCause::Rejected,
            };
            let reason = match bundle.verification.trim() {
                "" => not_recorded(),
                verdict => verdict.to_string(),
            };
            return Self::new(cause, reason);
        }
        let mut of_the_integrator = runs.iter().filter(|r| r.executor == Role::Integrator);
        let failed_run = of_the_integrator
            .clone()
            .filter(|r| !r.passed())
            .max_by_key(|r| r.created_at);
        let reason = match (&bundle.failure_reason, failed_run) {
            (Some(FailureReason::Other(reason)), _) => reason.clone(),
            (Some(reason), _) => format!("{reason:?}"),
            (None, Some(run)) => format!(
                "the integration failed: the validation command `{}` {}",
                run.command,
                how_it_ended(run)
            ),
            (None, None) => not_recorded(),
        };
        let cause = match &bundle.failure_cause {
            Some(cause) => cause.clone(),
            None if bundle.status == BundleStatus::IntegrationFailed => FailureCause::IntegrationFailed {
                kind: failed_run.map(|_| VALIDATION_FAILED.to_string()),
                validated: Some(of_the_integrator.next().is_some()),
            },
            // Superseded before the field existed, and the daemon went away
            // before it could write the Work.
            None => FailureCause::Interrupted,
        };
        Self::new(cause, reason)
    }
}

/// The start of `text`, with a word about the rest. `what` names the text there.
pub(super) fn capped(text: &str, what: &str) -> String {
    if text.len() <= TEXT_BYTES {
        return text.to_string();
    }
    let note = format!("\n[cut: the whole {what} has {} bytes]", text.len());
    let mut end = TEXT_BYTES - note.len();
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    format!("{}{note}", &text[..end])
}

#[cfg(test)]
mod tests;
