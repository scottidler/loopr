//! The git steps behind `Worktree::carry`: bring a rejected attempt's diff
//! into a fresh worktree as uncommitted changes. HEAD stays on the base, so
//! every later diff against `Worktree::sha()` sees the whole of the work.

use std::path::Path;
use std::process::{Command, Output};

use tracing::{debug, warn};

use crate::error::WorktreeError;
use crate::ops::{format_stderr, git_cmd};

/// What `Worktree::carry` left in the worktree. Only `Carried` leaves changes;
/// after every other outcome the tree equals the base.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CarryOutcome {
    /// The rejected diff is in the tree, unstaged and untracked. `paths` are
    /// repo-relative and unquoted, and include deleted files.
    Carried { paths: Vec<String> },
    /// The rejected diff does not apply to the base; `paths` conflicted.
    Conflict { paths: Vec<String> },
    /// The base already holds everything the rejected diff would change.
    AlreadyOnBase,
    /// The commit the rejected work was built on is not in the base's history:
    /// a sibling's merge was undone in between, and carrying would revive it.
    BaseRolledBack,
}

impl CarryOutcome {
    pub(crate) fn name(&self) -> &'static str {
        match self {
            Self::Carried { .. } => "carried",
            Self::Conflict { .. } => "conflict",
            Self::AlreadyOnBase => "already_on_base",
            Self::BaseRolledBack => "base_rolled_back",
        }
    }

    pub(crate) fn paths(&self) -> &[String] {
        match self {
            Self::Carried { paths } | Self::Conflict { paths } => paths,
            Self::AlreadyOnBase | Self::BaseRolledBack => &[],
        }
    }
}

/// Apply the rejected diff, and put the tree back on `base` unless it was
/// carried. `WorktreeError::NotClean` is the only error that leaves the tree
/// in doubt; any other error means nothing was carried and the tree is clean.
pub(crate) fn apply(
    worktree_path: &Path,
    base: &str,
    rejected_base: &str,
    rejected_head: &str,
) -> Result<CarryOutcome, WorktreeError> {
    let result = try_apply(worktree_path, base, rejected_base, rejected_head);
    if let Ok(CarryOutcome::Carried { .. }) = result {
        return result;
    }
    if let Err(e) = &result {
        warn!(error = %e, rejected_head, "worktree: carry failed, resetting to base");
    }
    restore_base(worktree_path, base)?;
    result
}

fn try_apply(
    worktree_path: &Path,
    base: &str,
    rejected_base: &str,
    rejected_head: &str,
) -> Result<CarryOutcome, WorktreeError> {
    if !is_ancestor(worktree_path, rejected_base, base)? {
        return Ok(CarryOutcome::BaseRolledBack);
    }

    // `--ff` beats a user's `merge.ff=only`, under which a squash merge onto an
    // advanced base exits 128.
    let merge = carry_cmd(worktree_path)
        .args(["merge", "--squash", "--ff", rejected_head])
        .output()?;
    if !merge.status.success() {
        // Exit 1 also means "not something we can merge", so the unmerged
        // paths decide whether this is a conflict.
        let conflicted = diff_paths(worktree_path, &["--diff-filter=U"])?;
        if conflicted.is_empty() {
            return Err(WorktreeError::GitCommand(format_stderr(&merge)));
        }
        return Ok(CarryOutcome::Conflict { paths: conflicted });
    }

    let paths = diff_paths(worktree_path, &["--cached"])?;
    if paths.is_empty() {
        return Ok(CarryOutcome::AlreadyOnBase);
    }

    // Unstage. With the changes left staged, deleting a carried new file makes
    // the later `git commit --only` fail with "pathspec did not match".
    run(carry_cmd(worktree_path).args(["reset", "--mixed", "--quiet"]))?;
    debug!(count = paths.len(), "worktree.carry: applied");
    Ok(CarryOutcome::Carried { paths })
}

/// Reset to `base` and prove that the tree is clean. An implementer never
/// starts in a half-merged tree, so a failed reset or status is `NotClean` too.
fn restore_base(worktree_path: &Path, base: &str) -> Result<(), WorktreeError> {
    let status = run(carry_cmd(worktree_path).args(["reset", "--hard", "--quiet", base]))
        .and_then(|_| run(carry_cmd(worktree_path).args(["status", "--porcelain", "--untracked-files=all"])));
    let detail = match status {
        Ok(out) if out.stdout.is_empty() => return Ok(()),
        Ok(out) => String::from_utf8_lossy(&out.stdout).trim_end().to_string(),
        Err(e) => e.to_string(),
    };
    Err(WorktreeError::NotClean {
        path: worktree_path.to_path_buf(),
        detail,
    })
}

/// `git_cmd` with the target's hooks and rerere off: a `post-merge` hook runs
/// on a squash merge, and a conflict writes a rerere record into the target.
fn carry_cmd(worktree_path: &Path) -> Command {
    let mut cmd = git_cmd(worktree_path);
    cmd.args(["-c", "core.hooksPath=/dev/null", "-c", "rerere.enabled=false"]);
    cmd
}

fn run(cmd: &mut Command) -> Result<Output, WorktreeError> {
    let output = cmd.output()?;
    if !output.status.success() {
        return Err(WorktreeError::GitCommand(format_stderr(&output)));
    }
    Ok(output)
}

fn is_ancestor(worktree_path: &Path, ancestor: &str, descendant: &str) -> Result<bool, WorktreeError> {
    let output = carry_cmd(worktree_path)
        .args(["merge-base", "--is-ancestor", ancestor, descendant])
        .output()?;
    match output.status.code() {
        Some(0) => Ok(true),
        Some(1) => Ok(false),
        _ => Err(WorktreeError::GitCommand(format_stderr(&output))),
    }
}

fn diff_paths(worktree_path: &Path, selection: &[&str]) -> Result<Vec<String>, WorktreeError> {
    let output = run(carry_cmd(worktree_path)
        .args(["diff", "--name-only", "--no-renames", "-z"])
        .args(selection))?;
    let text = String::from_utf8(output.stdout)
        .map_err(|e| WorktreeError::GitCommand(format!("git diff: path not valid UTF-8: {e}")))?;
    let mut paths: Vec<String> = text.split_terminator('\0').map(str::to_string).collect();
    paths.dedup();
    Ok(paths)
}
