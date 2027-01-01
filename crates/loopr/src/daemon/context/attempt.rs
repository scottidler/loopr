//! Where an attempt starts, and how it ends.
//!
//! It starts from the Plan's branch, under the git lock. When it fails, its open
//! Bundles are settled first and then the Work is blocked, both under the git
//! lock, so that no Bundle of it can be merged later. A crash between the two
//! writes leaves a Work whose Bundle has ended, and
//! [`repair_ended_attempt`](DaemonContext::repair_ended_attempt) finishes that.

use std::sync::Arc;
use std::time::Duration;

use agents::{PhaseContext, THE_STORE, waits_for_an_answer};
use decomposer::{doc_sentences, numbered_plan};
use domain::{
    Bundle, BundleId, BundleStatus, ChangedFiles, FailureCause, FailureReason, PlanId, Role, Work, WorkId, WorkStatus,
};
use integrator::{IntegratorDeps, Landed, Validation, adopt, branch_of, find_landed, validation_of};
use llm::LlmClient;
use store::{Store, StoreError};
use tokio::sync::MutexGuard;
use tracing::{debug, error, info, instrument, warn};
use worktree::{Worktree, attempt_number, is_current_attempt, newest_bundle};

use super::{
    DaemonContext, Failure, TransitionError, block_and_persist_work, finish_done_work, stall_and_persist_plan,
    transition_and_persist_bundle, transition_and_persist_work,
};
use crate::daemon::summary_fanout::SummaryFanout;

/// The waits before evidence is read again.
const EVIDENCE_WAITS: [Duration; 2] = [Duration::from_millis(50), Duration::from_millis(250)];

/// Where a Work goes when its attempt has failed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum NextStatus {
    Blocked,
    /// The next attempt starts at once, because nobody has to decide anything.
    Ready,
}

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

impl<L: LlmClient + Send + Sync + 'static> DaemonContext<L> {
    /// The worktree of the current attempt of `work`, on the tip of its Plan's
    /// branch, whatever the target has checked out.
    ///
    /// The git lock is held from reading the branch until the worktree exists,
    /// also when this future is dropped in between: then git still runs. It is not
    /// held afterwards, so never across a model call.
    #[instrument(name = "daemon.start_attempt", level = "debug", skip_all, fields(work_id = %work.id, attempt = work.attempt_count))]
    pub(super) async fn start_attempt(&self, work: &Work) -> Result<Worktree, Failure> {
        let in_git = |reason: String| Failure::new(FailureCause::GitError, reason);
        let plan = self.store.plans().get(&work.parent_id).await.map_err(|e| {
            Failure::new(
                FailureCause::environment(THE_STORE),
                format!("the Plan could not be read: {e}"),
            )
        })?;
        let target = self.target.clone();
        let (work_id, attempt) = (work.id.clone(), work.attempt_count);

        let git = Arc::clone(&self.git_lock).lock_owned().await;
        let branch = branch_of(&plan, &self.target, &self.integrator_config)
            .await
            .map_err(|e| in_git(format!("the branch of the Plan is not known: {e}")))?;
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
        .map_err(|e| Failure::new(FailureCause::Crashed, format!("creating the worktree broke off: {e}")))?
        .map_err(in_git)
    }

    /// What the attempt needs to ask the Director for files. `None` for a Plan from a goal,
    /// whose Works can run at the same time, and for the Work that repairs an audit.
    pub(super) async fn phase_context(&self, work: &Work) -> Result<Option<PhaseContext>, Failure> {
        let unreadable = |e: StoreError| {
            Failure::new(
                FailureCause::environment(THE_STORE),
                format!("the Plan and its Works could not be read: {e}"),
            )
        };
        let plan = self.store.plans().get(&work.parent_id).await.map_err(unreadable)?;
        let doc = match &plan.doc {
            Some(doc) if work.fixes_audit.is_none() => doc,
            _ => return Ok(None),
        };
        let mut others = self
            .store
            .works()
            .list_by_parent_id(&plan.id)
            .await
            .map_err(unreadable)?;
        others.retain(|other| other.id != work.id && other.fixes_audit.is_none());
        others.sort_by_key(|other| doc.phases.iter().position(|phase| phase.heading == other.title));
        Ok(Some(PhaseContext {
            director_model: self.director_config.model.clone(),
            max_request_chars: self.director_config.max_request_chars,
            numbered: numbered_plan(&plan.goal),
            sentences: doc_sentences(&plan.goal),
            doc: plan.goal,
            others,
        }))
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

    /// Block `work` and wake the Director, for an attempt whose Implementer did
    /// not start. The others need [`fail_attempt`](Self::fail_attempt).
    pub(super) async fn block_unstarted(&self, work: &mut Work, failure: Failure) {
        let failure = failure.with_changed_files(Some(ChangedFiles::none()));
        let sink = &*self.summary_fanout;
        let ended = block_and_persist_work(sink, work, &failure, None, Role::Reactor, &self.snapshot).await;
        self.log_end(&work.id, ended);
        self.wake_director(&work.parent_id).await;
    }

    /// The current attempt of `work` failed: settle its open Bundles, then block
    /// the Work with the reason, and wake the Director. When a Bundle cannot be
    /// settled, the Work keeps its status, and the next sweep tries again.
    pub(super) async fn fail_attempt(self: &Arc<Self>, work: &mut Work, failure: Failure) {
        // Boxed for the same reason as `run_implementer`.
        let ended = Box::pin(self.end_attempt(work, &failure, NextStatus::Blocked, Role::Reactor)).await;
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

    /// Settle the open Bundles of `work`, put the attempt on the list of the
    /// failed ones and move the Work on. `work` has to be as it is in the store,
    /// or this is `Stale` and nothing changes. The caller reads from
    /// `work.status` whether the attempt has ended.
    pub(crate) async fn end_attempt(
        self: &Arc<Self>,
        work: &mut Work,
        failure: &Failure,
        next: NextStatus,
        role: Role,
    ) -> Result<(), TransitionError> {
        // Held until the Work has moved: the integrator looks at the Work under
        // the same lock.
        let (git, settled, bundle) = self.settle(work, failure).await?;
        let (sink, snapshot) = (&*self.summary_fanout, &self.snapshot);
        // The daemon was gone before it could write the Work, so an abort or a
        // failure looks like an attempt that was only cut short.
        let saved = bundle.as_ref().filter(|_| failure.cause == FailureCause::Interrupted);
        let saved = saved.and_then(Failure::saved_with);
        // The same when it had saved a question for the operator. Another attempt would
        // close that without an answer.
        let asked = work
            .open_question()
            .filter(|_| failure.cause == FailureCause::Interrupted);
        let saved = saved.or(asked.map(|question| Failure::new(FailureCause::AskedForHelp, question)));
        let (failure, next) = match &saved {
            Some(saved) => (saved, NextStatus::Blocked),
            None => (failure, next),
        };
        match settled {
            Settled::All => match next {
                NextStatus::Blocked => {
                    block_and_persist_work(sink, work, failure, bundle.as_ref(), role, snapshot).await?;
                    self.stall_for_a_question(work).await;
                    Ok(())
                }
                NextStatus::Ready => {
                    failure.end_attempt(work, bundle.as_ref());
                    transition_and_persist_work(sink, work, WorkStatus::Ready, role, true, snapshot).await
                }
            },
            Settled::Adopted => {
                drop(git);
                self.finish_merged_work(work).await;
                Ok(())
            }
            Settled::No => {
                warn!(work_id = %work.id, detail = failure.reason, "a Bundle of the attempt is still open; the Work keeps its status");
                Ok(())
            }
        }
    }

    /// Stall the Plan of a Work that was blocked with an open question. What a crash or a
    /// failed write leaves undone, the runner of the Plan does before its next job, and
    /// the Director in its next pass.
    async fn stall_for_a_question(&self, work: &Work) {
        if work.open_question().is_none() {
            return;
        }
        let works = self.store.works().list_by_parent_id(&work.parent_id).await;
        let works = works.unwrap_or_else(|_| vec![work.clone()]);
        if let Some(reason) = waits_for_an_answer(&work.parent_id, &works) {
            self.stall_plan(&work.parent_id, reason).await;
        }
    }

    /// Settle the open Bundles, and return the one that this attempt made, whatever
    /// its status is.
    async fn settle(
        &self,
        work: &Work,
        failure: &Failure,
    ) -> Result<(Option<MutexGuard<'_, ()>>, Settled, Option<Bundle>), TransitionError> {
        let is_open = |bundle: &Bundle| !bundle.status.is_terminal();
        let made_by_attempt = |bundles: Vec<Bundle>| {
            newest_bundle(bundles).filter(|b| attempt_number(&b.branch_name) == Some(work.attempt_count))
        };
        // Only the Implementer of the attempt adds Bundles, and it has ended. So
        // without an open one there is nothing to wait for the lock for.
        match self.store.bundles().list_by_work_id(&work.id).await {
            Ok(bundles) if !bundles.iter().any(is_open) => {
                return Ok((None, Settled::All, made_by_attempt(bundles)));
            }
            Ok(_) => {}
            Err(e) => return Ok((None, unreadable(&work.id, &e), None)),
        }
        let git = self.git_lock.lock().await;
        let read = async {
            let current = self.store.works().get(&work.id).await?;
            Ok::<_, StoreError>((current, self.store.bundles().list_by_work_id(&work.id).await?))
        };
        let (current, bundles) = match read.await {
            Ok(read) => read,
            Err(e) => return Ok((None, unreadable(&work.id, &e), None)),
        };
        if current.updated_at != work.updated_at {
            return Err(TransitionError::Stale {
                expected: work.updated_at,
                actual: current.updated_at,
            });
        }
        let mut settled = Settled::All;
        for bundle in bundles.iter().filter(|b| is_open(b)) {
            let bundle = bundle.clone();
            match self
                .settle_bundle(&current, bundle, &failure.reason, Some(&failure.cause))
                .await
            {
                Settled::All => {}
                other => settled = other,
            }
        }
        Ok((Some(git), settled, made_by_attempt(bundles)))
    }

    /// Settle one open Bundle. The caller holds the git lock. `cause` is why its
    /// attempt fails, when that is what settles it.
    async fn settle_bundle(&self, work: &Work, bundle: Bundle, detail: &str, cause: Option<&FailureCause>) -> Settled {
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
        self.supersede(bundle, detail, cause).await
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
        self.supersede(bundle, &reason, None).await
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

    async fn supersede(&self, mut bundle: Bundle, detail: &str, cause: Option<&FailureCause>) -> Settled {
        bundle.failure_cause = cause.cloned();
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

    /// `false` when the stall is not saved. A Plan that is not live needs none.
    pub(super) async fn stall_plan(&self, plan_id: &PlanId, reason: String) -> bool {
        let stalled = match self.store.plans().get(plan_id).await {
            Ok(plan) if !plan.status.is_live() => Ok(()),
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
        self.settle_bundle(&work, bundle, &detail, None).await;
    }

    /// Finish what a crash left between the end of a Bundle and the write of its
    /// Work. At the start of the daemon and in the Director's sweep. A second run
    /// finds nothing to do, and one that comes late changes nothing.
    #[instrument(name = "daemon.repair_ended_attempt", level = "debug", skip_all, fields(work_id = %work_id))]
    pub(crate) async fn repair_ended_attempt(self: &Arc<Self>, work_id: &WorkId) {
        // Read before the records: a task that is gone has written its Work.
        let live = self.live_bundles();
        let read = async {
            // The Work first: see `finish_ended_attempt`.
            let work = self.store.works().get(work_id).await?;
            Ok::<_, StoreError>((work, self.store.bundles().list_by_work_id(work_id).await?))
        };
        let (mut work, bundles) = match read.await {
            Ok(read) => read,
            Err(e) => {
                warn!(error = %e, "a Work whose attempt may have ended could not be read; the next sweep tries again");
                return;
            }
        };
        // The Implementer saved a question for the operator, and could not end its attempt.
        if work.status == WorkStatus::InProgress
            && !self.has_live_implementer(work_id)
            && let Some(question) = work.open_question()
        {
            warn!(work_id = %work_id, "ending an attempt that waits for the operator");
            return self
                .fail_attempt(&mut work, Failure::new(FailureCause::AskedForHelp, question))
                .await;
        }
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
        if !bundle.status.is_terminal() {
            return;
        }
        match work.status {
            WorkStatus::InReview => {}
            // The Implementer was stopped after it had saved its Bundle. Any other
            // attempt without an Implementer is left to the Director's sweep.
            WorkStatus::InProgress if is_current_attempt(&work, &bundle) => {
                if let Some(saved) = Failure::saved_with(&bundle) {
                    warn!(bundle_id = %bundle.id, cause = %saved.cause, "repairing a Work whose attempt was ended");
                    self.fail_attempt(&mut work, saved).await;
                }
                return;
            }
            _ => return,
        }
        warn!(bundle_id = %bundle.id, bundle_status = %bundle.status, "repairing a Work in review whose Bundle has ended");
        if bundle.status == BundleStatus::Merged {
            return self.finish_merged_work(&mut work).await;
        }
        let evidence = async {
            let reviews = read_again(|| async { self.store.reviews().list_by_bundle(&bundle.id).await }).await?;
            let runs = read_again(|| async { self.store.check_runs().list_by_bundle(&bundle.id).await }).await?;
            Ok::<_, StoreError>((reviews, runs))
        };
        match evidence.await {
            Ok((reviews, runs)) => {
                let failure = Failure::from_records(&bundle, &reviews, &runs);
                self.fail_attempt(&mut work, failure).await;
            }
            // The entry of the attempt is written once, and what comes next is
            // decided by it.
            Err(e) => {
                let reason = format!(
                    "the review or the check runs of Bundle {} of Work {} cannot be read, so it is not known why the \
                     attempt failed. The Work stays in review, and reviving the Plan reads them again: {e}",
                    bundle.id, work.id
                );
                self.stall_plan(&work.parent_id, reason).await;
            }
        }
    }

    /// `true` also when it cannot be told.
    fn has_live_implementer(&self, work_id: &WorkId) -> bool {
        self.implementer_work_ids
            .read()
            .map_or(true, |ids| ids.contains_key(work_id))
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

/// Read evidence that a decision rests on. A database that is busy for a moment
/// must not look like one that is broken.
pub(super) async fn read_again<T, F>(read: impl Fn() -> F) -> Result<T, StoreError>
where
    F: Future<Output = Result<T, StoreError>>,
{
    for wait in EVIDENCE_WAITS {
        match read().await {
            Ok(read) => return Ok(read),
            Err(e) => warn!(error = %e, "evidence could not be read; again"),
        }
        tokio::time::sleep(wait).await;
    }
    read().await
}

fn unreadable(work_id: &WorkId, error: &StoreError) -> Settled {
    warn!(work_id = %work_id, %error, "the records of the attempt could not be read");
    Settled::No
}

#[cfg(test)]
mod tests;
