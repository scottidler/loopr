//! One runner per Plan: a decomposition, a Director, the final audit, or a short
//! job that stalls the Plan.
//!
//! [`Runners`] says which Plans have one. A [`start`] while one runs only asks it
//! to run again. When a job ends, [`next_job`] decides under the same lock what
//! follows, so a Plan that was revived in the meantime is not left alone.
//!
//! No live Plan, active or in its audit, stays without a runner. The job that ends on one is followed
//! by another (with a limit when nothing got better), or the Plan stalls with
//! the reason, or it waits for the budget, and `budget.reset` starts it.

mod audit;
mod director;

use std::collections::HashMap;
use std::future::Future;
use std::mem::{Discriminant, discriminant};
use std::pin::Pin;
use std::sync::Arc;

use agents::{restart_backoff, waits_for_an_answer};
use domain::{Plan, PlanId, PlanStatus, Role};
use llm::LlmClient;
use store::StoreError;
use tracing::{debug, error, info, warn};

pub use self::audit::{Past, audited_plan, question_config, repair_of, try_change};
/// For the paid test of the Director after a failed repair: what loopr asks and orders.
pub(crate) use self::audit::{put_into, take, tip_of, words_of_a_failed_write, write_amendment};
use crate::daemon::DaemonContext;
use crate::daemon::context::{fault_of, is_finished, panic_message, stall_and_persist_plan, start_waiting_works};
use crate::transport::handler::decompose_and_dispatch;

const WAITS_FOR_THE_BUDGET: &str = "the Plan waits for the budget. Raise `budgets.per-run-cost-usd` and restart the \
     daemon; `loopr budget reset` alone does not change the cap";

type BoxedFuture = Pin<Box<dyn Future<Output = ()> + Send>>;

/// The Plans that have a runner, and whether it has to run again.
///
/// Whoever revives a Plan holds the lock from before the write until
/// [`run_again`](Self::run_again). Otherwise the Director that has just stalled
/// the Plan could end in between and stall it once more.
#[derive(Default)]
pub struct Runners(HashMap<PlanId, bool>);

impl Runners {
    /// Ask the runner of this Plan to look again when it ends. `false` when the
    /// Plan has none.
    pub fn run_again(&mut self, plan_id: &PlanId) -> bool {
        match self.0.get_mut(plan_id) {
            Some(again) => {
                *again = true;
                true
            }
            None => false,
        }
    }

    pub(crate) fn has(&self, plan_id: &PlanId) -> bool {
        self.0.contains_key(plan_id)
    }

    #[cfg(test)]
    pub(crate) fn insert_for_test(&mut self, plan_id: &PlanId) {
        self.0.insert(plan_id.clone(), false);
    }

    fn take_again(&mut self, plan_id: &PlanId) -> bool {
        self.0.get_mut(plan_id).is_some_and(std::mem::take)
    }
}

/// How a job ended.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Ended {
    /// As it should. The store says what follows.
    Done,
    /// Another try would not help. The Plan stalls with this reason.
    GaveUp(String),
    /// It may be tried again.
    Broke(String),
}

enum Job {
    Decompose(Box<Plan>),
    Direct,
    /// Also begins it, when that is not done yet.
    Audit,
    /// Only when the first write of the stall failed.
    Stall(String),
}

/// Start the Works of a Plan that wait for an Implementer, and its runner.
/// For a revival, a start of the daemon and a reset of the budget.
pub(crate) async fn resume<L: LlmClient + Send + Sync + 'static>(ctx: &Arc<DaemonContext<L>>, plan_id: &PlanId) {
    start_waiting_works(Arc::clone(ctx), plan_id.clone()).await;
    start(ctx, plan_id).await;
}

pub(crate) async fn resume_live_plans<L: LlmClient + Send + Sync + 'static>(
    ctx: &Arc<DaemonContext<L>>,
) -> Result<(), StoreError> {
    let mut plans = ctx.store.plans().list().await?;
    plans.retain(|p| p.status.is_live());
    info!(plan_count = plans.len(), "resuming the live Plans");
    for plan in plans {
        resume(ctx, &plan.id).await;
    }
    Ok(())
}

/// Make sure that a live Plan has a runner. The one place that starts any.
///
/// Boxed, because the spawn chain leads back here (E0391).
pub(crate) fn start<L: LlmClient + Send + Sync + 'static>(
    ctx: &Arc<DaemonContext<L>>,
    plan_id: &PlanId,
) -> BoxedFuture {
    let (ctx, plan_id) = (Arc::clone(ctx), plan_id.clone());
    Box::pin(async move {
        let mut runners = ctx.runners.lock().await;
        if ctx.shutdown().requested() {
            warn!(plan_id = %plan_id, "shutdown in progress; the Plan waits for the next start");
            return;
        }
        if runners.run_again(&plan_id) {
            debug!(plan_id = %plan_id, "the Plan has a runner; it looks again when it ends");
            return;
        }
        let mut failures = 0;
        let job = match look(&ctx, &plan_id).await {
            Some(Job::Stall(reason)) => try_to_stall(&ctx, &plan_id, reason, &mut failures).await,
            job => job,
        };
        let Some(job) = job else { return };
        runners.0.insert(plan_id.clone(), false);
        drop(runners);
        spawn(ctx, plan_id, job, failures).await;
    })
}

/// Put `job` into its pool. The registry is not locked here: the drain of a pool
/// holds the pool's lock while it waits for jobs that need the registry.
fn spawn<L: LlmClient + Send + Sync + 'static>(
    ctx: Arc<DaemonContext<L>>,
    plan_id: PlanId,
    job: Job,
    failures: u32,
) -> BoxedFuture {
    Box::pin(async move {
        let mut tasks = match job {
            Job::Decompose(_) => ctx.plan_create_tasks.lock().await,
            Job::Direct | Job::Audit | Job::Stall(_) => ctx.director_tasks.lock().await,
        };
        // Under the lock: this pool may be drained already.
        if ctx.shutdown().requested() {
            return;
        }
        tasks.spawn(run(Arc::clone(&ctx), plan_id, job, failures));
    })
}

/// Do `job` and what follows it. A job of the other pool moves there.
async fn run<L: LlmClient + Send + Sync + 'static>(
    ctx: Arc<DaemonContext<L>>,
    plan_id: PlanId,
    mut job: Job,
    mut failures: u32,
) {
    loop {
        let ran = discriminant(&job);
        let was_decomposition = matches!(job, Job::Decompose(_));
        // Boxed for the same reason as `run_implementer`.
        let work = Box::pin(carry_out(&ctx, &plan_id, job, failures));
        let ended = match llm::catch_panic(work).await {
            Ok(ended) => ended,
            Err(panic) => {
                let message = panic_message(&*panic);
                error!(plan_id = %plan_id, panic = %message, "the runner of the Plan panicked");
                Ended::Broke(format!("the last run panicked: {message}"))
            }
        };
        let Some(next) = next_job(&ctx, &plan_id, ran, ended, &mut failures).await else {
            return;
        };
        if matches!(next, Job::Decompose(_)) != was_decomposition {
            return spawn(ctx, plan_id, next, failures).await;
        }
        job = next;
    }
}

async fn carry_out<L: LlmClient + Send + Sync + 'static>(
    ctx: &Arc<DaemonContext<L>>,
    plan_id: &PlanId,
    job: Job,
    failures: u32,
) -> Ended {
    if failures > 0 {
        let shutdown = ctx.shutdown();
        tokio::select! {
            _ = shutdown.wait() => return Ended::Done,
            _ = tokio::time::sleep(restart_backoff(failures)) => {}
        }
    }
    match job {
        Job::Decompose(plan) => decompose_and_dispatch(ctx, *plan).await,
        Job::Direct => match Box::pin(ctx.give_up_ended_repairs(plan_id)).await {
            Ok(()) => director::direct(ctx, plan_id).await,
            Err(e) => Ended::Broke(format!(
                "the repair of the final audit is over and could not be given up: {e}"
            )),
        },
        Job::Audit => audit::audit(ctx, plan_id, &audit::Auditors(ctx)).await,
        Job::Stall(reason) => Ended::GaveUp(reason),
    }
}

/// What follows a job. Without anything, the Plan has no runner any more.
async fn next_job<L: LlmClient + Send + Sync + 'static>(
    ctx: &Arc<DaemonContext<L>>,
    plan_id: &PlanId,
    ran: Discriminant<Job>,
    ended: Ended,
    failures: &mut u32,
) -> Option<Job> {
    let mut runners = ctx.runners.lock().await;
    let again = runners.take_again(plan_id);
    let next = if ctx.shutdown().requested() {
        None
    } else {
        decide(ctx, plan_id, again, ran, ended, failures).await
    };
    if next.is_none() {
        runners.0.remove(plan_id);
    }
    next
}

async fn decide<L: LlmClient + Send + Sync + 'static>(
    ctx: &Arc<DaemonContext<L>>,
    plan_id: &PlanId,
    again: bool,
    ran: Discriminant<Job>,
    ended: Ended,
    failures: &mut u32,
) -> Option<Job> {
    let reason = match ended {
        // Somebody revived the Plan after this reason came up.
        Ended::GaveUp(reason) if !again => return try_to_stall(ctx, plan_id, reason, failures).await,
        Ended::GaveUp(reason) | Ended::Broke(reason) => reason,
        Ended::Done => "its runner ended and left the Plan as it was".to_string(),
    };
    let next = match look(ctx, plan_id).await? {
        Job::Stall(reason) => return try_to_stall(ctx, plan_id, reason, failures).await,
        next => next,
    };
    if again || discriminant(&next) != ran {
        *failures = 0;
        return Some(next);
    }
    *failures += 1;
    let limit = ctx.director_config.max_restarts;
    if *failures > limit {
        return try_to_stall(
            ctx,
            plan_id,
            format!("given up after {limit} restarts: {reason}"),
            failures,
        )
        .await;
    }
    warn!(plan_id = %plan_id, failures, limit, %reason, "starting the runner of the Plan again");
    Some(next)
}

/// What a live Plan needs now, from the store alone. `None` when it is not
/// live, or when it waits for the budget.
async fn look<L: LlmClient + Send + Sync + 'static>(ctx: &Arc<DaemonContext<L>>, plan_id: &PlanId) -> Option<Job> {
    let plan = match ctx.store.plans().get(plan_id).await {
        Ok(plan) => plan,
        Err(StoreError::RecordNotFound { .. }) => return None,
        Err(e) => return Some(Job::Stall(format!("the Plan could not be read: {e}"))),
    };
    if !plan.status.is_live() {
        return None;
    }
    let is_in_audit = plan.status == PlanStatus::Auditing;
    // A failed read is not "no Works": that would decompose the Plan again.
    let works = match ctx.store.works().list_by_parent_id(plan_id).await {
        Ok(works) => works,
        // The audit reads them itself, and tries again.
        Err(_) if is_in_audit => return Some(Job::Audit),
        Err(e) => return Some(Job::Stall(format!("the Works of the Plan could not be read: {e}"))),
    };
    if !works.is_empty()
        && let Some(fault) = fault_of(&plan, &works)
    {
        return Some(Job::Stall(fault));
    }
    // Not left to the Director, which does not run without a budget.
    if let Some(question) = waits_for_an_answer(plan_id, &works) {
        return Some(Job::Stall(question));
    }
    if is_in_audit {
        return Some(Job::Audit);
    }
    if works.is_empty() {
        if let Some(reason) = works_only_in_the_file(ctx, plan_id).await {
            return Some(Job::Stall(reason));
        }
        if ctx.budget_blocks_spawn("decomposer", plan_id.as_ref()) {
            warn!(plan_id = %plan_id, "{WAITS_FOR_THE_BUDGET}");
            return None;
        }
        return Some(Job::Decompose(Box::new(plan)));
    }
    if is_finished(&works) {
        return Some(Job::Audit);
    }
    if ctx.budget_blocks_spawn("director", plan_id.as_ref()) {
        warn!(plan_id = %plan_id, "{WAITS_FOR_THE_BUDGET}");
        return None;
    }
    Some(Job::Direct)
}

/// Works can be saved in the file of the store and be missing in its index, when a write
/// failed halfway. Another decomposition would add a second set to them, and the next
/// start of the daemon reads all of the file.
async fn works_only_in_the_file<L: LlmClient + Send + Sync + 'static>(
    ctx: &Arc<DaemonContext<L>>,
    plan_id: &PlanId,
) -> Option<String> {
    match ctx.store.works().list_by_parent_id_in_file(plan_id).await {
        Ok(works) if works.is_empty() => None,
        Ok(works) => Some(saved_halfway(plan_id, works.len())),
        Err(e) => Some(format!("the Works of the Plan could not be read: {e}")),
    }
}

fn saved_halfway(plan_id: &PlanId, works: usize) -> String {
    format!(
        "{works} Works of the Plan were saved only halfway: the store has them in its file and not in its index. A \
         restart of the daemon reads them again. To go on:\n    loopr daemon stop\n    loopr plan override {plan_id} \
         --to active"
    )
}

/// Stall a live Plan. When that cannot be saved, stalling it is the next job,
/// until it is.
async fn try_to_stall<L: LlmClient + Send + Sync + 'static>(
    ctx: &Arc<DaemonContext<L>>,
    plan_id: &PlanId,
    reason: String,
    failures: &mut u32,
) -> Option<Job> {
    let stalled = match ctx.store.plans().get(plan_id).await {
        Ok(plan) if !plan.status.is_live() => return None,
        Err(StoreError::RecordNotFound { .. }) => return None,
        Ok(mut plan) => {
            // Only for the summary.
            let works = ctx.store.works().list_by_parent_id(plan_id).await.unwrap_or_default();
            stall_and_persist_plan(&*ctx.summary_fanout, &mut plan, works, reason.clone(), Role::Reactor).await
        }
        Err(e) => Err(e.to_string()),
    };
    match stalled {
        Ok(()) => {
            warn!(plan_id = %plan_id, %reason, "Plan -> Stalled");
            None
        }
        Err(e) => {
            *failures = failures.saturating_add(1);
            error!(plan_id = %plan_id, %reason, error = %e, "the stall could not be saved; trying again");
            Some(Job::Stall(reason))
        }
    }
}
