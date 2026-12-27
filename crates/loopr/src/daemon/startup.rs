//! Daemon startup sweep.
//!
//! `reconcile` runs ONCE at daemon startup before the IPC listener accepts,
//! joining `worktree::list(...)` output with TaskStore's `Work` records. Per
//! `docs/design/2026-04-21-worktree-lifecycle.md` D6, reconcile lives here
//! (in the binary crate) rather than inside the `worktree` crate because it
//! needs `Store` + `Work`-FSM awareness that `worktree` must not have.
//!
//! # Phase 4 scope (hygiene sweep)
//!
//! Stage 7's full reconcile ("mark crash-interrupted on non-terminal Works
//! whose worktrees survived a crash") depends on `Work.failure_reason` and a
//! `mark_crash_interrupted` mutator that do not yet exist in `domain`/`store`.
//! Until those land, this pass is the narrow subset that IS buildable today:
//!
//! 1. Enumerate worktrees under `<target>/.loopr/worktrees/`.
//! 2. Parse each branch name through `worktree::parse_branch`; skip
//!    non-loopr branches (humans may have created their own worktrees that
//!    happen to live under this root).
//! 3. Look up the `Work` in TaskStore. Missing record → log orphan.
//! 4. If `Work.status.is_terminal()` → `cleanup_at` the worktree and
//!    `delete_branch` for every terminal status (`Done`, `Superseded`,
//!    `Abandoned` — Phase 19 of `docs/design/2026-07-11-verified-swarm.md`
//!    extended this off the `Done`-only gate), as belt-and-suspenders
//!    behind the live reap in `daemon::context::reap`.
//!    Before that, remove every checkout that a killed review or a killed audit
//!    made for itself.
//! 5. Otherwise: log "surviving attempt" and leave alone — the next reactor
//!    session (Stage 7) will deal with it.
//!
//! The `(non-terminal, crash-interrupted)` state mutation is explicitly a
//! Stage 7 follow-up; this file's doc calls it out so a future reader knows
//! where to wire it in.
//!
//! Single-threaded boot sequence: reconcile is called synchronously before
//! `bind_listener`, so there is no race with reactors spawning new
//! attempts concurrently.

use std::path::Path;
use std::sync::Arc;

use domain::{Bundle, BundleStatus, FailureReason, PlanStatus, Role, TargetKind, WorkStatus};
use llm::LlmClient;
use store::Store;

use crate::daemon::context::{DaemonContext, block_dependent_siblings};
use crate::daemon::runner;
use crate::error::LooprError;

/// Summary of one reconcile pass, returned so the daemon can log it and
/// tests can assert on counts.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct ReconcileReport {
    /// Worktrees whose associated Work is terminal → cleaned + (maybe) branch deleted.
    pub cleaned: usize,
    /// Worktree entries we parsed but whose Work record is not in TaskStore.
    pub orphans_logged: usize,
    /// Non-terminal survivors left alone for the next reactor session to handle.
    pub carried_forward: usize,
    /// Entries whose branch name did not match the `loopr/wk-*` shape.
    pub foreign_skipped: usize,
    /// Stage 8 wiring capstone: Bundles at `Proposed` / `Triaged` re-enqueued
    /// for the Reviewer stage.
    pub reviewers_requeued: usize,
    /// Stage 8 wiring capstone: Bundles at `Reviewed` / `Accepted` /
    /// `Integrating` re-enqueued for the Integrator stage.
    pub integrators_requeued: usize,
    /// Stage 8 wiring capstone: Bundles already terminal; noop.
    pub bundles_terminal: usize,
    /// Tier-1-cleanup: corrupt JSONL rows surfaced by `list_tolerant`
    /// during the sweep. Aggregated across the Work and Bundle passes.
    /// Drives the daemon-boot corruption gate (refuse-to-listen unless
    /// `--accept-corruption`).
    pub corruption_count: usize,
}

/// Emit one structured `error!` per corrupt JSONL row surfaced by a
/// `list_tolerant` call. Shared between the Work and Bundle sweeps so
/// the log shape is identical.
fn log_corruption(record_kind: &'static str, corruption: &[store::CorruptionEntry]) {
    for entry in corruption {
        tracing::error!(
            record_kind,
            file = %entry.file.display(),
            line = entry.line,
            error = ?entry.error,
            "corrupt record skipped during sweep"
        );
    }
}

/// Daemon-boot reconcile. Two distinct phases with the corruption gate
/// between them, so a corrupt store never has reviewers/integrators/
/// Directors spawned against it (the pre-fix order ran every sweep first
/// and only then checked the gate):
///
/// 1. **Scan phase** — `sweep_worktrees` (surfaces malformed Work rows +
///    worktree hygiene) and `scan_bundles` (surfaces malformed Bundle
///    rows, returns the parsed Bundle records). NO task spawns.
/// 2. **Corruption gate** — mirror the count onto the snapshot, then
///    refuse to proceed (return `CorruptionGate`) unless
///    `accept_corruption`.
/// 3. **Spawn phase**: `repair_ended_attempts`, `requeue_bundles` (consumes
///    the already-scanned Bundles), `block_dependents_of_given_up_works`,
///    `runner::resume_live_plans`.
///    Runs BEFORE `accept_loop` binds, so no handler races the spawns.
#[tracing::instrument(name = "daemon.reconcile", level = "info", skip_all, fields(target = %ctx.target.display()), err)]
pub async fn reconcile<L>(ctx: &Arc<DaemonContext<L>>, accept_corruption: bool) -> Result<ReconcileReport, LooprError>
where
    L: LlmClient + Send + Sync + 'static,
{
    // ---- Scan phase (no task spawns) ----
    let mut report = sweep_worktrees(&ctx.target, &ctx.store).await?;
    let bundles = scan_bundles(&ctx.store, &mut report).await;

    // Mirror reconcile's corruption_count onto the per-process snapshot so
    // the digest records the boot's corruption tally even on the
    // `--accept-corruption` path. Done in both branches below.
    if let Ok(mut snap) = ctx.snapshot.lock() {
        snap.corruption_count = u32::try_from(report.corruption_count).unwrap_or(u32::MAX);
    }

    // ---- Corruption gate: BEFORE any spawn sweep ----
    // The pre-fix code spawned reviewers/integrators/Directors in
    // `reconcile` and only gated afterward in `build_context`, so a
    // corrupt store still got a live pipeline pointed at it. Gate here,
    // between scan and spawn. See `docs/design/2026-04-25-tier1-cleanup.md`
    // "Daemon-boot policy on corruption".
    if report.corruption_count > 0 {
        if accept_corruption {
            tracing::warn!(
                count = report.corruption_count,
                "starting with corrupt records skipped (--accept-corruption)"
            );
        } else {
            return Err(LooprError::CorruptionGate {
                count: report.corruption_count,
            });
        }
    }

    // ---- Spawn phase ----
    Box::pin(repair_ended_attempts(ctx)).await;
    requeue_bundles(ctx, bundles, &mut report).await;

    block_dependents_of_given_up_works(ctx).await;

    // Last, because it starts agents. A Plan that is not listed here would stay
    // active without a runner, so a failed read ends the start.
    runner::resume_live_plans(ctx)
        .await
        .map_err(|e| LooprError::DaemonStartup(format!("the Plans could not be read: {e}")))?;

    tracing::info!(
        cleaned = report.cleaned,
        orphans = report.orphans_logged,
        carried_forward = report.carried_forward,
        foreign = report.foreign_skipped,
        reviewers_requeued = report.reviewers_requeued,
        integrators_requeued = report.integrators_requeued,
        bundles_terminal = report.bundles_terminal,
        corruption_count = report.corruption_count,
        "reconcile: pass complete"
    );
    Ok(report)
}

/// One-shot detector for a legacy pre-XDG `<target>/.loopr/runs/` dir.
///
/// Under the v5 Working Rule "no coexistence migrations", the daemon
/// does not auto-delete legacy state when the schema changes. Instead
/// it emits a single `warn!` at boot so the operator knows to clean it
/// up with `rkvr rmrf`, and then writes exclusively to XDG. A target
/// without `.loopr/runs/` returns `false` silently (fresh install or
/// already-cleaned).
///
/// Returns whether the legacy dir was present so callers (and tests)
/// can assert on the detection outcome. The warning itself is a side
/// effect and only observable by a connected tracing subscriber.
pub fn check_legacy_runs_dir(target: &Path) -> bool {
    let legacy = target.join(".loopr").join("runs");
    if legacy.is_dir() {
        tracing::warn!(
            path = %legacy.display(),
            "legacy runs dir present; no migration performed; rkvr rmrf to clean"
        );
        true
    } else {
        false
    }
}

/// Stage 7 worktree hygiene pass. Extracted from `reconcile` in Stage 8
/// so existing unit tests can exercise it without constructing a full
/// `DaemonContext`. Pure worktree/TaskStore logic; no task-spawn side
/// effects. `reconcile` calls this then `sweep_bundles`.
#[tracing::instrument(name = "daemon.sweep_worktrees", level = "debug", skip_all, fields(target = %target.display()), err)]
pub async fn sweep_worktrees(target: &Path, store: &Store) -> Result<ReconcileReport, LooprError> {
    let mut report = ReconcileReport::default();

    // Tolerant pre-pass over the Work JSONL: surface any malformed rows
    // as `corruption_count` BEFORE any SQLite-cache-backed lookup runs.
    // A JSONL-malformed Work is silently dropped by `sync()` and never
    // reaches SQLite, so the per-id `get(work_id)` path below would
    // return `Ok(None)` and the gate would otherwise stay blind. The
    // returned records are intentionally ignored: per-worktree matching
    // still uses parsed branch names below, not a flat scan.
    match store.works().list_tolerant(&[]).await {
        Ok(result) => {
            log_corruption("work", &result.corruption);
            report.corruption_count += result.corruption.len();
        }
        Err(e) => {
            tracing::warn!(error = %e, "sweep_worktrees: works().list_tolerant failed; corruption gate may be undercounted");
        }
    }

    // The next audit makes its own, so one that is left only costs space.
    match agents::proof::remove_leftovers(target) {
        Ok(0) => {}
        Ok(audits) => tracing::warn!(audits, "removed the checkouts that a killed audit left"),
        Err(e) => tracing::warn!(error = %e, "the checkouts of a killed audit could not be removed"),
    }

    let worktree_root = target.join(".loopr").join("worktrees");

    // Empty target (no worktrees yet) is the steady state for a fresh daemon
    // boot: short-circuit without touching git.
    if !worktree_root.exists() {
        tracing::debug!(
            worktree_root = %worktree_root.display(),
            "reconcile: worktree_root absent; nothing to sweep"
        );
        return Ok(report);
    }

    // The next review of the same attempt tries again.
    if let Err(e) = worktree::remove_review_checkouts(target, &worktree_root) {
        tracing::warn!(error = %e, "the checkout of a killed review could not be removed");
    }
    let infos = worktree::list(target, &worktree_root)
        .map_err(|e| LooprError::DaemonStartup(format!("worktree::list: {e}")))?;
    for info in infos {
        let Some((work_id, seq)) = worktree::parse_branch(&info.branch) else {
            tracing::warn!(
                branch = %info.branch,
                path = %info.path.display(),
                "reconcile: foreign branch under worktree_root; skipping"
            );
            report.foreign_skipped += 1;
            continue;
        };

        match store.works().get(&work_id).await {
            Ok(mut work) => {
                if work.status.is_terminal() {
                    worktree::cleanup_at(target, &info.path)
                        .map_err(|e| LooprError::DaemonStartup(format!("cleanup_at: {e}")))?;
                    // Phase 19 (verified-swarm): delete the branch for every
                    // terminal status, not only `Done`. `Superseded` and
                    // `Abandoned` Works (e.g. an IntegrationFailed Bundle
                    // that the Director eventually gave up on) leave a dead
                    // `loopr/wk-*` branch behind exactly like a merged one
                    // does; `delete_branch` is idempotent on a branch that
                    // was already removed (belt-and-suspenders for the live
                    // reap this phase adds at `context::reap`).
                    worktree::delete_branch(target, &info.branch)
                        .map_err(|e| LooprError::DaemonStartup(format!("delete_branch: {e}")))?;
                    tracing::info!(
                        work_id = %work_id,
                        seq,
                        status = %work.status,
                        path = %info.path.display(),
                        "reconcile: cleaned terminal worktree"
                    );
                    report.cleaned += 1;
                } else {
                    // A non-terminal Work with a worktree on disk at boot
                    // means a prior daemon crashed mid-flight. Record the
                    // typed `CrashInterrupted` reason (the placeholder this
                    // log line described for stages) so the carry-forward is
                    // machine-visible, not only a log entry. Idempotent: skip
                    // the write if already stamped so repeated boots don't
                    // churn `updated_at`. Best-effort — a failed write logs
                    // and still carries the worktree forward.
                    if work.failure_reason != Some(FailureReason::CrashInterrupted) {
                        let expected = work.updated_at;
                        work.failure_reason = Some(FailureReason::CrashInterrupted);
                        // Reconcile discipline (Phase 9): the daemon (Reactor
                        // role) stamps a field-only change here — status is
                        // unchanged, so the chokepoint's same-status bypass
                        // makes this a no-op transition. Declared `Override`
                        // per the reconcile-writes-through-`validate_override`
                        // rule so any future status-changing recovery write on
                        // this path validates against the override table.
                        if let Err(e) = store
                            .works()
                            .update(work.clone(), expected, Role::Reactor, TargetKind::Override)
                            .await
                        {
                            tracing::warn!(
                                work_id = %work_id,
                                error = %e,
                                "reconcile: failed to stamp CrashInterrupted; carrying forward anyway"
                            );
                        }
                    }
                    tracing::info!(
                        work_id = %work_id,
                        seq,
                        status = %work.status,
                        path = %info.path.display(),
                        "reconcile: carrying forward non-terminal worktree (failure_reason=crash-interrupted)"
                    );
                    report.carried_forward += 1;
                }
            }
            Err(store::StoreError::RecordNotFound { .. }) => {
                tracing::warn!(
                    work_id = %work_id,
                    seq,
                    path = %info.path.display(),
                    "reconcile: worktree references a Work not in TaskStore; leaving for human review"
                );
                report.orphans_logged += 1;
            }
            Err(e) => {
                return Err(LooprError::DaemonStartup(format!("store.works().get({work_id}): {e}")));
            }
        }
    }

    Ok(report)
}

/// Enumerate persisted Bundles and re-enqueue each intermediate-state
/// Bundle into the correct daemon JoinSet. Terminal statuses noop.
///
/// A re-entry from `Reviewed` or `Accepted` requires a Reactor
/// transition before the Integrator can consume the Bundle; we run it
/// in-place here (not inside `spawn_integrator_for_bundle`) because the
/// Integrator's pre-flight rejects anything that is not already at
/// `Accepted` or `Integrating`.
/// Scan phase of the Bundle sweep: tolerant-list the Bundle JSONL,
/// surface malformed rows as `corruption_count`, and return the parsed
/// records for `requeue_bundles` to act on. NO task spawns — this runs
/// before the corruption gate. An empty Vec on list failure (already
/// logged) means the spawn phase no-ops.
async fn scan_bundles(store: &Store, report: &mut ReconcileReport) -> Vec<Bundle> {
    match store.bundles().list_tolerant(&[]).await {
        Ok(result) => {
            log_corruption("bundle", &result.corruption);
            report.corruption_count += result.corruption.len();
            result.records
        }
        Err(e) => {
            tracing::warn!(error = %e, "scan_bundles: bundles().list_tolerant() failed; skipping bundle sweep");
            Vec::new()
        }
    }
}

/// Spawn phase of the Bundle sweep: re-enqueue Bundles stranded at
/// intermediate statuses for the correct next stage. Consumes the records
/// `scan_bundles` returned (so the corruption gate has already run on
/// them). Runs BEFORE `accept_loop` binds, so no handler races the spawns.
async fn requeue_bundles<L>(ctx: &Arc<DaemonContext<L>>, bundles: Vec<Bundle>, report: &mut ReconcileReport)
where
    L: LlmClient + Send + Sync + 'static,
{
    for bundle in bundles {
        match bundle.status {
            BundleStatus::Proposed | BundleStatus::Triaged => {
                let reviewer_ctx = Arc::clone(ctx);
                let mut rts = ctx.reviewer_tasks.lock().await;
                rts.spawn(reviewer_ctx.spawn_reviewer_for_bundle(bundle.clone()));
                tracing::info!(
                    bundle_id = %bundle.id,
                    status = ?bundle.status,
                    "sweep_bundles: requeued reviewer"
                );
                report.reviewers_requeued += 1;
            }
            BundleStatus::Reviewed => {
                // Director Phase 3: Reviewed bundles wait for the
                // per-Plan Director to emit `accept_bundle`. The startup
                // `runner::resume_live_plans` below starts
                // a Director for every Active Plan, so a Bundle stranded
                // at Reviewed across a daemon restart is picked up on the
                // Director's first poll. The Stage 8 inline auto-accept
                // is intentionally removed here.
                tracing::info!(
                    bundle_id = %bundle.id,
                    "sweep_bundles: Reviewed bundle awaiting Director acceptance"
                );
            }
            BundleStatus::Accepted | BundleStatus::Integrating => {
                let integrator_ctx = Arc::clone(ctx);
                let mut its = ctx.integrator_tasks.lock().await;
                its.spawn(integrator_ctx.spawn_integrator_for_bundle(bundle.clone()));
                tracing::info!(
                    bundle_id = %bundle.id,
                    status = ?bundle.status,
                    "sweep_bundles: requeued integrator"
                );
                report.integrators_requeued += 1;
            }
            BundleStatus::Merged
            | BundleStatus::Rejected
            | BundleStatus::IntegrationFailed
            | BundleStatus::Superseded => {
                report.bundles_terminal += 1;
            }
        }
    }
}

/// Finish every Work that a crash left in `InReview` or `InProgress` although the
/// Bundle of its attempt has ended. Before anything else starts, so that no task still works on it.
async fn repair_ended_attempts<L>(ctx: &Arc<DaemonContext<L>>)
where
    L: LlmClient + Send + Sync + 'static,
{
    let works = match ctx.store.works().list().await {
        Ok(works) => works,
        Err(e) => {
            tracing::warn!(error = %e, "the Works could not be read; the Director's sweep repairs those whose attempt has ended");
            return;
        }
    };
    let unwritten = |w: &&domain::Work| matches!(w.status, WorkStatus::InReview | WorkStatus::InProgress);
    for work in works.iter().filter(unwritten) {
        ctx.repair_ended_attempt(&work.id).await;
    }
}

/// Make up for what a crash left undone after a Work was given up: block its
/// dependents. `runner::resume_live_plans` starts what is left, also the audit of
/// a Plan whose Works have all ended. Best-effort: failures are logged and
/// skipped.
async fn block_dependents_of_given_up_works<L>(ctx: &Arc<DaemonContext<L>>)
where
    L: LlmClient + Send + Sync + 'static,
{
    let plans = match ctx.store.plans().list().await {
        Ok(p) => p,
        Err(e) => {
            tracing::warn!(error = %e, "block_dependents_of_given_up_works: plans().list() failed; skipping");
            return;
        }
    };
    let active_plans: Vec<_> = plans.into_iter().filter(|p| p.status == PlanStatus::Active).collect();
    tracing::debug!(
        plan_count = active_plans.len(),
        "block_dependents_of_given_up_works: scanning Active Plans"
    );
    for plan in active_plans {
        let plan_id = plan.id.clone();
        // Blocking: mark Pending Works whose deps are irrecoverably terminal.
        // Fetch siblings once for the blocking sweep.
        if let Ok(siblings) = ctx.store.works().list_by_parent_id(&plan_id).await {
            for work in &siblings {
                if let Some(terminal_dep_id) = work.any_dep_irrecoverable(&siblings) {
                    let terminal_dep = siblings.iter().find(|s| &s.id == terminal_dep_id);
                    if let Some(dep) = terminal_dep {
                        block_dependent_siblings(Arc::clone(ctx), plan_id.clone(), dep.id.clone(), dep.status).await;
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests;
