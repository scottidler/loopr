//! Codex says whether the plan still promises the same with a change to its text.

use context::{AssembledContext, ContextBuilder};
use domain::{AmendmentCheck, Audit, ReviewerJob, ReviewerOutcome};
use serde_json::Value;
use tracing::instrument;

use super::super::amendment::{Proposal, answer_schema, ask_again, read};
use super::super::{AuditDesk, AuditedPlan, AuditorEnd, end};
use super::{CODEX, Codex, CodexDeps, begin};
use crate::proof::Checkouts;

/// Ask Codex the question `assembled` about a change. `None` when it has no answer that counts,
/// and then its entry in `audit` says why. Nobody takes its place.
#[instrument(name = "auditor.check_with_codex", level = "info", skip_all, fields(audit_id = %audit.id))]
pub(in crate::auditor) async fn check_with_codex<C, D>(
    plan: &AuditedPlan,
    assembled: AssembledContext,
    proposal: Proposal<'_>,
    audit: &mut Audit,
    checkouts: &Checkouts,
    deps: &CodexDeps<'_, C, D>,
) -> (Option<AmendmentCheck>, AuditorEnd)
where
    C: ContextBuilder,
    D: AuditDesk,
{
    let job = ReviewerJob::Amendment;
    begin(audit, job);
    let codex = Codex {
        plan,
        checkouts,
        deps,
        job,
    };
    let schema = answer_schema().to_string();
    let read = |answer: &Value, audit: &mut Audit| {
        let check = read(answer, plan.items.len())?;
        proposal.keep(audit, CODEX, &check);
        Ok(check)
    };
    let answered = codex.until_it_counts(audit, assembled, &schema, read, ask_again).await;
    let mut check = None;
    let ended = answered.map(|answer| {
        check = Some(answer);
        ReviewerOutcome::Finished
    });
    (check, end(audit, deps.desk, CODEX, job, ended).await)
}

#[cfg(test)]
mod tests;
