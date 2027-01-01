//! The reviewers of the final audit, with what they need of the daemon: the plan, the
//! checkouts, the money that is left and the place where the audit is saved.
//! [`run_round`] says who looks at what.

use std::sync::Arc;

use agents::auditor::{
    AuditDesk, AuditedPlan, AuditorEnd, Due, Permit, RoundDeps, Shortfall, conclude_round, run_round,
};
use agents::proof::{Checkouts, Version};
use decomposer::amendment::apply;
use decomposer::{intent_of, numbered_plan, plan_items};
use domain::{Audit, Plan, PlanId, PlanStatus, ProposedChange, Work, WorkStatus};
use llm::{CallContext, LlmClient};

use super::{Reviewers, Seen, checks, repeat, save};
use crate::daemon::DaemonContext;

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
        let earlier = self.earlier(audit).await?;
        let last = earlier.last();
        let changed = repeat::changed_items(audit, plan, &earlier);
        if audit.sentences.is_empty() {
            audit.sentences = repeat::sentences(audit, plan, works, last, &changed);
        }
        // Written anew when it ends: the reason can be another one now.
        audit.sentences.iter_mut().for_each(|s| s.unseen = None);
        let desk = Desk { ctx, plan_id: &plan.id };
        // The checks and the checkouts can take long, so ask before them too.
        match desk.permit().await {
            Permit::Granted => {}
            Permit::PlanLeft => return Err(Seen::PlanLeft),
            Permit::Refused(why) => return Err(stall(why)),
        }
        if !checks::are_current(ctx, audit) {
            let ran = checks::run(ctx, audit).await.map_err(|why| {
                stall(format!(
                    "a configured check could not run on the merged branch, so nobody knows what it says about it. \
                     {why}\nRepair what it needs. Then `loopr plan override {} --to active` goes on with the audit",
                    plan.id
                ))
            })?;
            checks::replace(audit, ran);
            save(ctx, audit).await.map_err(stall)?;
        }

        let others = earlier.iter().map(Audit::spent_micros).sum();
        let due = match changed.is_empty() {
            true => Due::of(audit, config, others),
            false => Due::after_a_change(audit, config, others),
        };
        let repeat_is_due = repeat::is_due(audit, last, &changed);
        let has_moved = repeat::has_moved(audit);
        if due.is_open(audit) || repeat_is_due || has_moved {
            let checkouts = Checkouts::make(&ctx.target, audit, config.proof_config())
                .await
                .map_err(|e| stall(format!("the final audit cannot run: {e}")))?;
            if let Err(why) = checkouts.built(Version::New) {
                return Err(stall(format!(
                    "the final audit can prove nothing, because loopr could not build the merged branch. \
                     `audit.build-commands` says how to build it. {why}"
                )));
            }
            if has_moved {
                repeat::run_due(audit, &checkouts).await;
                save(ctx, audit).await.map_err(stall)?;
            }
            if let Some(last) = last.filter(|_| repeat_is_due) {
                repeat::run(audit, last, &changed, &checkouts).await;
                save(ctx, audit).await.map_err(stall)?;
            }
            let audited = audited_plan(plan, works, audit);
            let deps = RoundDeps {
                llm: &*ctx.llm,
                context: &*ctx.context_builder,
                desk: &desk,
                config,
            };
            let round = Box::pin(run_round(&ctx.target, &audited, audit, &checkouts, &deps, due, others));
            match CallContext::scope(ctx.auditor_call(&plan.id), round).await {
                AuditorEnd::Ended => {}
                AuditorEnd::PlanLeft => return Err(Seen::PlanLeft),
                AuditorEnd::Stopped(why) => return Err(stall(why)),
            }
        }
        let concluded = conclude_round(audit, config, due, last);
        save(ctx, audit).await.map_err(stall)?;
        concluded.map_err(|shortfall| match shortfall {
            Shortfall::Answers(why) => stall(why),
            Shortfall::Looks(why) => stall(format!(
                "{why}\nThe audit goes on with the rest after `loopr plan override {} --to active`. When the money \
                 ran out, raise `audit.max-cost-usd` and restart the daemon before that.",
                plan.id
            )),
        })
    }

    /// The other audits of the Plan, the first round first.
    async fn earlier(&self, audit: &Audit) -> Result<Vec<Audit>, Seen> {
        let audits = self.0.store.audits().list_by_plan_id(&audit.plan_id).await;
        let mut audits = audits.map_err(|e| stall(format!("the earlier audits could not be read: {e}")))?;
        audits.retain(|a| a.id != audit.id);
        Ok(audits)
    }
}

/// The plan as everybody sees it who is asked about `audit`.
pub fn audited_plan(plan: &Plan, works: &[Work], audit: &Audit) -> AuditedPlan {
    let intent = intent_of(&plan.goal);
    AuditedPlan {
        text: plan.goal.clone(),
        numbered: numbered_plan(&plan.goal),
        items: items_of(&plan.goal),
        intent_items: intent.iter().map(|item| item.number).collect(),
        intent: intent.into_iter().map(|item| item.text).collect(),
        given_up: given_up(works),
        dismissed: dismissed(audit),
    }
}

/// Whether `plan` takes a change, for the Director. `None` when nobody can change its text.
pub fn try_change(plan: &Plan) -> Option<impl Fn(&[ProposedChange]) -> Result<(), String> + Sync + '_> {
    let doc = plan.doc.as_ref()?;
    Some(move |changes: &[ProposedChange]| {
        let applied = apply(&plan.goal, &doc.repo, changes);
        applied.map(drop).map_err(|fault| fault.to_string())
    })
}

/// The text of each item of the plan. Words that make no item are one.
fn items_of(plan: &str) -> Vec<String> {
    let items: Vec<String> = plan_items(plan).into_iter().map(|item| item.text).collect();
    if items.is_empty() { vec![plan.trim().to_string()] } else { items }
}

/// One line per finding that the operator has overruled. Without them, the next
/// reviewer would report each one again.
fn dismissed(audit: &Audit) -> Vec<String> {
    let findings = audit.findings.iter().filter_map(|f| Some((f, f.dismissed.as_ref()?)));
    findings
        .map(|(finding, reason)| {
            let sentence = finding.sentence.map(|s| format!("[{s}] ")).unwrap_or_default();
            format!("- {sentence}{} (the reason: {reason})", finding.defect)
        })
        .collect()
}

fn stall(why: impl Into<String>) -> Seen {
    Seen::Stall(why.into())
}

fn given_up(works: &[Work]) -> Vec<String> {
    let given_up = works
        .iter()
        .filter(|w| matches!(w.status, WorkStatus::Abandoned | WorkStatus::Superseded))
        // It was no part of the plan, and what it did not repair is still a defect.
        .filter(|w| w.fixes_audit.is_none());
    given_up.map(|w| w.title.clone()).collect()
}

/// What a reviewer may do, from the store and the budget of the run.
pub(super) struct Desk<'a, L: LlmClient + Send + Sync + 'static> {
    pub(super) ctx: &'a DaemonContext<L>,
    pub(super) plan_id: &'a PlanId,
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
