//! Who says whether the plan demands a defect that the old code had too.
//!
//! Never the one that found it. Whoever cannot answer, or whose answers do not count,
//! is followed by the replacement. When nobody is left, the finding is neither
//! dropped nor taken for confirmed: the Plan stalls, and names it.

use agents::auditor::{CODEX, CodexDeps, ask_codex, ask_model};
use domain::{Audit, ReviewerJob, ReviewerOutcome};
use llm::{CallContext, LlmClient};
use tracing::warn;

use super::Seen;
use super::fix::listed;
use super::reviewers::{Room, branch_was_audited_by, go_on, not_done, stall};

/// The findings without an opinion that need one, by their place.
pub(super) fn open(audit: &Audit) -> Vec<usize> {
    let numbered = audit.findings.iter().enumerate();
    numbered.filter(|(_, f)| f.needs_opinion()).map(|(at, _)| at).collect()
}

/// Ask about all of them, as far as somebody answers.
pub(super) async fn ask<L>(room: &Room<'_, L>, audit: &mut Audit, max_micros: u64) -> Result<(), Seen>
where
    L: LlmClient + Send + Sync + 'static,
{
    let config = &room.ctx.audit_config;
    let mut finders: Vec<Option<String>> = Vec::new();
    for at in open(audit) {
        let finder = &audit.findings[at].found_by;
        if !finders.contains(finder) {
            finders.push(finder.clone());
        }
    }
    for finder in finders {
        let codex_can = config.has_codex() && branch_was_audited_by(audit, CODEX);
        for other in others(finder.as_deref(), &config.reviewers[0], codex_can, &config.replacement) {
            let mut open = open(audit);
            open.retain(|&at| audit.findings[at].found_by == finder);
            if open.is_empty() {
                break;
            }
            let end = if other == CODEX {
                let deps = CodexDeps {
                    context: &*room.ctx.context_builder,
                    desk: room.desk,
                    config: config.codex_config(),
                };
                Box::pin(ask_codex(&room.plan, audit, &open, room.checkouts, &deps)).await
            } else {
                // One reply, and no time limit.
                let deps = room.deps(other, 1, None, max_micros);
                let asking = Box::pin(ask_model(&room.plan, audit, &open, &deps));
                CallContext::scope(room.call.clone(), asking).await
            };
            go_on(end)?;
        }
    }
    let open = open(audit).len();
    if open > 0 {
        warn!(audit_id = %audit.id, open, "audit: nobody could say whether the plan demands these findings");
    }
    Ok(())
}

/// Who is asked about a finding of `finder`, in this order: the other reviewer, and
/// then the replacement.
fn others<'a>(finder: Option<&str>, first: &'a str, codex_can: bool, replacement: &'a str) -> Vec<&'a str> {
    let mut others = Vec::new();
    if finder != Some(first) {
        others.push(first);
    } else if codex_can {
        others.push(CODEX);
    }
    if finder != Some(replacement) && !others.contains(&replacement) {
        others.push(replacement);
    }
    others
}

/// The error when a finding still has no opinion.
pub(super) fn all_are_known(audit: &Audit) -> Result<(), Seen> {
    let open: Vec<_> = open(audit)
        .into_iter()
        .map(|at| (at + 1, &audit.findings[at]))
        .collect();
    if open.is_empty() {
        return Ok(());
    }
    let asked = audit.reviewers.iter().filter(|r| r.job == ReviewerJob::Confirmation);
    let why: Vec<String> = asked.filter_map(not_done).map(|why| format!("- {why}")).collect();
    let why = if why.is_empty() {
        "Nobody but the one that found them is there to ask.".to_string()
    } else {
        format!("Who was asked:\n{}", why.join("\n"))
    };
    Err(stall(format!(
        "these defects are proven on the merged branch, but the old code had them too, and no other reviewer could \
         say whether the plan demands their repair:\n{}\n{why}\n\
         `loopr audit dismiss {} <finding> --reason \"...\"` overrules the one with that number, and \
         `loopr plan override {} --to active` asks again about the others",
        listed(&open),
        audit.id,
        audit.plan_id
    )))
}

/// One line per reviewer that could not answer, and whose place somebody else took.
pub(super) fn degraded(audit: &Audit) -> impl Iterator<Item = String> + '_ {
    let asked = audit.reviewers.iter().filter(|r| r.job == ReviewerJob::Confirmation);
    let failed = asked.filter(|r| !matches!(r.outcome, Some(ReviewerOutcome::Finished) | None));
    failed.filter_map(|r| {
        let why = not_done(r)?;
        Some(format!(
            "another reviewer had to say whether the plan demands a finding, because {} could not: {}",
            r.model,
            context::one_line(&why)
        ))
    })
}

#[cfg(test)]
mod tests;
