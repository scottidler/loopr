//! The model calls of one round of the final audit: who looks at the branch, in which
//! order and for how much money, who is asked about a finding, and what all of that is
//! worth.
//!
//! The look at everything at once comes first. It is the one of `audit.replacement`, or of
//! Codex when the config has it. Codex costs nothing of the audit's money, so when it
//! fails, that is known before the first reviewer has spent any.

mod conclusion;
mod questions;

use std::path::Path;
use std::time::Duration;

use context::ContextBuilder;
use domain::{Audit, AuditFinding, ReviewerJob, ReviewerOutcome};
use llm::LlmClient;
use tracing::warn;

use super::config::spent_on;
use super::{
    AuditConfig, AuditDesk, AuditedPlan, AuditorConfig, AuditorDeps, AuditorEnd, CODEX, CodexDeps, may_begin,
    run_auditor, run_branch_auditor, run_codex,
};
use crate::proof::Checkouts;

pub struct RoundDeps<'a, L, C, D> {
    pub llm: &'a L,
    pub context: &'a C,
    pub desk: &'a D,
    /// A valid one: see [`AuditConfig::validate`].
    pub config: &'a AuditConfig,
}

impl<L, C, D> RoundDeps<'_, L, C, D> {
    pub(super) fn codex(&self) -> CodexDeps<'_, C, D> {
        CodexDeps {
            context: self.context,
            desk: self.desk,
            config: self.config.codex_config(),
        }
    }

    pub(super) fn deps_of(
        &self,
        model: &str,
        max_rounds: u32,
        max_time: Option<Duration>,
        max_spent_micros: u64,
    ) -> AuditorDeps<'_, L, C, D> {
        AuditorDeps {
            llm: self.llm,
            context: self.context,
            desk: self.desk,
            config: AuditorConfig {
                model: model.to_string(),
                max_rounds,
                max_time,
                max_spent_micros,
                diff_byte_cap: self.config.diff_byte_cap,
            },
        }
    }
}

/// What is left to look at when a round begins or goes on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Due {
    /// Somebody has to look at everything at once.
    branch: bool,
    /// Some sentences need a look of their own.
    sentences: bool,
    /// The first of these looks can be paid for.
    looks_begin: bool,
    /// The plan has got new words since the round before. Then the looks that the Plan
    /// cannot complete without are more: see [`conclude_round`].
    after_a_change: bool,
}

impl Due {
    /// `others` is what the other audits of the Plan have spent, in millionths of a
    /// dollar.
    pub fn of(audit: &Audit, config: &AuditConfig, others: u64) -> Self {
        let allowance = config.allowance_micros(audit.round, others);
        let branch = !branch_was_audited(audit);
        // A reviewer that was cut short after its last look has nothing left to do.
        let sentences = audit.sentences.iter().any(|s| audit.needs_own_look(s));
        Self {
            branch,
            sentences,
            looks_begin: branch || (sentences && may_begin(audit, allowance)),
            after_a_change: false,
        }
    }

    /// The same for the round after a change to the plan. Nobody knows what the new words
    /// touch, so somebody has to compare the whole branch with them, and every goal,
    /// non-goal and changed item needs a look of its own.
    pub fn after_a_change(audit: &Audit, config: &AuditConfig, others: u64) -> Self {
        Self {
            after_a_change: true,
            ..Self::of(audit, config, others)
        }
    }

    /// Whether [`run_round`] has something to do.
    pub fn is_open(&self, audit: &Audit) -> bool {
        self.looks_begin || !questions::open(audit).is_empty()
    }
}

/// Why the Plan cannot complete with a round.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Shortfall {
    /// Nobody looked at a part of the plan that somebody has to look at.
    Looks(String),
    /// Nobody could say whether the plan demands a finding.
    Answers(String),
}

/// Let the reviewers do what is `due`, and ask about what they found. `audit` is saved,
/// and has its sentences. `others` is as for [`Due::of`].
pub async fn run_round<L, C, D>(
    target: &Path,
    plan: &AuditedPlan,
    audit: &mut Audit,
    checkouts: &Checkouts,
    deps: &RoundDeps<'_, L, C, D>,
    due: Due,
    others: u64,
) -> AuditorEnd
where
    L: LlmClient,
    C: ContextBuilder,
    D: AuditDesk,
{
    let allowance = deps.config.allowance_micros(audit.round, others);
    let round = Round {
        target,
        plan,
        checkouts,
        deps,
        allowance,
    };
    match round.run(audit, due).await {
        Ok(()) => AuditorEnd::Ended,
        Err(end) => end,
    }
}

/// Write what blocks into `audit`, which reviewers did not get to what, and why it is
/// worth less than a full one. `last` is the round before.
pub fn conclude_round(
    audit: &mut Audit,
    config: &AuditConfig,
    due: Due,
    last: Option<&Audit>,
) -> Result<(), Shortfall> {
    if !due.looks_begin {
        audit.reviewer(&config.reviewers[0], ReviewerJob::Sentences).outcome = Some(if due.sentences {
            ReviewerOutcome::OutOfMoney
        } else {
            ReviewerOutcome::Finished
        });
    }
    audit.findings.iter_mut().for_each(AuditFinding::judge);
    conclusion::conclude(audit, last, due.after_a_change).map_err(Shortfall::Looks)?;
    questions::all_are_known(audit).map_err(Shortfall::Answers)
}

struct Round<'a, L, C, D> {
    target: &'a Path,
    plan: &'a AuditedPlan,
    checkouts: &'a Checkouts,
    deps: &'a RoundDeps<'a, L, C, D>,
    /// What the audit may have spent at its end, in millionths of a dollar.
    allowance: u64,
}

impl<L: LlmClient, C: ContextBuilder, D: AuditDesk> Round<'_, L, C, D> {
    /// The error is an end that is not [`AuditorEnd::Ended`].
    async fn run(&self, audit: &mut Audit, due: Due) -> Result<(), AuditorEnd> {
        let mut asked = Vec::new();
        if due.branch {
            self.audit_branch(audit).await?;
            // Before the first reviewer spends the money on its sentences.
            self.ask(audit, &mut asked).await?;
        }
        if due.looks_begin {
            self.audit_sentences(audit).await?;
        }
        self.ask(audit, &mut asked).await
    }

    async fn audit_sentences(&self, audit: &mut Audit) -> Result<(), AuditorEnd> {
        let config = self.deps.config;
        let deps = self
            .deps
            .deps_of(&config.reviewers[0], config.sentence_rounds, None, self.allowance);
        go_on(run_auditor(self.target, self.plan, audit, self.checkouts, &deps).await)
    }

    /// `audit.replacement`. With Codex in the config, Codex, and then the other one only
    /// when Codex cannot. The audit says whether one of them has finished.
    async fn audit_branch(&self, audit: &mut Audit) -> Result<(), AuditorEnd> {
        let config = self.deps.config;
        let job = audit.job_at_once();
        let model = config.replacement.as_str();
        // After a restart, the replacement goes on, and Codex does not fail once more.
        // One that has ended without a result is no reason to skip Codex: the operator
        // may have repaired it before the revival.
        let mut branch = audit.reviewers.iter().filter(|r| r.job == job);
        let codex_failed = branch.clone().any(|r| r.model == CODEX && r.outcome.is_some());
        let is_replaced = codex_failed && branch.any(|r| r.model != CODEX && r.outcome.is_none());
        if config.has_codex() && !is_replaced {
            let deps = self.deps.codex();
            go_on(run_codex(self.target, self.plan, audit, self.checkouts, &deps).await)?;
            if branch_was_audited(audit) {
                return Ok(());
            }
            audit.reviewer(model, job).outcome = None;
            self.deps.desk.save(audit).await.map_err(AuditorEnd::Stopped)?;
            warn!(audit_id = %audit.id, model, "codex could not audit the branch; the replacement does it");
        }
        let others = audit.spent_micros() - spent_on(audit, model, ReviewerJob::is_at_once);
        let share = config.replacement_micros(self.allowance.saturating_sub(others));
        let time = Duration::from_secs(config.timeout_secs);
        let deps = self
            .deps
            .deps_of(model, config.replacement_rounds, Some(time), others + share);
        go_on(run_branch_auditor(self.target, self.plan, audit, self.checkouts, &deps).await)
    }
}

fn go_on(end: AuditorEnd) -> Result<(), AuditorEnd> {
    match end {
        AuditorEnd::Ended => Ok(()),
        end => Err(end),
    }
}

/// Somebody has finished the look at everything at once.
fn branch_was_audited(audit: &Audit) -> bool {
    let finished = Some(ReviewerOutcome::Finished);
    audit
        .reviewers
        .iter()
        .any(|r| r.job.is_at_once() && r.outcome == finished)
}

fn branch_was_audited_by(audit: &Audit, model: &str) -> bool {
    let finished = Some(ReviewerOutcome::Finished);
    let mut reviewers = audit.reviewers.iter().filter(|r| r.model == model);
    reviewers.any(|r| r.job.is_at_once() && r.outcome == finished)
}

#[cfg(test)]
mod tests;
