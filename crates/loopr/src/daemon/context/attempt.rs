//! Where an attempt starts, and how it ends.
//!
//! It starts from the Plan's branch, under the git lock. When it fails, its open
//! Bundles are settled first and then the Work is blocked, both under the git
//! lock, so that no Bundle of it can be merged later. A crash between the two
//! writes leaves a Work in `InReview` whose Bundle has ended, and
//! [`repair_work_in_review`](DaemonContext::repair_work_in_review) finishes that.

use std::sync::Arc;

use domain::{
    Bundle, BundleId, BundleStatus, CheckRun, FailureReason, PlanId, PlanStatus, Role, Work, WorkId, WorkStatus,
};
use integrator::{IntegratorDeps, Landed, Validation, adopt, branch_of, find_landed, how_it_ended, validation_of};
use llm::LlmClient;
use store::{Store, StoreError};
use tokio::sync::MutexGuard;
use tracing::{debug, error, info, instrument, warn};
use worktree::{Worktree, is_current_attempt, newest_bundle};

use super::{
    DaemonContext, TransitionError, finish_done_work, stall_and_persist_plan, transition_and_persist_bundle,
    transition_and_persist_work,
};
use crate::daemon::summary_fanout::SummaryFanout;

/// What became of the open Bundles of an attempt.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Settled {
    /// None is open any more.
    All,
    /// One had landed and was green. The Work is done.
    Adopted,
    /// One is still open. The attempt has not ended.
    No,
}

/// Why a Work whose newest Bundle ended is blocked, from the records alone.
fn cause_of(bundle: &Bundle, check_runs: &[CheckRun]) -> (FailureReason, String) {
    if bundle.status == BundleStatus::Rejected {
        let verdict = match bundle.verification.trim() {
            "" => "the Reviewer rejected the Bundle, and no reason is recorded".to_string(),
            verdict => verdict.to_string(),
        };
        return (FailureReason::ReviewerRejection, verdict);
    }
    let failed_run = check_runs
        .iter()
        .filter(|r| r.executor == Role::Integrator && !r.passed())
        .max_by_key(|r| r.created_at);
    let detail = match (&bundle.failure_reason, failed_run) {
        (Some(FailureReason::Other(detail)), _) => detail.clone(),
        (Some(reason), _) => format!("{reason:?}"),
        (None, Some(run)) => format!(
            "the integration failed: the validation command `{}` {}",
            run.command,
            how_it_ended(run)
        ),
        (None, None) => format!("the Bundle is {}, and no reason is recorded", bundle.status),
    };
    (FailureReason::Other(detail.clone()), detail)
}

impl<L: LlmClient + Send + Sync + 'static> DaemonContext<L> {
    /// The worktree of the current attempt of `work`, on the tip of its Plan's
    /// branch, whatever the target has checked out.
    ///
    /// The git lock is held from reading the branch until the worktree exists,
    /// also when this future is dropped in between: then git still runs. It is not
    /// held afterwards, so never across a model call.
    #[instrument(name = "daemon.start_attempt", level = "debug", skip_all, fields(work_id = %work.id, attempt = work.attempt_count))]
    pub(super) async fn start_attempt(&self, work: &Work) -> Result<Worktree, String> {
        let plan = self
            .store
            .plans()
            .get(&work.parent_id)
            .await
            .map_err(|e| format!("the Plan could not be read: {e}"))?;
        let target = self.target.clone();
        let (work_id, attempt) = (work.id.clone(), work.attempt_count);

        let git = Arc::clone(&self.git_lock).lock_owned().await;
        let branch = branch_of(&plan, &self.target, &self.integrator_config)
            .await
            .map_err(|e| format!("the branch of the Plan is not known: {e}"))?;
        // `HEAD` is what an old Plan gets on a target without a branch.
        let start = if branch == "HEAD" { branch.clone() } else { format!("refs/heads/{branch}") };
        tokio::task::spawn_blocking(move || {
            let _git = git;
            let sha = worktree::resolve_sha(&target, &start)
                .map_err(|e| format!("the branch {branch} of the Plan could not be read: {e}"))?;
            let root = target.join(".loopr").join("worktrees");
            Worktree::create(&target, &root, work_id, attempt, &sha)
                .map_err(|e| format!("the worktree could not be created on {sha}: {e}"))
        })
        .await
        .map_err(|e| format!("creating the worktree broke off: {e}"))?
    }

    pub(super) fn integrator_deps(&self) -> IntegratorDeps<&SummaryFanout<Arc<Store>>, &Store, &Store> {
        IntegratorDeps {
            // Through the fanout, so that the summary of a Bundle follows its status.
            bundle_sink: &*self.summary_fanout,
            works: &*self.store,
            ticks: &*self.store,
            config: self.integrator_config.clone(),
            target: self.target.clone(),
            git_lock: Arc::clone(&self.git_lock),
        }
    }

    /// Block `work` with the reason, and wake the Director. For an attempt that
    /// never got to a Bundle; the others need [`fail_attempt`](Self::fail_attempt).
    pub(super) async fn block_work(&self, work: &mut Work, reason: FailureReason, detail: String) {
        work.failure_reason = Some(reason);
        work.blocked_reason = Some(detail);
        let ended = self.move_work(work, WorkStatus::Blocked, Role::Reactor).await;
        self.log_end(&work.id, ended);
        self.wake_director(&work.parent_id).await;
    }

    /// The current attempt of `work` failed: settle its open Bundles, then block
    /// the Work with the reason, and wake the Director. When a Bundle cannot be
    /// settled, the Work keeps its status, and the next sweep tries again.
    pub(super) async fn fail_attempt(self: &Arc<Self>, work: &mut Work, reason: FailureReason, detail: String) {
        work.failure_reason = Some(reason);
        work.blocked_reason = Some(detail.clone());
        // Boxed for the same reason as `run_implementer`.
        let ended = Box::pin(self.end_attempt(work, &detail, WorkStatus::Blocked, Role::Reactor)).await;
        self.log_end(&work.id, ended);
        self.wake_director(&work.parent_id).await;
    }

    fn log_end(&self, work_id: &WorkId, ended: Result<(), TransitionError>) {
        match ended {
            Ok(()) => {}
            Err(e @ TransitionError::Stale { .. }) => {
                info!(work_id = %work_id, error = %e, "another writer ended the attempt")
            }
            Err(e) => error!(work_id = %work_id, error = %e, "the end of the attempt could not be saved"),
        }
    }

    /// Settle the open Bundles of `work` and move it to `target`. `work` has to be
    /// as it is in the store, or this is `Stale` and nothing changes. The caller
    /// reads from `work.status` whether the attempt has ended.
    pub(crate) async fn end_attempt(
        self: &Arc<Self>,
        work: &mut Work,
        detail: &str,
        target: WorkStatus,
        role: Role,
    ) -> Result<(), TransitionError> {
        // Held until the Work has moved: the integrator looks at the Work under
        // the same lock.
        let (git, settled) = self.settle(work, detail).await?;
        match settled {
            Settled::All => self.move_work(work, target, role).await,
            Settled::Adopted => {
                drop(git);
                self.finish_merged_work(work).await;
                Ok(())
            }
            Settled::No => {
                warn!(work_id = %work.id, detail, "a Bundle of the attempt is still open; the Work keeps its status");
                Ok(())
            }
        }
    }

    async fn move_work(&self, work: &mut Work, target: WorkStatus, role: Role) -> Result<(), TransitionError> {
        transition_and_persist_work(&*self.summary_fanout, work, target, role, true, &self.snapshot).await
    }

    async fn settle(
        &self,
        work: &Work,
        detail: &str,
    ) -> Result<(Option<MutexGuard<'_, ()>>, Settled), TransitionError> {
        // Only the Implementer of the attempt adds Bundles, and it has ended. So
        // without an open one there is nothing to wait for the lock for.
        match self.open_bundles(&work.id).await {
            Ok(open) if open.is_empty() => return Ok((None, Settled::All)),
            Ok(_) => {}
            Err(e) => return Ok((None, unreadable(&work.id, &e))),
        }
        let git = self.git_lock.lock().await;
        let read = async {
            let current = self.store.works().get(&work.id).await?;
            Ok::<_, StoreError>((current, self.open_bundles(&work.id).await?))
        };
        let (current, open) = match read.await {
            Ok(read) => read,
            Err(e) => return Ok((None, unreadable(&work.id, &e))),
        };
        if current.updated_at != work.updated_at {
            return Err(TransitionError::Stale {
                expected: work.updated_at,
                actual: current.updated_at,
            });
        }
        let mut settled = Settled::All;
        for bundle in open {
            match self.settle_bundle(&current, bundle, detail).await {
                Settled::All => {}
                other => settled = other,
            }
        }
        Ok((Some(git), settled))
    }

    async fn open_bundles(&self, work_id: &WorkId) -> Result<Vec<Bundle>, StoreError> {
        let mut bundles = self.store.bundles().list_by_work_id(work_id).await?;
        bundles.retain(|b| !b.status.is_terminal());
        Ok(bundles)
    }

    /// Settle one open Bundle. The caller holds the git lock.
    async fn settle_bundle(&self, work: &Work, bundle: Bundle, detail: &str) -> Settled {
        // The status is written before the merge begins, so git is only asked
        // about a Bundle in `Integrating`.
        if bundle.status == BundleStatus::Integrating {
            match self.landing(work, &bundle).await {
                Ok((_, Landed::No)) => {}
                Ok((branch, Landed::At { merge_commit })) => {
                    return Box::pin(self.settle_landed(work, bundle, branch, merge_commit, detail)).await;
                }
                Err(e) => {
                    warn!(bundle_id = %bundle.id, error = %e, "it cannot be told whether the merge landed; the Bundle stays as it is");
                    return Settled::No;
                }
            }
        }
        self.supersede(bundle, detail).await
    }

    /// The Plan's branch, and whether the merge of `bundle` is on it.
    async fn landing(&self, work: &Work, bundle: &Bundle) -> Result<(String, Landed), String> {
        let plan = self
            .store
            .plans()
            .get(&work.parent_id)
            .await
            .map_err(|e| e.to_string())?;
        let config = &self.integrator_config;
        let branch = branch_of(&plan, &self.target, config)
            .await
            .map_err(|e| e.to_string())?;
        let landed = find_landed(bundle, &branch, &self.target, config)
            .await
            .map_err(|e| e.to_string())?;
        Ok((branch, landed))
    }

    async fn settle_landed(
        &self,
        work: &Work,
        bundle: Bundle,
        branch: String,
        merge_commit: String,
        detail: &str,
    ) -> Settled {
        let current = is_current_attempt(work, &bundle);
        let problem = if current {
            let runs = match self.store.check_runs().list_by_bundle(&bundle.id).await {
                Ok(runs) => runs,
                Err(e) => return unreadable(&work.id, &e),
            };
            match validation_of(&runs, &self.integrator_config.validation_commands) {
                Validation::Green => return self.adopt(work, &bundle, branch, merge_commit).await,
                Validation::Red { command } => format!("its validation `{command}` failed"),
                Validation::Unknown { command } => format!("its validation `{command}` has no result"),
            }
        } else {
            "the attempt that made it is over".to_string()
        };
        let next = if current {
            "Reviving the Plan validates it again"
        } else {
            "Take it out of the branch or keep it, then revive the Plan"
        };
        let reason = format!(
            "commit {merge_commit} on {branch} merges Bundle {} of Work {}, but {problem}. {next}. It came up when: {detail}",
            bundle.id, work.id,
        );
        if !self.stall_plan(&work.parent_id, reason.clone()).await || current {
            return Settled::No;
        }
        // Said once. Otherwise every revival would stall the Plan again.
        self.supersede(bundle, &reason).await
    }

    async fn adopt(&self, work: &Work, bundle: &Bundle, branch: String, merge_commit: String) -> Settled {
        let adopted = match self.store.plans().get(&work.parent_id).await {
            Ok(plan) => adopt(bundle, &plan, branch, merge_commit, &self.integrator_deps())
                .await
                .map_err(|e| e.to_string()),
            Err(e) => Err(e.to_string()),
        };
        match adopted {
            Ok(tick) => {
                info!(bundle_id = %bundle.id, tick_id = %tick.id, "the merge had landed and was green; adopted");
                self.count_tick();
                Settled::Adopted
            }
            Err(e) => {
                warn!(bundle_id = %bundle.id, error = %e, "a merge that landed could not be adopted");
                Settled::No
            }
        }
    }

    pub(super) fn count_tick(&self) {
        match self.snapshot.lock() {
            Ok(mut snap) => {
                snap.ticks_created += 1;
                snap.bundles_merged += 1;
            }
            Err(_) => warn!("snapshot Mutex poisoned; ticks_created/bundles_merged dropped"),
        }
    }

    async fn supersede(&self, mut bundle: Bundle, detail: &str) -> Settled {
        bundle.failure_reason = Some(FailureReason::Other(detail.to_string()));
        let superseded = BundleStatus::Superseded;
        match transition_and_persist_bundle(&*self.summary_fanout, &mut bundle, superseded, Role::Reactor).await {
            Ok(()) => {
                info!(bundle_id = %bundle.id, detail, "Bundle superseded");
                Settled::All
            }
            Err(e) => {
                warn!(bundle_id = %bundle.id, error = %e, "the Bundle could not be superseded");
                Settled::No
            }
        }
    }

    /// `false` when the stall is not saved. A Plan that is not active needs none.
    async fn stall_plan(&self, plan_id: &PlanId, reason: String) -> bool {
        let stalled = match self.store.plans().get(plan_id).await {
            Ok(plan) if plan.status != PlanStatus::Active => Ok(()),
            Ok(mut plan) => {
                // Only for the summary.
                let works = self.store.works().list_by_parent_id(plan_id).await.unwrap_or_default();
                stall_and_persist_plan(&*self.summary_fanout, &mut plan, works, reason.clone(), Role::Reactor).await
            }
            Err(e) => Err(e.to_string()),
        };
        match &stalled {
            Ok(()) => warn!(plan_id = %plan_id, %reason, "Plan -> Stalled"),
            Err(e) => error!(plan_id = %plan_id, %reason, error = %e, "the stall could not be saved"),
        }
        self.wake_director(plan_id).await;
        stalled.is_ok()
    }

    /// Settle a Bundle that the Reviewer or the integrator refused, because it is
    /// not from the current attempt of its Work. The Work stays as it is.
    /// Without this, every sweep would bring the Bundle again.
    pub(super) async fn refuse_bundle(&self, bundle_id: &BundleId) {
        let _git = self.git_lock.lock().await;
        let read = async {
            let bundle = self.store.bundles().get(bundle_id).await?;
            let work = self.store.works().get(&bundle.work_id).await?;
            Ok::<_, StoreError>((bundle, work))
        };
        let (bundle, work) = match read.await {
            Ok(read) => read,
            Err(e) => {
                warn!(bundle_id = %bundle_id, error = %e, "a refused Bundle could not be read");
                return;
            }
        };
        if bundle.status.is_terminal() || is_current_attempt(&work, &bundle) {
            return;
        }
        let detail = format!(
            "this Bundle is from {}, and its Work is {} on attempt {}",
            bundle.branch_name, work.status, work.attempt_count
        );
        warn!(bundle_id = %bundle.id, work_id = %work.id, %detail, "Bundle refused");
        self.settle_bundle(&work, bundle, &detail).await;
    }

    /// Finish what a crash left between the end of a Bundle and the write of its
    /// Work. At the start of the daemon and in the Director's sweep. A second run
    /// finds nothing to do, and one that comes late changes nothing.
    #[instrument(name = "daemon.repair_work_in_review", level = "debug", skip_all, fields(work_id = %work_id))]
    pub(crate) async fn repair_work_in_review(self: &Arc<Self>, work_id: &WorkId) {
        // Read before the records: a task that is gone has written its Work.
        let live = self.live_bundles();
        let read = async {
            // The Work first: see `finish_ended_attempt`.
            let work = self.store.works().get(work_id).await?;
            Ok::<_, StoreError>((work, self.store.bundles().list_by_work_id(work_id).await?))
        };
        let (work, bundles) = match read.await {
            Ok(read) => read,
            Err(e) => {
                warn!(error = %e, "a Work in review could not be read; the next sweep tries again");
                return;
            }
        };
        self.finish_ended_attempt(work, bundles, &live).await;
    }

    /// `work` has to be read before `bundles`. Every write below, also the one
    /// that settles the open Bundles, names the version of `work`. A new attempt
    /// changes the Work before it can add a Bundle, so either `bundles` holds
    /// everything of this attempt, or `work` is stale and nothing is written.
    async fn finish_ended_attempt(self: &Arc<Self>, mut work: Work, bundles: Vec<Bundle>, live: &[BundleId]) {
        let Some(bundle) = newest_bundle(bundles).filter(|b| !live.contains(&b.id)) else {
            return;
        };
        if work.status != WorkStatus::InReview || !bundle.status.is_terminal() {
            return;
        }
        warn!(bundle_id = %bundle.id, bundle_status = %bundle.status, "repairing a Work in review whose Bundle has ended");
        if bundle.status == BundleStatus::Merged {
            return self.finish_merged_work(&mut work).await;
        }
        let runs = self
            .store
            .check_runs()
            .list_by_bundle(&bundle.id)
            .await
            .unwrap_or_default();
        let (reason, detail) = cause_of(&bundle, &runs);
        self.fail_attempt(&mut work, reason, detail).await;
    }

    /// The Bundles that a Reviewer or an integrator works on now.
    fn live_bundles(&self) -> Vec<BundleId> {
        [&self.reviewer_bundle_ids, &self.integrator_bundle_ids]
            .iter()
            .filter_map(|ids| ids.read().ok())
            .flat_map(|ids| ids.keys().cloned().collect::<Vec<_>>())
            .collect()
    }

    /// The Bundle of `work` is merged: `InReview -> Integrated -> Done`, and what
    /// follows a Work that is done.
    pub(super) async fn finish_merged_work(self: &Arc<Self>, work: &mut Work) {
        for (target, role) in [
            (WorkStatus::Integrated, Role::Integrator),
            (WorkStatus::Done, Role::Reactor),
        ] {
            let sink = &*self.summary_fanout;
            match transition_and_persist_work(sink, work, target, role, false, &self.snapshot).await {
                Ok(()) => {}
                // The Director's sweep writes `Done` too. Whoever writes it runs
                // `finish_done_work`.
                Err(TransitionError::Stale { .. }) => {
                    debug!(work_id = %work.id, %target, "another writer finishes the Work");
                    return;
                }
                Err(e) => {
                    error!(work_id = %work.id, %target, error = %e, "a merged Work could not be finished");
                    return;
                }
            }
        }
        // Boxed, because it leads back to the start of an Implementer.
        Box::pin(finish_done_work(Arc::clone(self), work)).await;
    }
}

fn unreadable(work_id: &WorkId, error: &StoreError) -> Settled {
    warn!(work_id = %work_id, %error, "the records of the attempt could not be read");
    Settled::No
}

#[cfg(test)]
mod tests;
