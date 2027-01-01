//! The final audit of a Plan, from the end of its last Work to `Complete`.
//!
//! [`next_step`] decides what comes next from the store and the tip of the Plan's
//! branch, and every step saves what it did before the next one. So it does not
//! matter where a restart cuts in.

mod amend;
mod checks;
mod direct;
mod fix;
mod repeat;
mod reviewers;
mod step;

use std::future::Future;
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use agents::auditor::AuditConfig;
use domain::{Audit, AuditDue, AuditOutcome, Plan, PlanId, PlanStatus, Role, Work, WorkId, repairs};
use llm::{LlmClient, StageRun};
use store::StoreError;
use tracing::{info, instrument};

use self::amend::Decided;
pub(crate) use self::amend::{put_into, take, words_of_a_failed_write, write as write_amendment};
pub use self::direct::{Past, question_config};
use self::fix::fix_for;
pub(super) use self::reviewers::Auditors;
pub use self::reviewers::{audited_plan, try_change};
use self::step::{Step, next_step};
use super::{Ended, saved_halfway};
use crate::daemon::DaemonContext;
use crate::daemon::context::{
    PlanSummaryExtras, begin_audit_if_finished, compute_plan_summary_extras, panic_message, start_waiting_works,
    transition_and_persist_plan,
};
use crate::daemon::git;

/// How often the audits of one Plan may begin again by themselves after they were
/// cut short, all rounds together.
const MAX_RESTARTS: usize = 2;

/// How often a new Work gets another id when its own is taken.
const NEW_IDS: usize = 5;

/// Whoever looks at the merged branch.
pub(super) trait Reviewers: Sync {
    /// Compare `audit.head_commit` with the plan, and write what was found into
    /// `audit`. It may save `audit` meanwhile, so that an audit that is cut short goes
    /// on from there. The future is dropped at the time limit and when the daemon ends.
    fn look(&self, plan: &Plan, works: &[Work], audit: &mut Audit) -> impl Future<Output = Seen> + Send;
}

pub(super) enum Seen {
    /// The audit is finished.
    Reviewed,
    /// The Plan is not in its audit any more, for example because the operator has
    /// stalled it. The audit goes on when it is back.
    PlanLeft,
    /// The Plan cannot complete with this look, for this reason. The audit is not
    /// finished, and a revival goes on with it.
    Stall(String),
}

/// Take a Plan whose Works have all ended through its audit, until it is
/// complete, has a repair to build, or cannot go on.
#[instrument(name = "daemon.audit", level = "info", skip_all, fields(plan_id = %plan_id))]
pub(super) async fn audit<L, R>(ctx: &Arc<DaemonContext<L>>, plan_id: &PlanId, reviewers: &R) -> Ended
where
    L: LlmClient + Send + Sync + 'static,
    R: Reviewers,
{
    // Why the last audit was cut short. Unknown when it was in another process.
    let mut cut_short = None;
    let mut is_first = true;
    loop {
        if ctx.shutdown().requested() {
            return Ended::Done;
        }
        let step = advance(ctx, plan_id, reviewers, &mut cut_short, is_first).await;
        is_first = false;
        match step {
            Ok(None) => {}
            Ok(Some(ended)) => return ended,
            Err(e) => {
                return Ended::Broke(format!(
                    "every Work is finished, but the audit of the Plan could not go on: {e}"
                ));
            }
        }
    }
}

/// One step. `None` when another one follows. `is_first`: this run of the audit has done
/// nothing yet.
async fn advance<L, R>(
    ctx: &Arc<DaemonContext<L>>,
    plan_id: &PlanId,
    reviewers: &R,
    cut_short: &mut Option<String>,
    is_first: bool,
) -> Result<Option<Ended>, String>
where
    L: LlmClient + Send + Sync + 'static,
    R: Reviewers,
{
    let begun = begin_audit_if_finished(ctx, plan_id).await;
    // The Plan was `Active` with all Works ended. After its first audit that has two
    // reasons: the operator revived it, or a repair was given up. A restart leaves the
    // status as it is. With an unfinished audit it is always a revival, because loopr
    // orders a repair, and so leaves the audit for `Active`, only after a finished one.
    let is_revived = begun == Ok(true);
    let mut plan = ctx.store.plans().get(plan_id).await.map_err(unreadable)?;
    match plan.status {
        PlanStatus::Auditing => {}
        // Its last Work ended somewhere else at the same time, or it has an open one.
        PlanStatus::Active => return begun.map(|_| Some(Ended::Done)),
        _ => return Ok(Some(Ended::Done)),
    }
    let works = ctx.store.works().list_by_parent_id(plan_id).await.map_err(unreadable)?;
    let audits = ctx.store.audits().list_by_plan_id(plan_id).await.map_err(unreadable)?;
    let tip = tip_of(ctx, &plan).await?;

    let step = next_step(&plan, &audits, &works, &tip, &ctx.audit_config);
    // Before anything is ordered or paid for a check that can be green by now. Once per run
    // of the audit, and not only when it was revived: the daemon can end meanwhile, and then
    // nothing says that the operator had asked for it.
    if is_first
        && step.is_about_a_blocked_audit()
        && let Some(last) = audits.last().filter(|a| a.red_checks().next().is_some())
    {
        return check_again(ctx, last).await;
    }
    match step {
        Step::Build => {
            leave(ctx, &mut plan, works, PlanStatus::Active, PlanSummaryExtras::default()).await?;
            start_waiting_works(Arc::clone(ctx), plan_id.clone()).await;
            Ok(Some(Ended::Done))
        }
        Step::Begin { round } => {
            let Some(audit) = begin(ctx, &plan, &audits, round, tip).await? else {
                return Ok(None);
            };
            look(ctx, &plan, &works, audit, audits.last(), reviewers, cut_short).await
        }
        Step::BeginAgain(mut audit) => {
            let why = cut_short.take();
            let last = audits.iter().rfind(|a| a.id != audit.id);
            // Without a look, nothing can be cut short.
            let counts = !is_skipped(&ctx.audit_config, Some(&audit), last);
            if counts && (why.is_some() || !is_revived) {
                audit
                    .interruptions
                    .push(why.unwrap_or_else(|| "it had no result, for example because the daemon ended".to_string()));
            }
            audit.go_on_at(tip);
            save(ctx, &mut audit).await?;
            let earlier = audits.iter().filter(|a| a.id != audit.id);
            let all: Vec<&str> = earlier
                .chain([&audit])
                .flat_map(|a| &a.interruptions)
                .map(String::as_str)
                .collect();
            // Each revival by the operator allows one more try.
            if counts && !is_revived && all.len() > MAX_RESTARTS {
                return Ok(Some(Ended::GaveUp(format!(
                    "the audit was cut short {} times, and it begins again at most {MAX_RESTARTS} times by itself. \
                     `loopr plan override {plan_id} --to active` allows one more try. Why it was cut short:\n- {}",
                    all.len(),
                    all.join("\n- ")
                ))));
            }
            info!(audit_id = %audit.id, interruptions = ?all, is_revived, "the audit goes on");
            look(ctx, &plan, &works, audit, last, reviewers, cut_short).await
        }
        Step::Ask(audit) => {
            // It would not count for `max-repairs`, and the answer could order one more.
            if let Some(stall) = repairs_saved_halfway(ctx, plan_id, &works).await? {
                return Ok(Some(stall));
            }
            // Without the files for it, no answer could order a repair.
            if let Err(why) = repair_of(&ctx.target, &plan, &works, &audits, &audit, None).await? {
                return Ok(Some(Ended::GaveUp(why)));
            }
            // Boxed: the future of an audit is near the stack of a worker already.
            Box::pin(direct::ask(ctx, &plan, &works, &audits, &audit, &tip)).await
        }
        Step::Amend {
            audit,
            amendment,
            waits,
        } => {
            let decided = Decided {
                ctx,
                plan: &plan,
                works: &works,
                audits: &audits,
                audit: &audit,
                tip: &tip,
            };
            // Boxed: see above.
            if waits {
                Box::pin(decided.wait(amendment)).await
            } else {
                Box::pin(decided.check(amendment)).await
            }
        }
        Step::Repair { audit, direction } => {
            let decided = Decided {
                ctx,
                plan: &plan,
                works: &works,
                audits: &audits,
                audit: &audit,
                tip: &tip,
            };
            order_repair(&decided, direction).await
        }
        Step::Complete => {
            let extras = compute_plan_summary_extras(&ctx.store, plan_id, &works).await;
            // Another Plan can merge into the same branch. A commit by hand in this instant
            // is possible, and the audit names the commit that it looked at.
            let _git = ctx.git_lock.lock().await;
            if tip_of(ctx, &plan).await? != tip {
                return Ok(None);
            }
            leave(ctx, &mut plan, works, PlanStatus::Complete, extras).await?;
            info!(audited_commit = %tip, "the Plan is complete with the commit that was audited");
            Ok(Some(Ended::Done))
        }
        Step::Stall(reason) => Ok(Some(Ended::GaveUp(reason))),
    }
}

/// Save the Work that repairs what the audit has found. It is made under both locks, from the
/// Plan as it is then: the operator can have stalled it and changed its words since the step was
/// decided. Then nothing is ordered, and the next step is decided anew.
async fn order_repair<L: LlmClient + Send + Sync + 'static>(
    decided: &Decided<'_, L>,
    direction: Option<usize>,
) -> Result<Option<Ended>, String> {
    let Decided {
        ctx,
        plan,
        works,
        audits,
        audit,
        tip,
    } = decided;
    let _git = ctx.git_lock.lock().await;
    // `audit.dismiss` and `plan.amend` hold it too, so nothing is dismissed and no word changes
    // while the Work is made.
    let _dismissals = ctx.runners.lock().await;
    let stored = ctx.store.audits().get(&audit.id).await.map_err(unreadable)?;
    let now = ctx.store.plans().get(&plan.id).await.map_err(unreadable)?;
    let changes = |plan: &Plan| plan.applied_amendments().count();
    let is_as_decided =
        stored.updated_at == audit.updated_at && now.status == PlanStatus::Auditing && changes(&now) == changes(plan);
    if !is_as_decided || tip_of(ctx, &now).await? != *tip {
        info!(audit_id = %audit.id, "something has changed since the repair was decided; none is ordered");
        return Ok(None);
    }
    let fix = match repair_of(&ctx.target, &now, works, audits, audit, direction).await? {
        Ok(fix) => fix,
        Err(why) => return Ok(Some(Ended::GaveUp(why))),
    };
    // It can have been ordered already.
    if let Some(stall) = repairs_saved_halfway(ctx, &plan.id, works).await? {
        return Ok(Some(stall));
    }
    let id = order_fix(ctx, fix).await?;
    info!(audit_id = %audit.id, work_id = %id, ?direction, "the audit has blocking findings; a new Work repairs them");
    if direction.is_some() {
        trace_order(ctx, &plan.id, &id).await;
    }
    Ok(None)
}

/// The stall for repairs of the Plan that the store has in its file and not in its index.
/// `works` are those of the index.
async fn repairs_saved_halfway<L: LlmClient + Send + Sync + 'static>(
    ctx: &DaemonContext<L>,
    plan_id: &PlanId,
    works: &[Work],
) -> Result<Option<Ended>, String> {
    let in_file = ctx.store.works().list_by_parent_id_in_file(plan_id).await;
    let mut missing = in_file.map_err(unreadable)?;
    missing.retain(|w| w.fixes_audit.is_some() && works.iter().all(|known| known.id != w.id));
    Ok((!missing.is_empty()).then(|| Ended::GaveUp(saved_halfway(plan_id, missing.len()))))
}

/// Run the configured checks of a finished audit once more, on the same commit: a red one
/// can have been an accident, and nobody can overrule it. A revival by the operator leads
/// here, and so do a repair that was given up and a restart of the daemon. No model is asked. What they say now
/// decides, and the results from before are kept.
async fn check_again<L: LlmClient + Send + Sync + 'static>(
    ctx: &Arc<DaemonContext<L>>,
    audit: &Audit,
) -> Result<Option<Ended>, String> {
    let limit = ctx.audit_config.time_limit_secs;
    let shutdown = ctx.shutdown();
    let running = tokio::time::timeout(Duration::from_secs(limit), checks::run(ctx, audit));
    let ran = tokio::select! {
        _ = shutdown.wait() => return Ok(Some(Ended::Done)),
        ran = running => ran,
    };
    let why = match ran {
        Ok(Ok(checks)) => {
            // Something can have been dismissed meanwhile.
            let _dismissals = ctx.runners.lock().await;
            let mut audit = ctx.store.audits().get(&audit.id).await.map_err(unreadable)?;
            checks::replace(&mut audit, checks);
            save(ctx, &mut audit).await?;
            info!(audit_id = %audit.id, red = audit.red_checks().count(), "the configured checks ran again");
            return Ok(None);
        }
        Ok(Err(why)) => why,
        Err(_) => format!("they took longer than `audit.time-limit-secs`, which is {limit}"),
    };
    Ok(Some(Ended::GaveUp(format!(
        "the configured checks were red on the merged branch, and they could not run again: {why}"
    ))))
}

/// Save a new audit of `tip`. After a round that reviewers have finished, it only looks
/// at what can have changed, unless the plan has new words since. `None` when a finding of the
/// last round was dismissed since `earlier` was read: the next step is decided anew.
async fn begin<L: LlmClient + Send + Sync + 'static>(
    ctx: &DaemonContext<L>,
    plan: &Plan,
    earlier: &[Audit],
    round: u32,
    tip: String,
) -> Result<Option<Audit>, String> {
    // `audit.dismiss` holds it too, and takes only the last audit. So a dismissal is there before
    // this round, or it is refused.
    let _dismissals = ctx.runners.lock().await;
    if let Some(last) = earlier.last() {
        let now = ctx.store.audits().get(&last.id).await.map_err(unreadable)?;
        if now.updated_at != last.updated_at {
            return Ok(None);
        }
    }
    let mut audit = Audit::new(plan.id.clone(), round, plan.base_commit.clone(), tip);
    let last = earlier.last().filter(|a| a.outcome == Some(AuditOutcome::Reviewed));
    audit.follows = last.map(|a| a.head_commit.clone());
    audit.amendments = plan.applied_amendments().count();
    let is_after_a_change = !repeat::changed_items(&audit, plan, earlier).is_empty();
    audit.due = Some(match audit.follows.is_some() && !is_after_a_change {
        true => AuditDue::Broken,
        false => AuditDue::All,
    });
    ctx.store.audits().create(audit.clone()).await.map_err(unsaved)?;
    Ok(Some(audit))
}

/// Run the reviewers on `audit`, which is saved, and save what they found. The
/// result is saved also when the operator stalled the Plan meanwhile: the revival
/// then needs no other audit. `last` is the round before.
async fn look<L, R>(
    ctx: &DaemonContext<L>,
    plan: &Plan,
    works: &[Work],
    mut audit: Audit,
    last: Option<&Audit>,
    reviewers: &R,
    cut_short: &mut Option<String>,
) -> Result<Option<Ended>, String>
where
    L: LlmClient + Send + Sync + 'static,
    R: Reviewers,
{
    let mut stage = StageRun::new(ctx.auditor_call(&plan.id), "audit");
    for (name, value) in [("audit_id", audit.id.as_ref()), ("head_commit", &audit.head_commit)] {
        stage.input(name, value);
    }
    stage.input("base_commit", &audit.base_commit);
    stage.input("round", &audit.round);
    stage.start();
    if let Some(shown) = ctx.summary_fanout.refresh_audit(&plan.id).await {
        ctx.summary_fanout.emit_audit_event("audit.started", &plan.id, &shown);
    }
    let looked = match is_skipped(&ctx.audit_config, Some(&audit), last) {
        true => Ok(AuditOutcome::Skipped),
        false => look_within(ctx, plan, works, &mut audit, reviewers).await,
    };
    let ended = match looked {
        Ok(outcome) => {
            audit.outcome = Some(outcome);
            save(ctx, &mut audit).await?;
            info!(
                audit_id = %audit.id,
                round = audit.round,
                head_commit = %audit.head_commit,
                ?outcome,
                findings = audit.findings.len(),
                open_findings = audit.open_findings().count(),
                spent_micros = audit.spent_micros(),
                degraded = ?audit.degraded,
                "the audit is finished"
            );
            Ok(None)
        }
        Err(NoResult::Shutdown) => return Ok(Some(Ended::Done)),
        Err(NoResult::PlanLeft) => Err((None, "the Plan has left its audit".to_string())),
        Err(NoResult::CutShort(why)) => {
            *cut_short = Some(why.clone());
            Err((None, why))
        }
        Err(NoResult::Stalled(why)) => Err((Some(Ended::GaveUp(why.clone())), why)),
    };
    if let Some(shown) = ctx.summary_fanout.refresh_audit(&plan.id).await {
        stage.output("audit", &shown);
        ctx.summary_fanout.emit_audit_event("audit.ended", &plan.id, &shown);
    }
    match ended {
        Ok(next) => {
            stage.succeed();
            Ok(next)
        }
        Err((next, why)) => {
            stage.fail(why);
            Ok(next)
        }
    }
}

/// Whether nobody looks at the branch. Switching the audit off does not take back what it
/// has found: such an audit goes on, and so does the one after a repair. `audit` is `None` for a
/// round that has not begun. After a change to the plan that nobody has seen, [`next_step`]
/// stalls instead of a skipped round.
fn is_skipped(config: &AuditConfig, audit: Option<&Audit>, last: Option<&Audit>) -> bool {
    let has_found_nothing = audit.is_none_or(|audit| audit.findings.is_empty());
    !config.enabled && has_found_nothing && !last.is_some_and(Audit::is_blocked)
}

/// Why an audit is not finished.
enum NoResult {
    /// The daemon ends.
    Shutdown,
    PlanLeft,
    /// It begins again by itself.
    CutShort(String),
    Stalled(String),
}

/// The looks of the reviewers, within the time limit.
async fn look_within<L, R>(
    ctx: &DaemonContext<L>,
    plan: &Plan,
    works: &[Work],
    audit: &mut Audit,
    reviewers: &R,
) -> Result<AuditOutcome, NoResult>
where
    L: LlmClient + Send + Sync + 'static,
    R: Reviewers,
{
    let limit = ctx.audit_config.time_limit_secs;
    let shutdown = ctx.shutdown();
    let looking = llm::catch_panic(Box::pin(reviewers.look(plan, works, audit)));
    let looked = tokio::select! {
        _ = shutdown.wait() => return Err(NoResult::Shutdown),
        looked = tokio::time::timeout(Duration::from_secs(limit), looking) => looked,
    };
    match looked {
        Ok(Ok(Seen::Reviewed)) => Ok(AuditOutcome::Reviewed),
        Ok(Ok(Seen::PlanLeft)) => Err(NoResult::PlanLeft),
        Ok(Ok(Seen::Stall(reason))) => Err(NoResult::Stalled(reason)),
        Ok(Err(panic)) => Err(NoResult::CutShort(format!("it panicked: {}", panic_message(&*panic)))),
        Err(_) => Err(NoResult::CutShort(format!(
            "it took longer than `audit.time-limit-secs`, which is {limit}"
        ))),
    }
}

/// The Work that repairs `audit`, or why no Work can. `audits` are all of the Plan, and
/// `direction` is the answer in `audit.directions` that orders it.
pub async fn repair_of(
    target: &Path,
    plan: &Plan,
    works: &[Work],
    audits: &[Audit],
    audit: &Audit,
    direction: Option<usize>,
) -> Result<Result<Work, String>, String> {
    let files = git::files_of(target, &audit.head_commit).await;
    let files = files.map_err(|e| format!("the files of the audited commit could not be listed: {e}"))?;
    let last = repairs(audits, works).pop();
    Ok(fix_for(audit, direction, last, &plan.goal, works, &files))
}

/// The trace line of a repair that an answer of the Director has ordered: the audit as a
/// person reads it, with the Work under the answer.
async fn trace_order<L: LlmClient + Send + Sync + 'static>(ctx: &DaemonContext<L>, plan_id: &PlanId, work: &WorkId) {
    if let Some(shown) = ctx.summary_fanout.refresh_audit(plan_id).await {
        let mut stage = StageRun::new(ctx.director_call(plan_id), "order-repair");
        stage.input("work_id", work.as_ref());
        stage.start();
        stage.output("audit", &shown);
        stage.succeed();
    }
}

async fn order_fix<L: LlmClient + Send + Sync + 'static>(
    ctx: &DaemonContext<L>,
    mut fix: Work,
) -> Result<WorkId, String> {
    for _ in 0..NEW_IDS {
        match ctx.store.works().create(fix.clone()).await {
            Err(StoreError::AlreadyExists { .. }) => fix.id = WorkId::new(),
            saved => return saved.map_err(unsaved),
        }
    }
    Err(format!("no free id for the Work after {NEW_IDS} tries"))
}

/// The last commit of the Plan's branch.
pub(crate) async fn tip_of<L: LlmClient + Send + Sync + 'static>(
    ctx: &DaemonContext<L>,
    plan: &Plan,
) -> Result<String, String> {
    let branch = integrator::branch_of(plan, &ctx.target, &ctx.integrator_config)
        .await
        .map_err(|e| format!("the branch of the Plan could not be told: {e}"))?;
    git::tip_of(&ctx.target, &branch)
        .await
        .map_err(|e| format!("the branch of the Plan could not be read: {e}"))
}

async fn save<L: LlmClient + Send + Sync + 'static>(ctx: &DaemonContext<L>, audit: &mut Audit) -> Result<(), String> {
    audit.updated_at = ctx
        .store
        .audits()
        .update(audit.clone(), audit.updated_at)
        .await
        .map_err(unsaved)?;
    ctx.summary_fanout.refresh_audit(&audit.plan_id).await;
    Ok(())
}

/// Plan `Auditing` -> `to`.
async fn leave<L: LlmClient + Send + Sync + 'static>(
    ctx: &DaemonContext<L>,
    plan: &mut Plan,
    works: Vec<Work>,
    to: PlanStatus,
    extras: PlanSummaryExtras,
) -> Result<(), String> {
    transition_and_persist_plan(&*ctx.summary_fanout, plan, works, to, Role::Reactor, extras, false).await?;
    info!(%to, "the Plan has left its audit");
    Ok(())
}

fn unreadable(e: StoreError) -> String {
    format!("the store could not be read: {e}")
}

fn unsaved(e: StoreError) -> String {
    format!("the store could not be written: {e}")
}

#[cfg(test)]
mod tests;
