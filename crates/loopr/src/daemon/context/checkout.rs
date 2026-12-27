//! The checkout the Reviewer's executed checks run in.

use std::path::{Path, PathBuf};

use tokio::process::Command;
use tools::env::scrubbed;
use tracing::{error, instrument, warn};

use agents::ReviewerError;
use agents::breaks::restore_leftover;
use domain::{Audit, Bundle};

/// Returns `(checkout_path, ephemeral, guard)`:
/// - the warm implementer worktree when present (`ephemeral = false`, no
///   guard: the implementer task owns its lifetime, extended past review);
/// - an ephemeral, detached worktree recreated from the bundle head (the branch
///   for a no-op Bundle) when the warm one is missing (crash)
///   (`ephemeral = true`, the guard reaps it on drop);
/// - the target when no check is configured, so nothing is executed in it.
///
/// Only the owner of the checkout may call it (`owner.rs`), because it repairs what
/// a killed review left: an ephemeral checkout is made again, and without checks
/// a break in the warm one is undone here. With checks `run_reviewer` does that.
///
/// A Bundle checkout that cannot be recreated is
/// `ReviewerError::CheckEnvironment`: a check that runs against other code can
/// pass for the wrong reason.
#[instrument(level = "debug", skip_all, fields(bundle_id = %bundle.id, branch = %bundle.branch_name), err)]
pub(super) async fn resolve_review_checkout(
    target: &Path,
    check_commands: &[String],
    bundle: &Bundle,
) -> Result<(PathBuf, bool, Option<EphemeralCheckout>), ReviewerError> {
    let worktree_root = target.join(".loopr").join("worktrees");
    let attempt = worktree::parse_branch(&bundle.branch_name);
    let warm = attempt
        .as_ref()
        .map(|(id, seq)| worktree_root.join(format!("{id}-{seq}")));
    let warm = warm.filter(|path| path.is_dir());
    if check_commands.is_empty() {
        if let Some(warm) = warm {
            // Such a review reads commits, so it does not depend on this.
            if let Err(e) = restore_leftover(&warm).await {
                error!(worktree = %warm.display(), error = %e, "the break of a killed review is still in place");
            }
        }
        return Ok((target.to_path_buf(), false, None));
    }
    let unavailable = |detail: String| ReviewerError::CheckEnvironment {
        command: check_commands.join(", "),
        detail: format!("cannot recreate the Bundle's checkout: {detail}"),
    };
    let Some((work_id, seq)) = attempt else {
        return Err(unavailable(format!(
            "unparseable bundle branch {:?}",
            bundle.branch_name
        )));
    };
    if let Some(warm) = warm {
        return Ok((warm, false, None));
    }
    warn!(
        work_id = %work_id,
        attempt = seq,
        "reviewer checkout: warm worktree missing; recreating ephemeral from bundle branch"
    );
    let ephemeral = worktree::review_checkout(&worktree_root, &work_id, seq);
    let reference = bundle.head_commit.as_deref().unwrap_or(&bundle.branch_name);
    create_ephemeral_checkout(target, &ephemeral, reference)
        .await
        .map_err(unavailable)?;
    let guard = EphemeralCheckout {
        repo: target.to_path_buf(),
        path: ephemeral.clone(),
    };
    Ok((ephemeral, true, Some(guard)))
}

/// A checkout of the merged branch for the configured checks of `audit`. It goes away
/// with the guard.
pub(crate) async fn checkout_for_audit(target: &Path, audit: &Audit) -> Result<EphemeralCheckout, String> {
    let root = target.join(".loopr").join("worktrees");
    let path = worktree::audit_checkout(&root, &audit.id);
    create_ephemeral_checkout(target, &path, &audit.head_commit).await?;
    Ok(EphemeralCheckout {
        repo: target.to_path_buf(),
        path,
    })
}

/// Create an ephemeral, detached worktree at `path` checked out at
/// `reference`. Removes the one of a killed review and prunes stale
/// registrations first, because both block `git worktree add`.
async fn create_ephemeral_checkout(target: &Path, path: &Path, reference: &str) -> Result<(), String> {
    if path.exists() {
        warn!(path = %path.display(), "reviewer checkout: replacing the one of a killed review");
        let (repo, path) = (target.to_path_buf(), path.to_path_buf());
        tokio::task::spawn_blocking(move || worktree::remove_review_checkout(&repo, &path))
            .await
            .map_err(|e| e.to_string())?
            .map_err(|e| e.to_string())?;
    }
    let _ = scrubbed(Command::new("git"))
        .arg("-C")
        .arg(target)
        .args(["worktree", "prune"])
        .output()
        .await;
    let out = scrubbed(Command::new("git"))
        .arg("-C")
        .arg(target)
        .args(["worktree", "add", "--detach"])
        .arg(path)
        .arg(reference)
        .output()
        .await
        .map_err(|e| e.to_string())?;
    if !out.status.success() {
        return Err(String::from_utf8_lossy(&out.stderr).trim().to_string());
    }
    Ok(())
}

/// RAII guard that reaps an ephemeral review worktree on drop. Best-effort
/// synchronous removal, mirroring `Worktree::Drop`'s safety-net posture: a
/// failed cleanup logs and defers to the startup reconcile sweep. Held for the
/// duration of the review so every return path (verdict, error, panic-unwind)
/// reaps the checkout.
pub(crate) struct EphemeralCheckout {
    repo: PathBuf,
    path: PathBuf,
}

impl EphemeralCheckout {
    pub(crate) fn path(&self) -> &Path {
        &self.path
    }
}

impl Drop for EphemeralCheckout {
    fn drop(&mut self) {
        if let Err(e) = worktree::cleanup_at(&self.repo, &self.path) {
            warn!(
                path = %self.path.display(),
                error = %e,
                "ephemeral review worktree cleanup failed (reconcile will sweep)"
            );
        }
    }
}

#[cfg(test)]
mod tests;
