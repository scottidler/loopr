//! Small git helpers the daemon invokes directly (not via `tools`).
//!
//! These are infrastructure-level git subprocess wrappers, not agent-callable
//! capabilities. Kept out of `worktree` because they operate on the target
//! repo's main working tree rather than a sibling worktree.

use std::path::Path;

use tokio::process::Command;
use tools::env::scrubbed;

use domain::{PlanId, own_plan_branch};

/// What a repo has checked out.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CheckedOut {
    /// `None` when `HEAD` is not on a branch.
    pub branch: Option<String>,
    pub commit: String,
}

/// Read what `target` has checked out. The commit is read from the branch and
/// not from `HEAD`: the integrator can check out another branch in between.
pub async fn checked_out(target: &Path) -> Result<CheckedOut, std::io::Error> {
    let head = scrubbed(Command::new("git"))
        .arg("-C")
        .arg(target)
        .args(["symbolic-ref", "--quiet", "--short", "HEAD"])
        .output()
        .await?;
    // Exit 1 is a `HEAD` without a branch. Any other failure shows below.
    let branch = head
        .status
        .success()
        .then(|| String::from_utf8_lossy(&head.stdout).trim().to_string());
    let rev = match &branch {
        Some(branch) => format!("refs/heads/{branch}"),
        None => "HEAD".to_string(),
    };
    let commit = scrubbed(Command::new("git"))
        .arg("-C")
        .arg(target)
        .args(["rev-parse", "--verify", &format!("{rev}^{{commit}}")])
        .output()
        .await?;
    if !commit.status.success() {
        return Err(std::io::Error::other(format!(
            "git rev-parse {rev} failed: {}",
            String::from_utf8_lossy(&commit.stderr).trim()
        )));
    }
    let commit = String::from_utf8_lossy(&commit.stdout).trim().to_string();
    Ok(CheckedOut { branch, commit })
}

/// Create `loopr/plan-<plan-id>` at `base` if it does not already exist, and
/// return its name. Idempotent: a second call with the same `plan_id` changes
/// nothing.
///
/// Called from `handle_plan_create` BEFORE persisting the Plan + Works so
/// that a git failure does not leave orphan records in the taskstore. `base` is
/// the deterministic base SHA the Integrator's "same bundles + same base = same
/// Tick SHA" contract requires.
///
/// Uses `git -C <target>` per-argument (no shell), so user-controlled
/// content in `plan_id` is constrained by the `PlanId` type (5-char base36
/// suffix with a `pl-` prefix; no shell metacharacters possible).
pub async fn ensure_integration_branch(target: &Path, plan_id: &PlanId, base: &str) -> Result<String, std::io::Error> {
    let branch = own_plan_branch(plan_id);

    // Existence check: `git rev-parse --verify <branch>` exits 0 if the
    // branch exists, non-zero otherwise. No error on non-existence.
    let verify = scrubbed(Command::new("git"))
        .arg("-C")
        .arg(target)
        .args(["rev-parse", "--verify", "--quiet", &branch])
        .output()
        .await?;
    if verify.status.success() {
        return Ok(branch);
    }

    // No checkout; the branch ref is sufficient for the Integrator to check out
    // later.
    let create = scrubbed(Command::new("git"))
        .arg("-C")
        .arg(target)
        .args(["branch", &branch, base])
        .output()
        .await?;
    if !create.status.success() {
        return Err(std::io::Error::other(format!(
            "git branch {branch} failed: {}",
            String::from_utf8_lossy(&create.stderr).trim()
        )));
    }
    Ok(branch)
}

/// Best-effort delete of `loopr/plan-<plan-id>`. Called when a Plan persist
/// FAILS after `ensure_integration_branch` already created the branch, so a
/// failed `plan.create` does not leave an orphan `loopr/plan-<id>` ref
/// behind. `git branch -D` is used (the branch is unmerged at this point).
/// Failures are logged at `warn!` and swallowed — cleanup must never mask
/// the original persist error.
pub async fn delete_integration_branch(target: &Path, plan_id: &PlanId) {
    let branch = own_plan_branch(plan_id);
    match scrubbed(Command::new("git"))
        .arg("-C")
        .arg(target)
        .args(["branch", "-D", &branch])
        .output()
        .await
    {
        Ok(out) if out.status.success() => {
            tracing::debug!(%branch, "cleaned up orphan integration branch after failed plan persist");
        }
        Ok(out) => {
            tracing::warn!(
                %branch,
                stderr = %String::from_utf8_lossy(&out.stderr).trim(),
                "failed to delete orphan integration branch"
            );
        }
        Err(e) => {
            tracing::warn!(%branch, error = %e, "failed to spawn git branch -D for orphan cleanup");
        }
    }
}

#[cfg(test)]
mod tests;
