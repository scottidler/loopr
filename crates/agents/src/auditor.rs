//! Reviewer 1 of the final audit: one short conversation per goal and non-goal of
//! the plan, and one per group of its other sentences.
//!
//! What it finds goes into the [`Audit`], which [`AuditDesk`] saves after every
//! model call and every conversation. So an audit that was cut short goes on with
//! the sentences that nobody has looked at. Nothing here decides what a finding or a
//! gap means for the Plan.

mod changes;
mod look;
mod report;

use std::path::Path;

use context::{AuditChanges, ContextBuilder};
use domain::{Audit, AuditLook, ReviewerOutcome, SentenceKind};
use llm::{CallContext, LlmClient};
use tracing::{info, instrument, warn};

use self::look::Looked;
use crate::proof::Checkouts;

/// How many sentences other than goals and non-goals share a conversation.
const GROUP: usize = 5;

/// No conversation begins with less than this. Its first call alone can cost as much,
/// when the plan and the diff are not in the cache.
const START_MICROS: u64 = 250_000;

/// What the reviewer needs of the daemon.
#[trait_variant::make(Send)]
pub trait AuditDesk: Send + Sync {
    /// Asked before every model call.
    async fn permit(&self) -> Permit;

    /// Save the audit and set its new version. The error is the reason.
    async fn save(&self, audit: &mut Audit) -> Result<(), String>;
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Permit {
    Granted,
    /// The Plan is not in its audit any more.
    PlanLeft,
    /// For this reason.
    Refused(String),
}

pub struct AuditorConfig {
    pub model: String,
    /// Model calls per conversation, the one with the report included.
    pub max_rounds: u32,
    /// What this audit may have spent in all, also before it was cut short. In
    /// millionths of a dollar.
    pub max_spent_micros: u64,
    /// A longer diff is replaced by the list of the files.
    pub diff_byte_cap: usize,
}

pub struct AuditorDeps<'a, L, C, D> {
    pub llm: &'a L,
    pub context: &'a C,
    pub desk: &'a D,
    pub config: AuditorConfig,
}

/// The plan as the reviewer sees it.
#[derive(Debug, Clone)]
pub struct AuditedPlan {
    /// With `[N]` in front of each item.
    pub numbered: String,
    pub item_count: usize,
    /// The titles of the Works that were given up.
    pub given_up: Vec<String>,
}

/// How the reviewer ended. The audit has the rest.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AuditorEnd {
    /// `ReviewerOutcome` says how.
    Ended,
    PlanLeft,
    /// The daemon does not let it go on, for this reason.
    Stopped(String),
}

/// Why a conversation ended without a result.
enum Stop {
    PlanLeft,
    Refused(String),
    /// The reviewer itself cannot go on.
    Failed(String),
}

/// Whether another conversation may begin, when the audit may spend
/// `max_spent_micros` in all.
pub fn may_begin(audit: &Audit, max_spent_micros: u64) -> bool {
    audit.spent_micros() + START_MICROS < max_spent_micros
}

/// Look at every sentence of `audit` that nobody has looked at. `audit` is saved,
/// and has its sentences.
#[instrument(
    name = "auditor.run",
    level = "info",
    skip_all,
    fields(audit_id = %audit.id, model = %deps.config.model, sentences = audit.sentences.len()),
)]
pub async fn run_auditor<L, C, D>(
    target: &Path,
    plan: &AuditedPlan,
    audit: &mut Audit,
    checkouts: &Checkouts,
    deps: &AuditorDeps<'_, L, C, D>,
) -> AuditorEnd
where
    L: LlmClient,
    C: ContextBuilder,
    D: AuditDesk,
{
    audit.reviewer(&deps.config.model).outcome = None;
    let changes = match changes::changes(
        target,
        audit.base_commit.as_deref(),
        &audit.head_commit,
        deps.config.diff_byte_cap,
    )
    .await
    {
        Ok(changes) => changes,
        Err(why) => return end(audit, deps, Err(Stop::Failed(why))).await,
    };
    let mut auditor = Auditor {
        plan,
        changes,
        checkouts,
        deps,
        last_call_micros: 0,
    };
    let ended = auditor.look_at_all(audit).await;
    end(audit, deps, ended).await
}

async fn end<L, C, D: AuditDesk>(
    audit: &mut Audit,
    deps: &AuditorDeps<'_, L, C, D>,
    ended: Result<ReviewerOutcome, Stop>,
) -> AuditorEnd {
    let outcome = match ended {
        Ok(outcome) => outcome,
        Err(Stop::Failed(why)) => {
            warn!(%why, "auditor: the reviewer could not go on");
            ReviewerOutcome::Failed(why)
        }
        Err(Stop::PlanLeft) => return AuditorEnd::PlanLeft,
        Err(Stop::Refused(why)) => return AuditorEnd::Stopped(why),
    };
    info!(
        ?outcome,
        spent_micros = audit.spent_micros(),
        unseen = audit.unseen().count(),
        "auditor: ended"
    );
    audit.reviewer(&deps.config.model).outcome = Some(outcome);
    match deps.desk.save(audit).await {
        Ok(()) => AuditorEnd::Ended,
        Err(why) => AuditorEnd::Stopped(why),
    }
}

struct Auditor<'a, L, C, D> {
    plan: &'a AuditedPlan,
    changes: AuditChanges,
    checkouts: &'a Checkouts,
    deps: &'a AuditorDeps<'a, L, C, D>,
    last_call_micros: u64,
}

impl<L: LlmClient, C: ContextBuilder, D: AuditDesk> Auditor<'_, L, C, D> {
    async fn look_at_all(&mut self, audit: &mut Audit) -> Result<ReviewerOutcome, Stop> {
        for group in groups(audit) {
            let max = self.deps.config.max_spent_micros;
            if !may_begin(audit, max) || self.is_out_of_money(audit) {
                return Ok(ReviewerOutcome::OutOfMoney);
            }
            let numbers: Vec<usize> = group.iter().map(|&at| audit.sentences[at].number).collect();
            info!(sentences = ?numbers, "auditor: looking");
            // A conversation of its own in the trace.
            let context = CallContext {
                iteration: Default::default(),
                conversation: Default::default(),
                ..CallContext::current()
            };
            let looked = CallContext::scope(context, Box::pin(self.look(audit, &group))).await?;
            let model = &self.deps.config.model;
            let (findings, unseen, out_of_money) = match looked {
                Looked::Seen { findings, cut_off } => {
                    for &at in &group {
                        let sentence = &mut audit.sentences[at];
                        sentence.unseen = None;
                        sentence.looks.push(AuditLook {
                            model: model.clone(),
                            cut_off: cut_off.clone(),
                        });
                    }
                    (findings, None, false)
                }
                Looked::Unseen(why) => (Vec::new(), Some(why), false),
                Looked::OutOfMoney { findings } => {
                    let why = "the money of the audit ran out while a reviewer looked at it".to_string();
                    (findings, Some(why), true)
                }
            };
            info!(sentences = ?numbers, findings = findings.len(), ?unseen, "auditor: looked");
            audit.findings.extend(findings);
            if let Some(why) = unseen {
                for &at in &group {
                    audit.sentences[at].unseen = Some(why.clone());
                }
            }
            self.deps.desk.save(audit).await.map_err(Stop::Refused)?;
            if out_of_money {
                return Ok(ReviewerOutcome::OutOfMoney);
            }
        }
        Ok(ReviewerOutcome::Finished)
    }

    /// Whether the next two calls could cost more than is left. Two, because the
    /// first one may bring no report.
    fn is_out_of_money(&self, audit: &Audit) -> bool {
        audit.spent_micros() + 2 * self.last_call_micros >= self.deps.config.max_spent_micros
    }
}

/// The places of the sentences that nobody has looked at, in their order. A goal or
/// non-goal is alone, up to [`GROUP`] others of one kind are together.
fn groups(audit: &Audit) -> Vec<Vec<usize>> {
    let mut groups: Vec<Vec<usize>> = Vec::new();
    for (at, sentence) in audit.sentences.iter().enumerate() {
        if !sentence.looks.is_empty() {
            continue;
        }
        let fits = |group: &&mut Vec<usize>| {
            let same_kind = audit.sentences[group[0]].kind == sentence.kind;
            same_kind && sentence.kind != SentenceKind::Rule && group.len() < GROUP
        };
        match groups.last_mut().filter(fits) {
            Some(group) => group.push(at),
            None => groups.push(vec![at]),
        }
    }
    groups
}

#[cfg(test)]
mod tests;
