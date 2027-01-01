//! What follows a repair that failed: collect what the Director needs to know, ask it, and
//! save its answer, when the audit and the branch are still the ones that it saw.

use std::collections::BTreeSet;
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use agents::auditor::{
    AuditConfig, AuditDesk, AuditorConfig, AuditorDeps, NoDirection, Permit, TryChange, ask_director, changes,
};
use context::{AuditChanges, EarlierAudit, GivenUpRepair, LastBundle, RepairHistory};
use domain::{Audit, Plan, Review, Work, WorkStatus, repairs};
use llm::{CallContext, LlmClient, StageRun};
use store::Store;
use tracing::{info, warn};
use worktree::newest_bundle;

use super::reviewers::{Desk, audited_plan, try_change};
use super::step::why_it_stalls;
use super::{Ended, save, tip_of, unreadable};
use crate::daemon::DaemonContext;
use crate::daemon::git;

/// Ask about `audit`, the last one of `audits`. The next step finds the answer in the
/// store. `None` when there is a next step.
pub(super) async fn ask<L: LlmClient + Send + Sync + 'static>(
    ctx: &Arc<DaemonContext<L>>,
    plan: &Plan,
    works: &[Work],
    audits: &[Audit],
    seen: &Audit,
    tip: &str,
) -> Result<Option<Ended>, String> {
    let mut stage = StageRun::new(ctx.director_call(&plan.id), "direct-repair");
    stage.input("audit_id", seen.id.as_ref());
    stage.start();
    // Boxed: the future of an audit is near the stack of a worker already.
    let asked = Box::pin(ask_and_save(ctx, plan, works, audits, seen, tip)).await;
    match &asked {
        Ok(None) => {
            let shown = ctx.summary_fanout.refresh_audit(&plan.id).await;
            // Without a new answer, something has changed, and there is nothing to show.
            if let Some(shown) = shown.filter(|shown| shown.directions.len() > seen.directions.len()) {
                stage.output("audit", &shown);
            }
            stage.succeed();
        }
        Ok(Some(Ended::GaveUp(why))) | Err(why) => stage.fail(why),
        // The daemon ends. The line says that the stage was stopped.
        Ok(Some(_)) => {}
    }
    asked
}

async fn ask_and_save<L: LlmClient + Send + Sync + 'static>(
    ctx: &Arc<DaemonContext<L>>,
    plan: &Plan,
    works: &[Work],
    audits: &[Audit],
    seen: &Audit,
    tip: &str,
) -> Result<Option<Ended>, String> {
    let config = &ctx.audit_config;
    let past = Past::collect(&ctx.store, &ctx.target, config.diff_byte_cap, works, audits).await?;
    let others = audits.iter().filter(|a| a.id != seen.id).map(Audit::spent_micros).sum();
    let desk = Desk { ctx, plan_id: &plan.id };
    let deps = AuditorDeps {
        llm: &*ctx.llm,
        context: &*ctx.context_builder,
        desk: &CostDesk { desk, plan, seen, tip },
        config: question_config(config, &ctx.director_config.model, seen, others),
    };
    let audited = audited_plan(plan, works, seen);
    let history = past.shown(works, audits, config.max_repairs);
    let mut audit = seen.clone();
    let try_change = try_change(plan);
    let try_change = try_change.as_ref().map(|try_change| try_change as TryChange<'_>);
    let asking = Box::pin(ask_director(&audited, &mut audit, &history, try_change, &deps));
    let asking = CallContext::scope(ctx.director_call(&plan.id), asking);
    let limit = config.time_limit_secs;
    let shutdown = ctx.shutdown();
    let answer = tokio::select! {
        _ = shutdown.wait() => return Ok(Some(Ended::Done)),
        answer = tokio::time::timeout(Duration::from_secs(limit), asking) => answer,
    };
    // What it would say about the state before is not true any more.
    if !matches!(answer, Ok(Ok(_))) && !is_as_seen(ctx, plan, seen, tip).await? {
        return Ok(None);
    }
    let stall = |why: String| Ok(Some(Ended::GaveUp(why_it_stalls(&why, plan, audits, seen, works))));
    let no_answer = "the Director could not say what follows the repair that failed, and a revival asks it again";
    let direction = match answer {
        Ok(Ok(direction)) => direction,
        // The status of the Plan says what follows.
        Ok(Err(NoDirection::PlanLeft)) => return Ok(None),
        Ok(Err(NoDirection::Stopped(why))) => return Ok(Some(Ended::GaveUp(why))),
        Ok(Err(NoDirection::Failed(why))) => return stall(format!("{no_answer}: {why}")),
        Ok(Err(NoDirection::OutOfMoney)) => {
            return stall(format!(
                "the money does not last to ask the Director what follows the repair that failed: \
                 the audits may cost {}, and `audit.next-round-cost-usd` keeps ${} of it. With a higher \
                 `audit.max-cost-usd` and a restart of the daemon, a revival goes on",
                config.limit_in_words(seen),
                config.next_round_cost_usd
            ));
        }
        Err(_) => {
            return stall(format!(
                "{no_answer}: it took longer than `audit.time-limit-secs`, which is {limit}"
            ));
        }
    };

    let _git = ctx.git_lock.lock().await;
    let _dismissals = ctx.runners.lock().await;
    if !is_as_seen(ctx, plan, seen, tip).await? {
        warn!(audit_id = %seen.id, "something has changed while the Director was asked; its answer is dropped");
        return Ok(None);
    }
    let mut stored = ctx.store.audits().get(&seen.id).await.map_err(unreadable)?;
    stored.directions.push(direction);
    if let Err(why) = save(ctx, &mut stored).await {
        // Not tried again by itself: that would ask and pay once more. The file of the store
        // can have the answer, and the next start of the daemon reads it.
        return Ok(Some(Ended::GaveUp(format!(
            "the answer of the Director could not be saved, or only halfway: {why}. A restart of the daemon reads \
             what there is. To go on:\n    loopr daemon stop\n    loopr plan override {} --to active",
            plan.id
        ))));
    }
    info!(audit_id = %seen.id, number = stored.directions.len(), "the answer of the Director is saved");
    Ok(None)
}

/// What `ask_director` may use with `model` for a question about `audit`, when the other
/// audits of the Plan have spent `others`, in millionths of a dollar.
pub fn question_config(config: &AuditConfig, model: &str, audit: &Audit, others: u64) -> AuditorConfig {
    AuditorConfig {
        model: model.to_string(),
        max_rounds: 1,
        max_time: None,
        max_spent_micros: config.allowance_with_a_question_micros(audit, others),
        diff_byte_cap: config.diff_byte_cap,
    }
}

/// Whether nobody has changed what the Director saw. What it costs is saved meanwhile.
fn is_unchanged(stored: &Audit, seen: &Audit) -> bool {
    let of = |audit: &Audit| (audit.findings.clone(), audit.checks.clone(), audit.directions.clone());
    of(stored) == of(seen)
}

/// Whether the audit, the text of the plan and the tip of the branch are the ones that were
/// read. `plan` is the one from then.
pub(super) async fn is_as_seen<L: LlmClient + Send + Sync + 'static>(
    ctx: &DaemonContext<L>,
    plan: &Plan,
    seen: &Audit,
    tip: &str,
) -> Result<bool, String> {
    let stored = ctx.store.audits().get(&seen.id).await.map_err(unreadable)?;
    let applied = |plan: &Plan| plan.applied_amendments().count();
    let now = ctx.store.plans().get(&plan.id).await.map_err(unreadable)?;
    Ok(is_unchanged(&stored, seen) && applied(&now) == applied(plan) && tip_of(ctx, plan).await? == tip)
}

/// Saves the cost of the question alone, and with it what was said about a change to the plan. The operator can dismiss a finding of the audit
/// meanwhile, and that must not get lost. Nobody is asked again about it then.
pub(super) struct CostDesk<'a, L: LlmClient + Send + Sync + 'static> {
    pub(super) desk: Desk<'a, L>,
    pub(super) plan: &'a Plan,
    pub(super) seen: &'a Audit,
    pub(super) tip: &'a str,
}

impl<L: LlmClient + Send + Sync + 'static> AuditDesk for CostDesk<'_, L> {
    async fn permit(&self) -> Permit {
        match is_as_seen(self.desk.ctx, self.plan, self.seen, self.tip).await {
            Ok(true) => self.desk.permit().await,
            // The next step is decided anew.
            Ok(false) => Permit::PlanLeft,
            Err(why) => Permit::Refused(why),
        }
    }

    async fn save(&self, audit: &mut Audit) -> Result<(), String> {
        let ctx = self.desk.ctx;
        // `audit.dismiss` holds it too.
        let _dismissals = ctx.runners.lock().await;
        let mut stored = ctx.store.audits().get(&audit.id).await.map_err(unreadable)?;
        stored.reviewers = audit.reviewers.clone();
        stored.change_checks = audit.change_checks.clone();
        save(ctx, &mut stored).await
    }
}

/// What the records and the repository say about the audits and the repairs so far.
pub struct Past {
    /// What changed from each audit to the next one.
    changes: Vec<AuditChanges>,
    /// Of each repair that was given up, the oldest first.
    given_up: Vec<(Vec<Review>, LastBundle)>,
}

impl Past {
    /// `audits` are all of the Plan, the first round first. A change with more than `cap`
    /// bytes is a list of files.
    pub async fn collect(
        store: &Store,
        target: &Path,
        cap: usize,
        works: &[Work],
        audits: &[Audit],
    ) -> Result<Self, String> {
        let mut changes = Vec::new();
        for pair in audits.windows(2) {
            let (from, to) = (&pair[0].head_commit, &pair[1].head_commit);
            let change = between(target, Some(from), to, cap).await?;
            changes.push(change.unwrap_or(AuditChanges::None));
        }
        let mut past = Vec::new();
        for work in given_up(audits, works) {
            let bundles = store.bundles().list_by_work_id(&work.id).await.map_err(unreadable)?;
            let mut reviews = Vec::new();
            for bundle in &bundles {
                let of_bundle = store.reviews().list_by_bundle(&bundle.id).await;
                reviews.extend(Review::last_of(&of_bundle.map_err(unreadable)?).cloned());
            }
            let last = match newest_bundle(bundles) {
                None => LastBundle::None,
                Some(bundle) => {
                    let head = bundle.head_commit.as_deref().unwrap_or_default();
                    let change = between(target, bundle.base_commit.as_deref(), head, cap).await?;
                    change.map_or(LastBundle::Gone, LastBundle::Changes)
                }
            };
            past.push((reviews, last));
        }
        Ok(Self {
            changes,
            given_up: past,
        })
    }

    /// What the Director is told, when loopr orders at most `max_repairs`.
    pub fn shown<'a>(&'a self, works: &'a [Work], audits: &'a [Audit], max_repairs: u32) -> RepairHistory<'a> {
        let earlier = audits.iter().zip(&self.changes);
        let given_up = given_up(audits, works).into_iter().zip(&self.given_up);
        let ordered = u32::try_from(repairs(audits, works).len()).unwrap_or(u32::MAX);
        RepairHistory {
            earlier: earlier
                .map(|(audit, changes)| EarlierAudit {
                    audit,
                    changes: changes.clone(),
                })
                .collect(),
            given_up: given_up
                .map(|(work, (reviews, last_bundle))| GivenUpRepair {
                    work,
                    reviews,
                    last_bundle: last_bundle.clone(),
                })
                .collect(),
            allowed_files: allowed_files(works),
            repairs_left: max_repairs.saturating_sub(ordered),
            max_repairs,
        }
    }
}

fn given_up<'a>(audits: &[Audit], works: &'a [Work]) -> Vec<&'a Work> {
    let mut given_up = repairs(audits, works);
    given_up.retain(|w| matches!(w.status, WorkStatus::Abandoned | WorkStatus::Superseded));
    given_up
}

/// The files of all Works, or none when one of them may change every file.
fn allowed_files(works: &[Work]) -> Vec<String> {
    if works.iter().any(|w| w.files.is_empty()) {
        return Vec::new();
    }
    let all: BTreeSet<&String> = works.iter().flat_map(|w| &w.files).collect();
    all.into_iter().cloned().collect()
}

/// `None` when one of the commits does not exist any more.
async fn between(target: &Path, base: Option<&str>, head: &str, cap: usize) -> Result<Option<AuditChanges>, String> {
    for commit in base.into_iter().chain([head]) {
        let exists = git::has_commit(target, commit).await;
        if !exists.map_err(|e| format!("commit {commit} could not be looked up: {e}"))? {
            return Ok(None);
        }
    }
    changes(target, base, head, cap).await.map(Some)
}

#[cfg(test)]
mod tests;
