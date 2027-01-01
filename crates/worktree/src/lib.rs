//! Per-attempt git worktree lifecycle. Infrastructure-only.
//!
//! Exposes the `Worktree` RAII handle, the `AttemptCleanupPolicy` enum + its
//! `WorktreeConfig` wrapper, and a set of free functions consumed by
//! `loopr::daemon::startup::reconcile`. This crate does **not** depend on
//! `store`, does not own a registry file, and does not perform the crash-
//! recovery join itself — that's the `loopr` binary's job. See
//! `docs/design/2026-04-21-worktree-lifecycle.md`.

use std::path::Path;

use tracing::{error, instrument};

use domain::{Bundle, Work, WorkId, WorkStatus};

mod carry;
mod config;
mod error;
mod excludes;
mod handle;
mod info;
mod ops;
mod parse;
mod records;
mod review;
mod setup;

pub use carry::CarryOutcome;
pub use config::{AttemptCleanupPolicy, WorktreeConfig};
pub use error::WorktreeError;
pub use excludes::{ensure_loopr_excludes, records_ignored};
pub use handle::Worktree;
pub use info::WorktreeInfo;
pub use records::{GitHas, InGit, RecordsPlace, for_a_shell, records_in_change, records_in_git};
pub use review::{audit_checkout, remove_review_checkout, remove_review_checkouts, review_checkout};
pub use setup::{KeptPart, KeptReason, RemovedPart, SetupReport, TakenAway, remove_taskstore_setup};

/// List loopr-managed worktrees visible in `repo_path`'s git registry,
/// filtered to paths under `worktree_root`. Entries for user-created
/// worktrees and the main checkout are dropped. Detached-HEAD entries are
/// also dropped (ours always carry a `loopr/wk-*` branch).
#[instrument(
    name = "worktree.list",
    level = "debug",
    skip_all,
    fields(repo_path = %repo_path.display(), worktree_root = %worktree_root.display(), count = tracing::field::Empty),
    err,
)]
pub fn list(repo_path: &Path, worktree_root: &Path) -> Result<Vec<WorktreeInfo>, WorktreeError> {
    let raw = ops::list_porcelain(repo_path)?;
    // git reports symlink-resolved paths, so a root reached through a
    // symlink would match nothing and every worktree under it would leak.
    let resolved_root = worktree_root
        .canonicalize()
        .unwrap_or_else(|_| worktree_root.to_path_buf());
    let result = parse::porcelain(&raw, &resolved_root);
    tracing::Span::current().record("count", result.len());
    Ok(result)
}

/// Parse `loopr/wk-<work-id>-<attempt>` → `(WorkId, attempt)`. Returns `None`
/// on any shape deviation (missing prefix, missing or non-numeric attempt,
/// zero). Reconcile uses this to identify which `Work` a surviving worktree
/// belongs to.
pub fn parse_branch(branch: &str) -> Option<(WorkId, u32)> {
    parse::branch(branch)
}

/// The number of the attempt that owns `branch`.
pub fn attempt_number(branch: &str) -> Option<u32> {
    parse_branch(branch).map(|(_, attempt)| attempt)
}

/// Whether `work` is on the attempt that made `bundle`, and that attempt has not
/// ended. The Reviewer and the integrator refuse every other Bundle.
pub fn is_current_attempt(work: &Work, bundle: &Bundle) -> bool {
    matches!(work.status, WorkStatus::InProgress | WorkStatus::InReview)
        && attempt_number(&bundle.branch_name) == Some(work.attempt_count)
}

/// The Bundle of the highest attempt. `updated_at` would not do, because a late
/// write moves an older Bundle up.
pub fn newest_bundle(bundles: impl IntoIterator<Item = Bundle>) -> Option<Bundle> {
    bundles
        .into_iter()
        .max_by_key(|b| (attempt_number(&b.branch_name), b.created_at))
}

/// Remove a worktree at `worktree_path` without a handle. Used by reconcile,
/// which has a `WorktreeInfo` from `list()` but no `Worktree` handle. Keeps
/// the branch alive; call [`delete_branch`] explicitly if the branch should
/// also go.
#[instrument(
    name = "worktree.cleanup_at",
    level = "info",
    skip_all,
    fields(repo_path = %repo_path.display(), worktree_path = %worktree_path.display()),
    err,
)]
pub fn cleanup_at(repo_path: &Path, worktree_path: &Path) -> Result<(), WorktreeError> {
    // Finding 12: refuse to `git worktree remove --force` a path that is not
    // under a `.loopr/worktrees/` root. `cleanup_at` takes no handle, so this
    // is the only guard between a buggy caller and force-removing a user's own
    // worktree (or any registered worktree).
    if !under_worktrees_root(worktree_path) {
        return Err(WorktreeError::NotFound(worktree_path.to_path_buf()));
    }
    ops::remove_worktree(repo_path, worktree_path)
}

/// True if `path` contains a `.loopr` component immediately followed by a
/// `worktrees` component - i.e. it sits under a `.loopr/worktrees/` root.
fn under_worktrees_root(path: &Path) -> bool {
    let comps: Vec<&str> = path.components().filter_map(|c| c.as_os_str().to_str()).collect();
    comps.windows(2).any(|w| w == [".loopr", "worktrees"])
}

/// Delete a `loopr/wk-*` branch. Called by the integrator after a Tick
/// publishes (the Bundle's commits have landed on the integration branch),
/// by `loopr`'s live post-transition reap the instant a Work lands on a
/// terminal status (Phase 19), and by reconcile for any terminal Work
/// (`Done`, `Superseded`, `Abandoned`) as belt-and-suspenders. Idempotent
/// on missing.
///
/// No `err` clause: whether a git-command failure here is worth ERROR is
/// caller-decided. The integrator and reap treat it as best-effort and log
/// their own WARN; startup's crash-recovery join treats it as fatal and
/// propagates loud. A blanket auto-ERROR here fired twice per tolerated
/// failure (this layer + `ops::delete_branch`) before the caller's own WARN
/// - the exact ERROR-hygiene defect Phase 5 fixed one layer up in `store`
/// (see `docs/design/2026-07-12-failure-paths-recovery-chain.md`).
#[instrument(name = "worktree.delete_branch", level = "info", skip_all, fields(repo_path = %repo_path.display(), branch))]
pub fn delete_branch(repo_path: &Path, branch: &str) -> Result<(), WorktreeError> {
    // Finding 12: only ever delete loopr-managed branches. A buggy caller
    // passing `main` (or any non-`loopr/` ref) is refused here rather than
    // force-deleting a real branch via `git branch -D`. Unlike the tolerated
    // git failures below, this is a caller BUG (an invariant violation), not
    // a recoverable race - it stays loud regardless of who calls it.
    if !branch.starts_with("loopr/") {
        error!(branch, "worktree::delete_branch: refused non-loopr-managed branch");
        return Err(WorktreeError::InvalidBranchName(branch.to_string()));
    }
    ops::delete_branch(repo_path, branch)
}

/// Resolve a ref (`HEAD`, a branch, a tag, a short SHA) to the full 40-char
/// SHA **in the repo's context**, not inside any worktree. This matters:
/// `HEAD` resolved inside a worktree returns that worktree's own branch
/// tip, which is exactly wrong when the Reactor wants the current
/// integration-branch tip to use as `sha` for the next attempt (D10;
/// v4 NO-OP-LOOP bug, commit `120c29b`).
#[instrument(
    name = "worktree.resolve_sha",
    level = "debug",
    skip_all,
    fields(repo_path = %repo_path.display(), base_ref),
    err,
)]
pub fn resolve_sha(repo_path: &Path, base_ref: &str) -> Result<String, WorktreeError> {
    ops::resolve_sha(repo_path, base_ref)
}

#[cfg(test)]
mod tests;
