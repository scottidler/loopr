//! The reviewers of the final audit, which compare the merged branch with the plan.
//!
//! - [`run_auditor`] goes sentence by sentence: one short conversation per goal and
//!   non-goal, and one per group of the other sentences.
//! - [`run_branch_auditor`] looks at the whole branch in one go.
//! - [`run_codex`] does the same in its place, when the user has switched Codex on. That is
//!   a program of its own.
//! - [`ask_model`] and [`ask_codex`] ask one of them whether the plan demands what
//!   another one has found.
//!
//! [`ask_director`] asks the Director what follows a repair that failed, and
//! [`amendment::ask`] asks others about the change to the plan that it can answer with.
//! Neither is a part of a round.
//!
//! [`run_round`] calls them in the order that a round has, and [`conclude_round`] says
//! what their looks are worth.
//!
//! In a round that follows another one, the look at the whole branch becomes one at
//! what changed since, and only the sentences that were broken get their own.
//!
//! What they find goes into the [`Audit`], which [`AuditDesk`] saves after every
//! model call and every conversation. So an audit that was cut short goes on with
//! what is left. What a finding or a gap means for the Plan is said here and carried out
//! in the daemon.

pub mod amendment;
mod changes;
mod codex;
mod config;
mod direction;
mod look;
mod opinion;
mod report;
mod round;

use std::collections::BTreeSet;
use std::path::Path;
use std::time::Duration;

use context::{AuditChanges, AuditJob, AuditRequest, ContextBuilder, one_line};
use domain::{Audit, AuditFinding, AuditLook, AuditSentence, ReviewerJob, ReviewerOutcome, SentenceKind};
use llm::{CallContext, LlmClient};
use tracing::{info, instrument, warn};

pub use self::changes::changes;
pub use self::codex::{CODEX, CodexConfig, CodexDeps, ask_codex, codex_is_ready, codex_settings, run_codex};
pub use self::config::{AuditConfig, DEFAULT_MAX_AMENDMENTS, MEASURED_CHECKER};
pub use self::direction::{NoDirection, TryChange, ask_director};
use self::look::{COMMAND_TIMEOUT, Looked};
pub use self::opinion::ask_model;
pub(crate) use self::opinion::is_quote;
use self::report::Reports;
pub use self::round::{Due, RoundDeps, Shortfall, conclude_round, run_round};
use crate::proof::{Checkouts, Version};

/// How many sentences other than goals and non-goals share a conversation.
const GROUP: usize = 5;

/// No conversation begins with less than this. Its first call alone can cost as much,
/// when the plan and the diff are not in the cache.
const START_MICROS: u64 = 250_000;

const OUT_OF_MONEY: &str = "the money of the audit ran out while a reviewer looked at it";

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
    /// For one conversation. When it is over, the reviewer has to report.
    pub max_time: Option<Duration>,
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
    /// The plan's own words.
    pub text: String,
    /// The same with `[N]` in front of each item.
    pub numbered: String,
    /// The text of each item. `[N]` is `items[N - 1]`.
    pub items: Vec<String>,
    /// The items of the Intent of the plan, which rank its goals. Empty without one.
    pub intent: Vec<String>,
    /// The numbers of the items of the Intent. No finding rests on one.
    pub intent_items: BTreeSet<usize>,
    /// The titles of the Works that were given up.
    pub given_up: Vec<String>,
    /// The findings that the operator has overruled, one line each.
    pub dismissed: Vec<String>,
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

/// Look at every sentence of `audit` that nobody has looked at alone or in a small
/// group. `audit` is saved, and has its sentences.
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
    run(target, plan, audit, checkouts, deps, ReviewerJob::Sentences).await
}

/// Look at the whole branch in one conversation, or at what changed since the round
/// before.
#[instrument(
    name = "auditor.run_branch",
    level = "info",
    skip_all,
    fields(audit_id = %audit.id, model = %deps.config.model),
)]
pub async fn run_branch_auditor<L, C, D>(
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
    let job = audit.job_at_once();
    run(target, plan, audit, checkouts, deps, job).await
}

async fn run<L, C, D>(
    target: &Path,
    plan: &AuditedPlan,
    audit: &mut Audit,
    checkouts: &Checkouts,
    deps: &AuditorDeps<'_, L, C, D>,
    job: ReviewerJob,
) -> AuditorEnd
where
    L: LlmClient,
    C: ContextBuilder,
    D: AuditDesk,
{
    let model = &deps.config.model;
    audit.reviewer(model, job).outcome = None;
    let ended = match changes_of(target, audit, job, deps.config.diff_byte_cap).await {
        Ok(changes) => {
            let mut auditor = Auditor {
                job,
                plan,
                changes,
                checkouts,
                deps,
                last_call_micros: 0,
            };
            if job.is_at_once() {
                auditor.look_at_branch(audit).await
            } else {
                auditor.look_at_all(audit).await
            }
        }
        Err(why) => Err(why),
    };
    end(audit, deps.desk, model, job, ended).await
}

/// What the reviewer with this job is shown as the change.
async fn changes_of(target: &Path, audit: &Audit, job: ReviewerJob, cap: usize) -> Result<AuditChanges, Stop> {
    let base = fix_base(audit, job).or(audit.base_commit.as_deref());
    changes::changes(target, base, &audit.head_commit, cap)
        .await
        .map_err(Stop::Failed)
}

/// The commit before the last change, for whoever looks at that alone.
fn fix_base(audit: &Audit, job: ReviewerJob) -> Option<&str> {
    audit.follows.as_deref().filter(|_| job == ReviewerJob::Fix)
}

/// Save how the reviewer ended.
async fn end<D: AuditDesk>(
    audit: &mut Audit,
    desk: &D,
    model: &str,
    job: ReviewerJob,
    ended: Result<ReviewerOutcome, Stop>,
) -> AuditorEnd {
    let outcome = match ended {
        Ok(outcome) => outcome,
        Err(Stop::Failed(why)) => {
            warn!(model, %why, "auditor: the reviewer could not go on");
            ReviewerOutcome::Failed(why)
        }
        Err(Stop::PlanLeft) => return AuditorEnd::PlanLeft,
        Err(Stop::Refused(why)) => return AuditorEnd::Stopped(why),
    };
    info!(
        model,
        ?job,
        ?outcome,
        spent_micros = audit.spent_micros(),
        unseen = audit.unseen().count(),
        "auditor: ended"
    );
    audit.reviewer(model, job).outcome = Some(outcome);
    match desk.save(audit).await {
        Ok(()) => AuditorEnd::Ended,
        Err(why) => AuditorEnd::Stopped(why),
    }
}

/// What every reviewer is told about the branch, and its own `job`.
fn request<'a>(
    plan: &'a AuditedPlan,
    audit: &'a Audit,
    checkouts: &'a Checkouts,
    changes: &'a AuditChanges,
    build_commands: &'a [String],
    does: ReviewerJob,
    job: AuditJob<'a>,
) -> AuditRequest<'a> {
    let config = checkouts.config();
    AuditRequest {
        plan: &plan.numbered,
        intent: &plan.intent,
        base_commit: audit.base_commit.as_deref(),
        head_commit: &audit.head_commit,
        changes,
        build_commands,
        old_unusable: match &audit.base_commit {
            Some(_) => checkouts.built(Version::Old).err(),
            None => None,
        },
        given_up: &plan.given_up,
        dismissed: &plan.dismissed,
        fix_base: fix_base(audit, does),
        job,
        command_seconds: COMMAND_TIMEOUT.as_secs(),
        proof_seconds: config.run_timeout.as_secs(),
        start_seconds: config.start_timeout.as_secs(),
    }
}

/// One line per finding, with its number.
pub fn listed(findings: &[(usize, &AuditFinding)]) -> String {
    let lines = findings
        .iter()
        .map(|(number, finding)| format!("- [{number}] {}", one_line(&finding.defect)));
    lines.collect::<Vec<_>>().join("\n")
}

struct Auditor<'a, L, C, D> {
    job: ReviewerJob,
    plan: &'a AuditedPlan,
    changes: AuditChanges,
    checkouts: &'a Checkouts,
    deps: &'a AuditorDeps<'a, L, C, D>,
    last_call_micros: u64,
}

impl<L: LlmClient, C: ContextBuilder, D: AuditDesk> Auditor<'_, L, C, D> {
    async fn look_at_all(&mut self, audit: &mut Audit) -> Result<ReviewerOutcome, Stop> {
        for group in groups(audit) {
            if self.is_out_of_money(audit, START_MICROS) {
                return Ok(ReviewerOutcome::OutOfMoney);
            }
            let sentences: Vec<AuditSentence> = group.iter().map(|&at| audit.sentences[at].clone()).collect();
            let numbers: Vec<usize> = sentences.iter().map(|s| s.number).collect();
            info!(sentences = ?numbers, "auditor: looking");
            let before = audit.findings.len();
            let looked = self.look_apart(audit, &sentences).await?;
            let model = &self.deps.config.model;
            let (unseen, out_of_money) = match looked {
                Looked::Seen { cut_off } => {
                    for &at in &group {
                        let sentence = &mut audit.sentences[at];
                        sentence.unseen = None;
                        sentence.looks.push(AuditLook {
                            model: model.clone(),
                            job: self.job,
                            cut_off: cut_off.clone(),
                        });
                    }
                    (None, false)
                }
                Looked::Unseen(why) => (Some(why), false),
                Looked::OutOfMoney => (Some(OUT_OF_MONEY.to_string()), true),
            };
            info!(sentences = ?numbers, findings = audit.findings.len() - before, ?unseen, "auditor: looked");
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

    async fn look_at_branch(&mut self, audit: &mut Audit) -> Result<ReviewerOutcome, Stop> {
        if !may_begin(audit, self.deps.config.max_spent_micros) {
            return Ok(ReviewerOutcome::OutOfMoney);
        }
        let reports = Reports::of(audit);
        let looked = self.look_apart(audit, &[]).await?;
        let model = &self.deps.config.model;
        match looked {
            Looked::Seen { cut_off } => {
                let findings = reports.take_out(audit);
                audit.branch_was_seen(model, findings, cut_off.clone());
                Ok(cut_off.map_or(ReviewerOutcome::Finished, ReviewerOutcome::CutOff))
            }
            Looked::Unseen(why) => Err(Stop::Failed(why)),
            Looked::OutOfMoney => {
                let findings = reports.take_out(audit);
                audit.branch_was_seen(model, findings, Some(OUT_OF_MONEY.to_string()));
                Ok(ReviewerOutcome::OutOfMoney)
            }
        }
    }

    /// With a conversation of its own in the trace.
    async fn look_apart(&mut self, audit: &mut Audit, sentences: &[AuditSentence]) -> Result<Looked, Stop> {
        let context = CallContext {
            iteration: Default::default(),
            conversation: Default::default(),
            ..CallContext::current()
        };
        CallContext::scope(context, Box::pin(self.look(audit, sentences))).await
    }

    /// Whether another call like the last one would leave too little for the report,
    /// which can cost `reserve`.
    fn is_out_of_money(&self, audit: &Audit, reserve: u64) -> bool {
        audit.spent_micros() + self.last_call_micros + reserve >= self.deps.config.max_spent_micros
    }
}

/// The places of the sentences that still need a look of their own, in their order. A
/// goal, a non-goal or a changed item is alone, up to [`GROUP`] others of one kind are together. A look
/// at everything at once does not count: this reviewer is there for what that misses.
fn groups(audit: &Audit) -> Vec<Vec<usize>> {
    let mut groups: Vec<Vec<usize>> = Vec::new();
    for (at, sentence) in audit.sentences.iter().enumerate() {
        if !audit.needs_own_look(sentence) {
            continue;
        }
        let fits = |group: &&mut Vec<usize>| {
            let same_kind = audit.sentences[group[0]].kind == sentence.kind;
            let goes_alone = matches!(sentence.kind, SentenceKind::Rule | SentenceKind::Amended);
            same_kind && !goes_alone && group.len() < GROUP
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
