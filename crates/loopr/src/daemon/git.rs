//! Small git helpers the daemon invokes directly (not via `tools`).
//!
//! These are infrastructure-level git subprocess wrappers, not agent-callable
//! capabilities. Kept out of `worktree` because they operate on the target
//! repo's main working tree rather than a sibling worktree.

use std::path::Path;

use tokio::process::Command;
use tools::env::scrubbed;
use tools::path::Found;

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
    let commit = commit_of(target, &rev).await?;
    Ok(CheckedOut { branch, commit })
}

/// The last commit of a branch, whatever the target has checked out.
pub async fn tip_of(target: &Path, branch: &str) -> Result<String, std::io::Error> {
    commit_of(target, &format!("refs/heads/{branch}")).await
}

/// Whether the repo still has `commit`, a full hash. Without a branch, git can remove it.
pub async fn has_commit(target: &Path, commit: &str) -> Result<bool, std::io::Error> {
    let found = scrubbed(Command::new("git"))
        .arg("-C")
        .arg(target)
        .args(["cat-file", "-e", &format!("{commit}^{{commit}}")])
        .output()
        .await?;
    Ok(found.status.success())
}

/// Every file of `commit`, relative to the repository.
pub async fn files_of(target: &Path, commit: &str) -> Result<Vec<String>, std::io::Error> {
    let listed = scrubbed(Command::new("git"))
        .arg("-C")
        .arg(target)
        .args(["ls-tree", "-r", "-z", "--name-only", "--full-tree", commit])
        .output()
        .await?;
    if !listed.status.success() {
        return Err(std::io::Error::other(format!(
            "git ls-tree {commit} failed: {}",
            String::from_utf8_lossy(&listed.stderr).trim()
        )));
    }
    let files = String::from_utf8_lossy(&listed.stdout);
    Ok(files.split_terminator('\0').map(str::to_string).collect())
}

/// What `commit` has at `path`, without following a link.
pub fn found_in(target: &Path, commit: &str, path: &str) -> Result<Found, std::io::Error> {
    let listed = scrubbed(std::process::Command::new("git"))
        .arg("--literal-pathspecs")
        .arg("-C")
        .arg(target)
        .args(["ls-tree", "-z", "--full-tree", commit, "--", path])
        .output()?;
    if !listed.status.success() {
        return Err(std::io::Error::other(format!(
            "git ls-tree {commit} failed: {}",
            String::from_utf8_lossy(&listed.stderr).trim()
        )));
    }
    // "<mode> <type> <object>\t<path>"
    let listed = String::from_utf8_lossy(&listed.stdout);
    Ok(match listed.split(' ').next().unwrap_or_default() {
        "" => Found::Nothing,
        "120000" => Found::Link,
        // The second one is a submodule, whose files are not in this repo.
        "040000" | "160000" => Found::Folder,
        _ => Found::File,
    })
}

async fn commit_of(target: &Path, rev: &str) -> Result<String, std::io::Error> {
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
    Ok(String::from_utf8_lossy(&commit.stdout).trim().to_string())
}

/// What [`create_integration_branch`] found.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NewBranch {
    /// Made by this call, so the caller may delete it again.
    Created(String),
    /// It was there before. It belongs to another Plan, or to one that is gone.
    Taken,
}

/// Create `loopr/plan-<plan-id>` at `base`. An existing one is left as it is.
///
/// Called before the Plan is saved, so that a git failure does not leave orphan
/// records in the taskstore. `base` is the deterministic base SHA the
/// Integrator's "same bundles + same base = same Tick SHA" contract requires.
///
/// Uses `git -C <target>` per-argument (no shell), so user-controlled
/// content in `plan_id` is constrained by the `PlanId` type (5-char base36
/// suffix with a `pl-` prefix; no shell metacharacters possible).
pub async fn create_integration_branch(
    target: &Path,
    plan_id: &PlanId,
    base: &str,
) -> Result<NewBranch, std::io::Error> {
    let branch = own_plan_branch(plan_id);
    // No look before: git refuses an existing branch itself. No checkout; the
    // branch ref is sufficient for the Integrator to check out later.
    let create = scrubbed(Command::new("git"))
        .arg("-C")
        .arg(target)
        .args(["branch", &branch, base])
        .output()
        .await?;
    if create.status.success() {
        return Ok(NewBranch::Created(branch));
    }
    let exists = scrubbed(Command::new("git"))
        .arg("-C")
        .arg(target)
        .args(["show-ref", "--verify", "--quiet", &format!("refs/heads/{branch}")])
        .output()
        .await?;
    if exists.status.success() {
        return Ok(NewBranch::Taken);
    }
    Err(std::io::Error::other(format!(
        "git branch {branch} failed: {}",
        String::from_utf8_lossy(&create.stderr).trim()
    )))
}

/// Best-effort delete of `loopr/plan-<plan-id>`. Called when a Plan persist
/// FAILS after `create_integration_branch` made the branch, and only then: a
/// branch that was `Taken` holds the work of another Plan. So a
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
