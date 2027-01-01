//! Git command wrappers. Every git invocation goes through `git_cmd(repo_path)`
//! which sets `.current_dir(repo_path)` and `.env("LC_ALL", "C")`. The
//! `LC_ALL=C` is mandatory (R2 hardening): without it, localized stderr phrases
//! defeat the checks here that take "already gone" for a success.

use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use tools::env::scrubbed;
use tracing::{debug, instrument};

use domain::WorkId;

use crate::error::WorktreeError;
use crate::parse;

pub(crate) fn git_cmd(repo_path: &Path) -> Command {
    let mut cmd = scrubbed(Command::new("git"));
    cmd.current_dir(repo_path).env("LC_ALL", "C");
    cmd
}

/// What `git <args>` prints. An exit other than 0 is an error.
pub(crate) fn stdout_of(repo_path: &Path, args: &[&str]) -> Result<Vec<u8>, WorktreeError> {
    let output = git_cmd(repo_path).args(args).output()?;
    if !output.status.success() {
        return Err(failed(args, &output));
    }
    Ok(output.stdout)
}

pub(crate) fn failed(args: &[&str], output: &Output) -> WorktreeError {
    WorktreeError::GitCommand(format!("git {}: {}", args.join(" "), format_stderr(output)))
}

/// Create the worktree and the branch of attempt `attempt` of `work_id`. A name
/// that is taken is an error like any other: the number belongs to the attempt,
/// so no other one is tried.
#[instrument(
    name = "worktree.ops.try_create",
    level = "debug",
    skip_all,
    fields(work_id = %work_id, attempt = attempt, base_sha = sha),
    err,
)]
pub(crate) fn try_create(
    repo_path: &Path,
    worktree_root: &Path,
    work_id: &WorkId,
    attempt: u32,
    sha: &str,
) -> Result<(PathBuf, String), WorktreeError> {
    let path = worktree_root.join(format!("{work_id}-{attempt}"));
    let branch = parse::attempt_branch(work_id, attempt);

    let output = git_cmd(repo_path)
        .args([
            "worktree",
            "add",
            path.to_str().ok_or_else(|| {
                WorktreeError::GitCommand(format!("worktree path not valid UTF-8: {}", path.display()))
            })?,
            "-b",
            &branch,
            sha,
        ])
        .output()?;

    if !output.status.success() {
        return Err(WorktreeError::GitCommand(format_stderr(&output)));
    }
    debug!(attempt, branch = %branch, path = %path.display(), "worktree.ops: try_create ok");
    Ok((path, branch))
}

/// Remove a worktree registered at `path`. `git worktree remove --force`
/// handles dirty worktrees; the forcefulness is deliberate because worktree
/// contents are agent-produced output, not user data.
///
/// Idempotent: a path that is not a registered worktree (or has already been
/// removed) returns `Ok(())`.
#[instrument(
    name = "worktree.ops.remove_worktree",
    level = "debug",
    skip_all,
    fields(repo_path = %repo_path.display(), worktree_path = %path.display()),
    err,
)]
pub(crate) fn remove_worktree(repo_path: &Path, path: &Path) -> Result<(), WorktreeError> {
    let output = git_cmd(repo_path)
        .args([
            "worktree",
            "remove",
            "--force",
            path.to_str().ok_or_else(|| {
                WorktreeError::GitCommand(format!("worktree path not valid UTF-8: {}", path.display()))
            })?,
        ])
        .output()?;

    if output.status.success() {
        debug!(path = %path.display(), "worktree.ops: remove_worktree ok");
        return Ok(());
    }

    let stderr = String::from_utf8_lossy(&output.stderr);
    // "not a working tree" / "is not a working tree" / "no such path" — all mean
    // the worktree is already gone. Treat as success.
    if stderr.contains("is not a working tree") || stderr.contains("not a valid path") {
        debug!(path = %path.display(), "worktree.ops: remove_worktree already gone");
        return Ok(());
    }

    Err(WorktreeError::GitCommand(format_stderr(&output)))
}

/// Delete a local branch. `git branch -D <branch>` is force-delete so a
/// branch that has unmerged commits still goes away. Idempotent on missing.
///
/// No `err` clause: severity is owned by `delete_branch`'s callers (see its
/// doc comment in `lib.rs`), not auto-logged here.
#[instrument(name = "worktree.ops.delete_branch", level = "debug", skip_all, fields(repo_path = %repo_path.display(), branch))]
pub(crate) fn delete_branch(repo_path: &Path, branch: &str) -> Result<(), WorktreeError> {
    let output = git_cmd(repo_path).args(["branch", "-D", branch]).output()?;

    if output.status.success() {
        debug!(branch, "worktree.ops: delete_branch ok");
        return Ok(());
    }

    let stderr = String::from_utf8_lossy(&output.stderr);
    if stderr.contains("not found") {
        debug!(branch, "worktree.ops: delete_branch not_found (idempotent)");
        return Ok(());
    }

    debug!(branch, stderr = %stderr.trim(), "worktree.ops: delete_branch failed (severity owned by caller)");
    Err(WorktreeError::GitCommand(format_stderr(&output)))
}

/// `git worktree prune`. Clears orphaned registrations under
/// `$GIT_DIR/worktrees/` left behind by crashed sessions. Non-fatal: on
/// failure we log a warning and return `Ok` — prune is a best-effort hygiene
/// sweep, not a correctness-critical step.
#[instrument(name = "worktree.ops.prune", level = "debug", skip_all, fields(repo_path = %repo_path.display()), err)]
pub(crate) fn prune(repo_path: &Path) -> Result<(), WorktreeError> {
    let output = git_cmd(repo_path).args(["worktree", "prune"]).output()?;

    if !output.status.success() {
        tracing::warn!(
            repo = %repo_path.display(),
            stderr = %String::from_utf8_lossy(&output.stderr),
            "git worktree prune failed (non-fatal)"
        );
    } else {
        debug!(repo_path = %repo_path.display(), "worktree.ops: prune ok");
    }
    Ok(())
}

/// Resolve `base_ref` to a 40-char SHA. D10: run in **repo** context, never
/// inside the worktree, because `HEAD` inside a worktree resolves to the
/// worktree's own branch tip rather than the caller's intended base.
#[instrument(
    name = "worktree.ops.resolve_sha",
    level = "debug",
    skip_all,
    fields(repo_path = %repo_path.display(), base_ref),
    err,
)]
pub(crate) fn resolve_sha(repo_path: &Path, base_ref: &str) -> Result<String, WorktreeError> {
    let output = git_cmd(repo_path).args(["rev-parse", base_ref]).output()?;

    if !output.status.success() {
        return Err(WorktreeError::GitCommand(format_stderr(&output)));
    }

    let sha = String::from_utf8_lossy(&output.stdout).trim().to_string();
    if sha.is_empty() {
        return Err(WorktreeError::GitCommand(format!(
            "git rev-parse {base_ref}: empty stdout"
        )));
    }
    debug!(base_ref, sha = %sha, "worktree.ops: resolve_sha ok");
    Ok(sha)
}

/// Run `git branch --show-current` inside `worktree_path`. Used by
/// `Worktree::create` as a post-create defensive check (see v4
/// manager.rs:122-132).
pub(crate) fn show_current_branch(worktree_path: &Path) -> Result<String, WorktreeError> {
    let output = git_cmd(worktree_path).args(["branch", "--show-current"]).output()?;

    if !output.status.success() {
        return Err(WorktreeError::GitCommand(format_stderr(&output)));
    }
    Ok(String::from_utf8_lossy(&output.stdout).trim().to_string())
}

/// List porcelain output of `git worktree list` executed in `repo_path`.
#[instrument(name = "worktree.ops.list_porcelain", level = "debug", skip_all, fields(repo_path = %repo_path.display()), err)]
pub(crate) fn list_porcelain(repo_path: &Path) -> Result<String, WorktreeError> {
    let output = git_cmd(repo_path).args(["worktree", "list", "--porcelain"]).output()?;

    if !output.status.success() {
        return Err(WorktreeError::GitCommand(format_stderr(&output)));
    }
    let stdout = String::from_utf8_lossy(&output.stdout).to_string();
    debug!(bytes = stdout.len(), "worktree.ops: list_porcelain ok");
    Ok(stdout)
}

pub(crate) fn format_stderr(output: &Output) -> String {
    let stderr = String::from_utf8_lossy(&output.stderr);
    let code = output
        .status
        .code()
        .map(|c| c.to_string())
        .unwrap_or_else(|| "?".into());
    format!("exit {code}: {}", stderr.trim())
}

#[cfg(test)]
mod tests;
