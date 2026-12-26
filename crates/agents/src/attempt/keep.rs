//! The commit that keeps the edits of an attempt that ended without a Bundle.

use std::io;
use std::path::Path;

use tracing::{debug, instrument};

use crate::changes::git::{git, output};
use crate::config::ImplementerConfig;
use crate::dispatch::{CommitContext, git_status_porcelain};
use crate::implementer::over_commit_limit;
use crate::scope;

const MESSAGE: &str = "partial: the attempt ended without a Bundle";

/// Where a worktree stands after `commit_edits` or `present`.
pub(super) struct Commit {
    pub(super) head: Option<String>,
    pub(super) left_out: Vec<String>,
    pub(super) not_kept: Option<String>,
}

/// Commit the changes in `scope_files` to the worktree's branch. The way it
/// ends is in the result: a failure must not stop the caller, which still has
/// to block the Work.
///
/// `--only` commits exactly the paths in scope, so nothing that the agent
/// staged beside them gets in.
#[instrument(level = "debug", skip_all, fields(path = %worktree.display(), scope_count = scope_files.len()))]
pub(super) async fn commit_edits(
    worktree: &Path,
    scope_files: &[String],
    config: &ImplementerConfig,
    commit_ctx: &CommitContext,
) -> Commit {
    let (in_scope, left_out, mut not_kept) = match uncommitted(worktree, scope_files).await {
        Ok((in_scope, left_out)) => (in_scope, left_out, None),
        Err(e) => (Vec::new(), Vec::new(), Some(e)),
    };
    if let Some(excess) = over_commit_limit(worktree, &in_scope, config).await {
        not_kept = Some(excess);
    } else if !in_scope.is_empty() {
        not_kept = commit(worktree, &in_scope, commit_ctx)
            .await
            .err()
            .map(|e| e.to_string());
    }
    Commit {
        head: head(worktree).await,
        left_out,
        not_kept,
    }
}

/// The same facts about an attempt that left a Bundle, without a commit.
pub(super) async fn present(worktree: &Path, scope_files: &[String]) -> Commit {
    let left_out = match uncommitted(worktree, scope_files).await {
        Ok((_, left_out)) => left_out,
        Err(e) => {
            debug!(error = %e, "attempt: uncommitted paths unknown");
            Vec::new()
        }
    };
    Commit {
        head: head(worktree).await,
        left_out,
        not_kept: None,
    }
}

/// The uncommitted paths in scope, and the others without the harness's own.
async fn uncommitted(worktree: &Path, scope_files: &[String]) -> Result<(Vec<String>, Vec<String>), String> {
    let dirty = git_status_porcelain(worktree).await.map_err(|e| e.to_string())?;
    let (in_scope, others) = scope::partition_by_scope(&dirty, scope_files);
    Ok((in_scope, scope::recorded_dropped_paths(&others)))
}

async fn commit(worktree: &Path, paths: &[String], commit_ctx: &CommitContext) -> io::Result<()> {
    // `--only` does not know a new file before it is in the index. Not `git
    // add`, which refuses a path that was already removed with `git rm`.
    let listed: Vec<u8> = paths.iter().flat_map(|p| [p.as_bytes(), b"\0"].concat()).collect();
    output(
        git(worktree).args(["update-index", "--add", "--remove", "--replace", "-z", "--stdin"]),
        listed,
    )
    .await?;
    // A new file that was staged and then deleted is in neither now, and
    // `--only` would refuse all paths because of it.
    let staged = output(
        git(worktree)
            .args(["diff", "--cached", "--name-only", "--no-renames", "-z", "HEAD", "--"])
            .args(paths),
        Vec::new(),
    )
    .await?;
    let staged = String::from_utf8_lossy(&staged).into_owned();
    let staged: Vec<&str> = staged.split_terminator('\0').collect();
    if staged.is_empty() {
        return Ok(());
    }
    output(
        git(worktree)
            .args(["commit", "--only", "--quiet", "--message", MESSAGE])
            .args(commit_ctx.commit_args())
            .arg("--")
            .args(&staged),
        Vec::new(),
    )
    .await?;
    debug!(paths = staged.len(), "attempt: edits committed");
    Ok(())
}

async fn head(worktree: &Path) -> Option<String> {
    let head = output(git(worktree).args(["rev-parse", "--verify", "HEAD"]), Vec::new())
        .await
        .inspect_err(|e| tracing::warn!(error = %e, "attempt: HEAD unknown"))
        .ok()?;
    Some(String::from_utf8_lossy(&head).trim().to_string())
}
