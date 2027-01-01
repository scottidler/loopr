//! The change to the plan that the Director has written: save it as one that waits for the
//! author, or ask whoever checks it and apply it when all of them agree.
//!
//! One write has the new text and its entry in `Plan.amendments`. So whatever a restart finds,
//! both are there or none is. No lock is held while anybody is asked. What was read is
//! compared under both locks before the write, and an answer about anything else is dropped.

use std::sync::Arc;
use std::time::Duration;

use agents::auditor::amendment::{Proposal, all_keep, ask};
use agents::auditor::{AuditorEnd, RoundDeps};
use agents::proof::Checkouts;
use decomposer::amendment::{Applied, apply, protected};
use domain::{
    Amendment, AmendmentCheck, AppliedBy, Audit, DirectionAnswer, Plan, PlanId, PlanStatus, ReviewerCheck, Role,
    TargetKind, Work, now_millis,
};
use llm::{CallContext, LlmClient, StageRun};
use store::{PlanUpdateError, PlanUpdateSink};
use tracing::{info, warn};

use super::direct::{CostDesk, is_as_seen};
use super::reviewers::{Desk, audited_plan};
use super::step::{why_it_stalls, words_of_a_change};
use super::{Ended, unreadable};
use crate::daemon::DaemonContext;
use crate::summary::amendment::shown;

/// What the step was decided from.
pub(super) struct Decided<'a, L: LlmClient + Send + Sync + 'static> {
    pub(super) ctx: &'a Arc<DaemonContext<L>>,
    pub(super) plan: &'a Plan,
    pub(super) works: &'a [Work],
    pub(super) audits: &'a [Audit],
    /// The last one. The change came from its last answer.
    pub(super) audit: &'a Audit,
    pub(super) tip: &'a str,
}

/// How a change was saved.
enum Saved {
    /// The Plan as it is now.
    Yes(Box<Plan>),
    /// Something has changed since it was read, so nothing was written.
    Dropped,
}

impl<L: LlmClient + Send + Sync + 'static> Decided<'_, L> {
    /// Nobody is asked. The next step finds the change in the store and stalls the Plan.
    pub(super) async fn wait(&self, amendment: Amendment) -> Result<Option<Ended>, String> {
        let mut stage = self.stage(&amendment);
        let saved = self.save(amendment).await;
        self.end(&mut stage, &saved);
        match saved {
            Ok(_) => Ok(None),
            Err(why) => Ok(Some(Ended::GaveUp(why))),
        }
    }

    /// `None` when there is a next step: after a change that was applied, another round.
    pub(super) async fn check(&self, mut amendment: Amendment) -> Result<Option<Ended>, String> {
        let mut stage = self.stage(&amendment);
        // Boxed: the future of an audit is near the stack of a worker already.
        let (checks, is_paid) = match Box::pin(self.ask(&amendment)).await {
            Ok(checks) => checks,
            Err(NotChecked::Shutdown) => return Ok(Some(Ended::Done)),
            // The status of the Plan, or what has changed, says what follows.
            Err(NotChecked::PlanLeft) => {
                stage.succeed();
                return Ok(None);
            }
            Err(NotChecked::Stopped(why)) => {
                stage.fail(&why);
                return Ok(Some(Ended::GaveUp(why)));
            }
        };
        // An answer can cost more than was kept for it. Then a yes of everybody stays, and waits
        // for the money of the round that it would begin.
        let is_through = is_paid && all_keep(&checks, &self.ctx.audit_config);
        amendment.checks = checks;
        if is_through {
            amendment.applied_at = Some(now_millis());
            amendment.applied_by = Some(AppliedBy::Loopr);
        }
        let saved = self.save(amendment.clone()).await;
        self.end(&mut stage, &saved);
        match saved {
            Err(why) => Ok(Some(Ended::GaveUp(why))),
            Ok(Saved::Dropped) => Ok(None),
            Ok(Saved::Yes(_)) if is_through => Ok(None),
            // Not through the next step: a missing answer would be asked for again at once, and
            // that is for a revival.
            Ok(Saved::Yes(plan)) => Ok(Some(Ended::GaveUp(self.why_it_stalls(&amendment, &plan)))),
        }
    }

    /// As the next step would say it.
    fn why_it_stalls(&self, amendment: &Amendment, plan: &Plan) -> String {
        let answer = self.audit.directions.last();
        let words = answer.map(|answer| words_of_a_change(answer, amendment, plan, self.audits));
        why_it_stalls(&words.unwrap_or_default(), plan, self.audits, self.audit, self.works)
    }

    /// What everybody says, and whether `audit.next-round-cost-usd` is still there after that.
    /// What the change itself would bring does not count: nobody has applied it yet.
    async fn ask(&self, amendment: &Amendment) -> Result<(Vec<ReviewerCheck>, bool), NotChecked> {
        let (ctx, plan) = (self.ctx, self.plan);
        let config = &ctx.audit_config;
        let others = self.audits.iter().filter(|a| a.id != self.audit.id);
        let others = others.map(Audit::spent_micros).sum();
        let desk = CostDesk {
            desk: Desk { ctx, plan_id: &plan.id },
            plan,
            seen: self.audit,
            tip: self.tip,
        };
        let deps = RoundDeps {
            llm: &*ctx.llm,
            context: &*ctx.context_builder,
            desk: &desk,
            config,
        };
        let audited = audited_plan(plan, self.works, self.audit);
        let all: Vec<usize> = (1..=audited.items.len()).collect();
        let repo = plan.doc.as_ref().map(|doc| doc.repo.as_str()).unwrap_or_default();
        let proposal = Proposal {
            changes: &amendment.changes,
            proof: &amendment.proof,
            protected: &protected(&plan.goal, repo, &all),
            direction: amendment.direction.unwrap_or_default(),
            after: amendment.after,
        };
        let checkouts = Checkouts::make(&ctx.target, self.audit, config.proof_config());
        let mut audit = self.audit.clone();
        let asking = Box::pin(ask(&audited, proposal, &mut audit, checkouts, &deps, others));
        let asking = CallContext::scope(ctx.auditor_call(&plan.id), asking);
        let limit = config.time_limit_secs;
        let shutdown = ctx.shutdown();
        let asked = tokio::select! {
            _ = shutdown.wait() => return Err(NotChecked::Shutdown),
            asked = tokio::time::timeout(Duration::from_secs(limit), asking) => asked,
        };
        let spent = others + audit.spent_micros();
        let is_paid = config.next_round_is_paid(self.audit, spent);
        match asked {
            Ok(Ok(checks)) => Ok((checks, is_paid)),
            Ok(Err(AuditorEnd::Stopped(why))) => Err(NotChecked::Stopped(why)),
            Ok(Err(AuditorEnd::PlanLeft | AuditorEnd::Ended)) => Err(NotChecked::PlanLeft),
            Err(_) => {
                let why = format!("it took longer than `audit.time-limit-secs`, which is {limit}");
                let nobody = config.checkers().into_iter().map(|model| ReviewerCheck {
                    model: model.to_string(),
                    check: AmendmentCheck::NoAnswer { why: why.clone() },
                });
                Ok((nobody.collect(), is_paid))
            }
        }
    }

    /// Write `amendment`, and the new text with it when it is applied. The error is why the
    /// Plan stalls.
    async fn save(&self, amendment: Amendment) -> Result<Saved, String> {
        let id = &self.plan.id;
        let failed = |why: String| {
            format!(
                "the change to the plan was not saved: {why}. Nothing was written, and the plan has its old words. \
                 After `loopr plan override {id} --to active` the change is looked at again"
            )
        };
        let ctx = self.ctx;
        let _git = ctx.git_lock.lock().await;
        // `audit.dismiss` holds it too.
        let _dismissals = ctx.runners.lock().await;
        let is_as_seen = is_as_seen(ctx, self.plan, self.audit, self.tip).await.map_err(failed)?;
        let plan = ctx.store.plans().get(&self.plan.id).await;
        let mut plan = plan.map_err(|e| failed(unreadable(e)))?;
        // The operator can have stalled or abandoned it meanwhile.
        if !is_as_seen || plan.status != PlanStatus::Auditing {
            return Ok(self.dropped());
        }
        if amendment.applied_at.is_some() {
            put_into(&mut plan, self.audit, &amendment).map_err(failed)?;
        }
        match write(ctx, plan, self.works.to_vec(), &amendment, Role::Reactor).await {
            Ok(plan) => Ok(Saved::Yes(Box::new(plan))),
            Err(PlanUpdateError::Stale { .. }) => Ok(self.dropped()),
            Err(e) => Err(format!(
                "the change to the plan could not be saved, or only halfway: {e}. {}. To go on:\n    loopr daemon \
                 stop\n    loopr plan override {id} --to active",
                words_of_a_failed_write(id)
            )),
        }
    }

    fn dropped(&self) -> Saved {
        warn!(audit_id = %self.audit.id, "something has changed since the change to the plan was read; it is dropped");
        Saved::Dropped
    }

    fn stage(&self, amendment: &Amendment) -> StageRun {
        let mut stage = StageRun::new(self.ctx.auditor_call(&self.plan.id), "amend-plan");
        stage.input("audit_id", self.audit.id.as_ref());
        stage.input("items", &amendment.items());
        stage.start();
        stage
    }

    fn end(&self, stage: &mut StageRun, saved: &Result<Saved, String>) {
        match saved {
            Ok(Saved::Yes(plan)) => {
                let all = shown(plan, Some(self.audits), Some(self.tip));
                // Its entry is the newest one: the next answer comes after this one.
                if let Some(amendment) = all.first() {
                    stage.output("amendment", amendment);
                }
                stage.succeed();
            }
            Ok(Saved::Dropped) => stage.succeed(),
            Err(why) => stage.fail(why),
        }
    }
}

/// Give `plan` the words of `amendment`, which came from the last answer of `audit`. The
/// text is made from the answer again and read again. The error: it does not take them as
/// they were checked.
pub(crate) fn put_into(plan: &mut Plan, audit: &Audit, amendment: &Amendment) -> Result<(), String> {
    let answer = audit.directions.last().map(|direction| &direction.answer);
    let (Some(DirectionAnswer::Design { changes, .. }), Some(doc)) = (answer, &plan.doc) else {
        return Err("the answer that it came from is gone".to_string());
    };
    let applied = apply(&plan.goal, &doc.repo, changes).map_err(|fault| fault.to_string())?;
    if applied.changes != amendment.changes {
        return Err("it is not the change that was checked".to_string());
    }
    take(plan, applied);
    Ok(())
}

pub(crate) fn take(plan: &mut Plan, applied: Applied) {
    plan.goal = applied.text;
    plan.doc = Some(applied.doc);
}

/// The one write of a change to a plan: its entry in `Plan.amendments`, in the place of the
/// one of the same answer, beside the words that `plan` has got from it. The result is the
/// Plan as it is now. The caller holds `git_lock` and `runners`.
pub(crate) async fn write<L: LlmClient + Send + Sync + 'static>(
    ctx: &DaemonContext<L>,
    mut plan: Plan,
    works: Vec<Work>,
    amendment: &Amendment,
    role: Role,
) -> Result<Plan, PlanUpdateError> {
    let version = plan.updated_at;
    let its_answer = (&amendment.audit, amendment.direction);
    // A doc of the author came from no answer, so each one has an entry of its own.
    let mut known = plan.amendments.iter_mut();
    let known = known.find(|a| amendment.audit.is_some() && (&a.audit, a.direction) == its_answer);
    match known {
        Some(known) => *known = amendment.clone(),
        None => plan.amendments.push(amendment.clone()),
    }
    let sink = &*ctx.summary_fanout;
    plan.updated_at = sink
        .update(plan.clone(), works, version, role, TargetKind::Normal)
        .await?;
    let is_applied = amendment.applied_at.is_some();
    info!(plan_id = %plan.id, audit_id = ?amendment.audit, items = ?amendment.items(), is_applied, "a change to the plan is saved");
    ctx.summary_fanout.emit_amendment_event(&plan.id, amendment);
    Ok(plan)
}

/// What a write of a change that failed leaves. The store writes its file before its index, and
/// a daemon reads the file only when it starts.
pub(crate) fn words_of_a_failed_write(plan_id: &PlanId) -> String {
    format!(
        "This daemon goes on with the plan as it was. The file of the store can have the change all the same, and then \
         a restart of the daemon brings it. `loopr show {plan_id}` says afterwards which words the plan has"
    )
}

/// Why there is nothing to save.
enum NotChecked {
    /// The daemon ends.
    Shutdown,
    PlanLeft,
    /// The daemon does not let it go on, for this reason.
    Stopped(String),
}
