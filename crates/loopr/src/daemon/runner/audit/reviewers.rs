//! The reviewers of the final audit, and what their looks are worth: whether the
//! Plan may complete with them.

use std::sync::Arc;

use agents::auditor::{AuditDesk, AuditedPlan, AuditorConfig, AuditorDeps, AuditorEnd, Permit, may_begin, run_auditor};
use agents::proof::{Checkouts, Version};
use decomposer::{binding_sentences, numbered_plan, plan_items};
use domain::{Audit, AuditSentence, Plan, PlanId, PlanStatus, ReviewerOutcome, SentenceKind, Work, WorkStatus};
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

        let max_spent_micros = config.allowance_micros(audit.round, self.spent_by_others(audit).await?);
        if audit.unseen().next().is_none() {
            // It was cut short after its last look.
            audit.reviewer(model).outcome = Some(ReviewerOutcome::Finished);
        } else if !may_begin(audit, max_spent_micros) {
            audit.reviewer(model).outcome = Some(ReviewerOutcome::OutOfMoney);
        } else {
            let checkouts = Checkouts::make(&ctx.target, audit, config.proof_config())
                .await
                .map_err(|e| stall(format!("the final audit cannot run: {e}")))?;
            if let Err(why) = checkouts.built(Version::New) {
                return Err(stall(format!(
                    "the final audit can prove nothing, because loopr could not build the merged branch. \
                     `audit.build-commands` says how to build it. {why}"
                )));
            }
            let audited = AuditedPlan {
                numbered: numbered_plan(&plan.goal),
                item_count: plan_items(&plan.goal).len().max(1),
                given_up: given_up(works),
            };
            let deps = AuditorDeps {
                llm: &*ctx.llm,
                context: &*ctx.context_builder,
                desk: &desk,
                config: AuditorConfig {
                    model: model.clone(),
                    max_rounds: config.sentence_rounds,
                    max_spent_micros,
                    diff_byte_cap: config.diff_byte_cap,
                },
            };
            let looking = Box::pin(run_auditor(&ctx.target, &audited, audit, &checkouts, &deps));
            match CallContext::scope(ctx.auditor_call(&plan.id), looking).await {
                AuditorEnd::Ended => {}
                AuditorEnd::PlanLeft => return Err(Seen::PlanLeft),
                AuditorEnd::Stopped(why) => return Err(Seen::Stall(why)),
            }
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

fn stall(why: impl Into<String>) -> Seen {
    Seen::Stall(why.into())
}

fn given_up(works: &[Work]) -> Vec<String> {
    let given_up = works
        .iter()
        .filter(|w| matches!(w.status, WorkStatus::Abandoned | WorkStatus::Superseded));
    given_up.map(|w| w.title.clone()).collect()
}

/// Say of each sentence why nobody looked at it, and mark an audit that has gaps. The
/// error is the reason why the Plan cannot complete with it: no reviewer finished,
/// or nobody looked at a goal, at a non-goal, or at anything at all.
fn conclude(audit: &mut Audit) -> Result<(), String> {
    audit.degraded.clear();
    let failed = audit.reviewers.iter().find_map(|r| match &r.outcome {
        Some(ReviewerOutcome::Failed(why)) => Some(format!("no reviewer finished the final audit: {why}")),
        _ => None,
    });
    let why = failed
        .clone()
        .unwrap_or_else(|| "the money of the audit ran out before".to_string());
    for sentence in audit.sentences.iter_mut().filter(|s| s.looks.is_empty()) {
        sentence.unseen.get_or_insert_with(|| why.clone());
    }
    if let Some(why) = failed {
        return Err(why);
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
    let gaps: Vec<String> = audit
        .unseen()
        .map(|s| format!("nobody looked at {}", described(s)))
        .collect();
    audit.degraded.extend(gaps);
    if !audit.degraded.is_empty() {
        warn!(audit_id = %audit.id, degraded = ?audit.degraded, "the audit has gaps");
    }
    Ok(())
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
