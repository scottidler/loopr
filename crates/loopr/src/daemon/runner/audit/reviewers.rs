//! The reviewers of the final audit, and what their looks are worth: whether the
//! Plan may complete with them.
//!
//! Codex comes first, because it costs nothing of the audit's money: when it fails,
//! that is known before the first reviewer has spent any.

use std::sync::Arc;
use std::time::Duration;

use agents::auditor::{
    AuditDesk, AuditedPlan, AuditorConfig, AuditorDeps, AuditorEnd, CODEX, CodexDeps, Permit, may_begin, run_auditor,
    run_branch_auditor, run_codex,
};
use agents::proof::{Checkouts, Version};
use context::InlineContextBuilder;
use decomposer::{binding_sentences, numbered_plan, plan_items};
use domain::{
    Audit, AuditReviewer, AuditSentence, Plan, PlanId, PlanStatus, ReviewerJob, ReviewerOutcome, SentenceKind, Work,
    WorkStatus,
};
use llm::{CallContext, LlmClient};
use tracing::warn;

use super::{Reviewers, Seen, save};
use crate::daemon::DaemonContext;

/// How much of a sentence the reason of a stall quotes.
const QUOTE_CHARS: usize = 160;

/// The ones of `audit.reviewers` in the config.
pub(in crate::daemon::runner) struct Auditors<'a, L: LlmClient + Send + Sync + 'static>(
    pub(in crate::daemon::runner) &'a Arc<DaemonContext<L>>,
);

impl<L: LlmClient + Send + Sync + 'static> Reviewers for Auditors<'_, L> {
    async fn look(&self, plan: &Plan, works: &[Work], audit: &mut Audit) -> Seen {
        match self.look_at(plan, works, audit).await {
            Ok(()) => Seen::Reviewed,
            Err(seen) => seen,
        }
    }
}

impl<L: LlmClient + Send + Sync + 'static> Auditors<'_, L> {
    async fn look_at(&self, plan: &Plan, works: &[Work], audit: &mut Audit) -> Result<(), Seen> {
        let ctx = self.0;
        let config = &ctx.audit_config;
        let model = config
            .reviewers
            .first()
            .ok_or_else(|| stall("`audit.reviewers` is empty"))?;
        if audit.sentences.is_empty() {
            audit.sentences = binding_sentences(&plan.goal, works);
        }
        // Written anew when it ends: the reason can be another one now.
        audit.sentences.iter_mut().for_each(|s| s.unseen = None);
        let desk = Desk { ctx, plan_id: &plan.id };
        // The checkouts can take long, so ask before them too.
        match desk.permit().await {
            Permit::Granted => {}
            Permit::PlanLeft => return Err(Seen::PlanLeft),
            Permit::Refused(why) => return Err(Seen::Stall(why)),
        }

        let allowance = config.allowance_micros(audit.round, self.spent_by_others(audit).await?);
        let branch_is_due = config.has_codex() && !branch_was_audited(audit);
        // A reviewer that was cut short after its last look has nothing left to do.
        let sentences_are_due = audit.sentences.iter().any(|s| !was_audited_alone(s));
        if branch_is_due || (sentences_are_due && may_begin(audit, allowance)) {
            let checkouts = Checkouts::make(&ctx.target, audit, config.proof_config())
                .await
                .map_err(|e| stall(format!("the final audit cannot run: {e}")))?;
            if let Err(why) = checkouts.built(Version::New) {
                return Err(stall(format!(
                    "the final audit can prove nothing, because loopr could not build the merged branch. \
                     `audit.build-commands` says how to build it. {why}"
                )));
            }
            let room = Room {
                ctx,
                desk: &desk,
                checkouts: &checkouts,
                plan: AuditedPlan {
                    numbered: numbered_plan(&plan.goal),
                    item_count: plan_items(&plan.goal).len().max(1),
                    given_up: given_up(works),
                },
                call: ctx.auditor_call(&plan.id),
            };
            if branch_is_due {
                room.audit_branch(audit, allowance).await?;
            }
            room.audit_sentences(audit, model, allowance).await?;
        } else {
            audit.reviewer(model, ReviewerJob::Sentences).outcome = Some(if sentences_are_due {
                ReviewerOutcome::OutOfMoney
            } else {
                ReviewerOutcome::Finished
            });
        }

        let concluded = conclude(audit);
        save(ctx, audit).await.map_err(stall)?;
        concluded.map_err(|why| {
            let help = format!(
                "The audit goes on with the rest after `loopr plan override {} --to active`. When the money ran out, \
                 raise `audit.max-cost-usd` and restart the daemon before that.",
                plan.id
            );
            stall(format!("{why}\n{help}"))
        })
    }

    async fn spent_by_others(&self, audit: &Audit) -> Result<u64, Seen> {
        let audits = self.0.store.audits().list_by_plan_id(&audit.plan_id).await;
        let audits = audits.map_err(|e| stall(format!("the earlier audits could not be read: {e}")))?;
        Ok(audits
            .iter()
            .filter(|a| a.id != audit.id)
            .map(Audit::spent_micros)
            .sum())
    }
}

/// Everything that the reviewers of one audit share.
struct Room<'a, L: LlmClient + Send + Sync + 'static> {
    ctx: &'a DaemonContext<L>,
    desk: &'a Desk<'a, L>,
    checkouts: &'a Checkouts,
    plan: AuditedPlan,
    call: CallContext,
}

impl<L: LlmClient + Send + Sync + 'static> Room<'_, L> {
    async fn audit_sentences(&self, audit: &mut Audit, model: &str, allowance: u64) -> Result<(), Seen> {
        let config = &self.ctx.audit_config;
        let deps = self.deps(model, config.sentence_rounds, None, allowance);
        let looking = Box::pin(run_auditor(&self.ctx.target, &self.plan, audit, self.checkouts, &deps));
        go_on(CallContext::scope(self.call.clone(), looking).await)
    }

    /// Codex, or its replacement when Codex cannot. The audit says whether one of them
    /// has finished.
    async fn audit_branch(&self, audit: &mut Audit, allowance: u64) -> Result<(), Seen> {
        let config = &self.ctx.audit_config;
        let model = config.replacement.as_str();
        // After a restart, the replacement goes on, and Codex does not fail once more.
        // One that has ended without a result is no reason to skip Codex: the operator
        // may have repaired it before the revival.
        let mut branch = audit.reviewers.iter().filter(|r| r.job == ReviewerJob::Branch);
        let codex_failed = branch.clone().any(|r| r.model == CODEX && r.outcome.is_some());
        let is_replaced = codex_failed && branch.any(|r| r.model != CODEX && r.outcome.is_none());
        if !is_replaced {
            let deps = CodexDeps {
                context: &*self.ctx.context_builder,
                desk: self.desk,
                config: config.codex_config(),
            };
            let looking = Box::pin(run_codex(&self.ctx.target, &self.plan, audit, self.checkouts, &deps));
            go_on(looking.await)?;
            if branch_was_audited(audit) {
                return Ok(());
            }
            audit.reviewer(model, ReviewerJob::Branch).outcome = None;
            save(self.ctx, audit).await.map_err(stall)?;
            warn!(audit_id = %audit.id, model, "codex could not audit the branch; the replacement does it");
        }
        let own = audit.reviewer(model, ReviewerJob::Branch).spent_micros;
        let others = audit.spent_micros() - own;
        let share = config.replacement_micros(allowance.saturating_sub(others));
        let time = Duration::from_secs(config.timeout_secs);
        let deps = self.deps(model, config.replacement_rounds, Some(time), others + share);
        let looking = Box::pin(run_branch_auditor(
            &self.ctx.target,
            &self.plan,
            audit,
            self.checkouts,
            &deps,
        ));
        go_on(CallContext::scope(self.call.clone(), looking).await)
    }

    fn deps(
        &self,
        model: &str,
        max_rounds: u32,
        max_time: Option<Duration>,
        max_spent_micros: u64,
    ) -> AuditorDeps<'_, L, InlineContextBuilder, Desk<'_, L>> {
        AuditorDeps {
            llm: &*self.ctx.llm,
            context: &*self.ctx.context_builder,
            desk: self.desk,
            config: AuditorConfig {
                model: model.to_string(),
                max_rounds,
                max_time,
                max_spent_micros,
                diff_byte_cap: self.ctx.audit_config.diff_byte_cap,
            },
        }
    }
}

fn go_on(end: AuditorEnd) -> Result<(), Seen> {
    match end {
        AuditorEnd::Ended => Ok(()),
        AuditorEnd::PlanLeft => Err(Seen::PlanLeft),
        AuditorEnd::Stopped(why) => Err(Seen::Stall(why)),
    }
}

fn branch_was_audited(audit: &Audit) -> bool {
    let finished = Some(ReviewerOutcome::Finished);
    audit
        .reviewers
        .iter()
        .any(|r| r.job == ReviewerJob::Branch && r.outcome == finished)
}

/// Not only by somebody who looked at the whole branch.
fn was_audited_alone(sentence: &AuditSentence) -> bool {
    sentence.looks.iter().any(|look| look.job == ReviewerJob::Sentences)
}

fn stall(why: impl Into<String>) -> Seen {
    Seen::Stall(why.into())
}

fn given_up(works: &[Work]) -> Vec<String> {
    let given_up = works
        .iter()
        .filter(|w| matches!(w.status, WorkStatus::Abandoned | WorkStatus::Superseded));
    given_up.map(|w| w.title.clone()).collect()
}

/// Say of each sentence why nobody looked at it, and mark an audit that is worth less
/// than a full one. The error is the reason why the Plan cannot complete with it: no
/// reviewer finished, or nobody looked at a goal, at a non-goal, or at anything at
/// all.
fn conclude(audit: &mut Audit) -> Result<(), String> {
    audit.degraded.clear();
    let failures: Vec<String> = audit.reviewers.iter().filter_map(failure).collect();
    let ended = audit.reviewers.iter().filter(|r| r.outcome.is_some()).count();
    let nobody_finished = ended > 0 && failures.len() == ended;
    // An audit that goes on with another model has an entry for each.
    let first = audit.reviewers.iter().rfind(|r| r.job == ReviewerJob::Sentences);
    let why = first
        .and_then(failure)
        .unwrap_or_else(|| "the money of the audit ran out before".to_string());
    // The sentences that the first reviewer did not get to, by the reason.
    let mut seen_with_the_rest: Vec<(String, Vec<String>)> = Vec::new();
    for sentence in &mut audit.sentences {
        if sentence.looks.is_empty() {
            sentence.unseen.get_or_insert_with(|| why.clone());
            continue;
        }
        let own = sentence.unseen.take();
        if was_audited_alone(sentence) {
            continue;
        }
        let (why, number) = (own.unwrap_or_else(|| why.clone()), format!("[{}]", sentence.number));
        match seen_with_the_rest.iter_mut().find(|(known, _)| *known == why) {
            Some((_, numbers)) => numbers.push(number),
            None => seen_with_the_rest.push((why, vec![number])),
        }
    }
    if nobody_finished {
        let failures = failures.join("\n- ");
        return Err(format!("no reviewer finished the final audit:\n- {failures}"));
    }

    let spent = audit.spent_micros() as f64 / 1_000_000.0;
    let nobody_looked = audit.sentences.iter().all(|s| s.looks.is_empty());
    let needed: Vec<String> = audit
        .unseen()
        .filter(|s| nobody_looked || s.kind == SentenceKind::Rule)
        .map(described)
        .collect();
    if !needed.is_empty() || nobody_looked {
        return Err(format!(
            "the final audit has cost ${spent:.2}, and nobody has looked at this part of the plan:\n- {}",
            needed.join("\n- ")
        ));
    }

    let mut degraded = without_a_full_look(audit);
    degraded.extend(audit.unseen().map(|s| format!("nobody looked at {}", described(s))));
    degraded.extend(seen_with_the_rest.into_iter().map(|(why, numbers)| {
        format!(
            "only the look at the whole branch covers {}: {}",
            numbers.join(", "),
            context::one_line(&why)
        )
    }));
    audit.degraded = degraded;
    if !audit.degraded.is_empty() {
        warn!(audit_id = %audit.id, degraded = ?audit.degraded, "the audit is degraded");
    }
    Ok(())
}

fn failure(reviewer: &AuditReviewer) -> Option<String> {
    match &reviewer.outcome {
        Some(ReviewerOutcome::Failed(why)) => Some(format!("{}: {why}", reviewer.model)),
        _ => None,
    }
}

/// What is missing at the look at the whole branch.
fn without_a_full_look(audit: &Audit) -> Vec<String> {
    let branch = || audit.reviewers.iter().filter(|r| r.job == ReviewerJob::Branch);
    if branch().next().is_none() {
        return vec!["`audit.reviewers` has no second reviewer, so nobody looked at the branch as a whole".to_string()];
    }
    let replacement = branch().find(|r| r.outcome == Some(ReviewerOutcome::Finished));
    let missing = branch().filter_map(|r| {
        let why = match r.outcome.as_ref()? {
            ReviewerOutcome::Finished => return None,
            ReviewerOutcome::OutOfMoney => "its money ran out",
            ReviewerOutcome::CutOff(why) | ReviewerOutcome::Failed(why) => why,
        };
        let instead = match replacement {
            Some(other) => format!(", so {} did it instead", other.model),
            None => String::new(),
        };
        let why = context::one_line(why);
        Some(format!(
            "{} did not finish its look at the whole branch{instead}: {why}",
            r.model
        ))
    });
    missing.collect()
}

fn described(sentence: &AuditSentence) -> String {
    let text = context::one_line(&sentence.text);
    let quote = match text.char_indices().nth(QUOTE_CHARS) {
        Some((end, _)) => format!("{}...", &text[..end]),
        None => text,
    };
    let why = sentence.unseen.as_deref().unwrap_or("nobody had the turn");
    format!("[{}] {quote} ({})", sentence.number, context::one_line(why))
}

/// What a reviewer may do, from the store and the budget of the run.
struct Desk<'a, L: LlmClient + Send + Sync + 'static> {
    ctx: &'a DaemonContext<L>,
    plan_id: &'a PlanId,
}

impl<L: LlmClient + Send + Sync + 'static> AuditDesk for Desk<'_, L> {
    async fn permit(&self) -> Permit {
        match self.ctx.store.plans().get(self.plan_id).await {
            Ok(plan) if plan.status == PlanStatus::Auditing => {}
            Ok(_) => return Permit::PlanLeft,
            Err(e) => return Permit::Refused(format!("the Plan could not be read: {e}")),
        }
        if self.ctx.budget_blocks_spawn("auditor", self.plan_id.as_ref()) {
            return Permit::Refused(format!(
                "the budget of the run is spent, so the final audit stopped. Raise `budgets.per-run-cost-usd` and \
                 restart the daemon. Then `loopr plan override {} --to active` goes on with the audit",
                self.plan_id
            ));
        }
        Permit::Granted
    }

    async fn save(&self, audit: &mut Audit) -> Result<(), String> {
        save(self.ctx, audit).await
    }
}

#[cfg(test)]
mod tests;
