//! The checkout the Reviewer's executed checks run in.

use std::path::{Path, PathBuf};

use tokio::process::Command;
use tools::env::scrubbed;
use tracing::{instrument, warn};

use agents::ReviewerError;
use domain::Bundle;

/// Returns `(checkout_path, ephemeral, guard)`:
/// - the warm implementer worktree when present (`ephemeral = false`, no
///   guard: the implementer task owns its lifetime, extended past review);
/// - an ephemeral, detached worktree recreated from the bundle head (the branch
///   for a no-op Bundle) when the warm one is missing (crash)
///   (`ephemeral = true`, the guard reaps it on drop);
/// - the target when no check is configured, so nothing is executed in it.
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
    if check_commands.is_empty() {
        return Ok((target.to_path_buf(), false, None));
    }
    let unavailable = |detail: String| ReviewerError::CheckEnvironment {
        command: check_commands.join(", "),
        detail: format!("cannot recreate the Bundle's checkout: {detail}"),
    };
    let worktree_root = target.join(".loopr").join("worktrees");
    let Some((work_id, seq)) = worktree::parse_branch(&bundle.branch_name) else {
        return Err(unavailable(format!(
            "unparseable bundle branch {:?}",
            bundle.branch_name
        )));
    };
    let warm = worktree_root.join(format!("{work_id}-{seq}"));
    if warm.is_dir() {
        return Ok((warm, false, None));
    }
    warn!(
        work_id = %work_id,
        worktree = %warm.display(),
        "reviewer checkout: warm worktree missing; recreating ephemeral from bundle branch"
    );
    let ephemeral = worktree_root.join(format!("{work_id}-{seq}-review"));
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

/// Create an ephemeral, detached worktree at `path` checked out at
/// `reference`. Prunes stale registrations first so a crashed worktree's
/// leftover metadata doesn't block `git worktree add`.
async fn create_ephemeral_checkout(target: &Path, path: &Path, reference: &str) -> Result<(), String> {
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
pub(super) struct EphemeralCheckout {
    repo: PathBuf,
    path: PathBuf,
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
