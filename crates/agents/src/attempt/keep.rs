//! The commit that keeps the edits of an attempt that ended without a Bundle.

use std::io;
use std::path::Path;

use tracing::{debug, instrument};

use crate::changes::git::{git, index_path, output};
use crate::config::ImplementerConfig;
use crate::dispatch::{CommitContext, git_status_porcelain};
use crate::implementer::over_commit_limit;
use crate::scope;

const MESSAGE: &str = "partial: the attempt ended without a Bundle";
const PUT_BACK_MESSAGE: &str = "partial: put the files out of scope back to the base";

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
/// staged beside them gets in. What an earlier commit holds out of scope, from
/// the agent or from a hook of the target, one more commit puts back to `base`.
#[instrument(level = "debug", skip_all, fields(path = %worktree.display(), scope_count = scope_files.len()))]
pub(super) async fn commit_edits(
    worktree: &Path,
    base: &str,
    scope_files: &[String],
    config: &ImplementerConfig,
    commit_ctx: &CommitContext,
) -> Commit {
    let (in_scope, mut left_out, mut not_kept) = match uncommitted(worktree, scope_files).await {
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
    match committed_out_of_scope(worktree, base, scope_files).await {
        Ok(paths) if paths.is_empty() => {}
        Ok(paths) => {
            if let Err(e) = put_back(worktree, base, &paths, commit_ctx).await {
                not_kept.get_or_insert(format!(
                    "files outside the Work's scope could not be put back to the base: {e}"
                ));
            }
            left_out.extend(scope::recorded_dropped_paths(&paths));
        }
        Err(e) => {
            not_kept.get_or_insert(format!("the commits could not be compared with the scope: {e}"));
        }
    }
    left_out.sort_unstable();
    left_out.dedup();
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

/// The paths out of scope that differ between `base` and HEAD. A Work without a
/// scope has none.
async fn committed_out_of_scope(worktree: &Path, base: &str, scope_files: &[String]) -> io::Result<Vec<String>> {
    if scope_files.is_empty() {
        return Ok(Vec::new());
    }
    let committed = output(
        git(worktree).args(["diff", "--name-only", "--no-renames", "-z", base, "HEAD", "--"]),
        Vec::new(),
    )
    .await?;
    let committed = String::from_utf8(committed).map_err(io::Error::other)?;
    let committed: Vec<String> = committed.split_terminator('\0').map(str::to_string).collect();
    Ok(scope::out_of_scope_paths(&committed, scope_files))
}

/// Commit `paths` as they are in `base`. An index of its own keeps the files on
/// disk and the worktree's index as they are.
async fn put_back(worktree: &Path, base: &str, paths: &[String], commit_ctx: &CommitContext) -> io::Result<()> {
    let index = index_path(worktree).await?.with_extension("loopr-scope");
    let done = commit_put_back(worktree, base, paths, commit_ctx, &index).await;
    if let Err(e) = tokio::fs::remove_file(&index).await {
        debug!(error = %e, path = %index.display(), "attempt: index of the scope commit not removed");
    }
    done
}

async fn commit_put_back(
    worktree: &Path,
    base: &str,
    paths: &[String],
    commit_ctx: &CommitContext,
    index: &Path,
) -> io::Result<()> {
    let with_index = || {
        let mut cmd = git(worktree);
        cmd.env("GIT_INDEX_FILE", index);
        cmd
    };
    output(with_index().args(["read-tree", "HEAD"]), Vec::new()).await?;
    let listed: Vec<u8> = paths.iter().flat_map(|p| [p.as_bytes(), b"\0"].concat()).collect();
    output(
        with_index()
            .args(["restore", "--staged", "--source", base])
            .args(["--pathspec-from-file=-", "--pathspec-file-nul"]),
        listed,
    )
    .await?;
    output(
        with_index()
            .args(["commit", "--quiet", "--message", PUT_BACK_MESSAGE])
            .args(commit_ctx.commit_args()),
        Vec::new(),
    )
    .await?;
    debug!(paths = paths.len(), "attempt: files out of scope put back");
    Ok(())
}

async fn head(worktree: &Path) -> Option<String> {
    let head = output(git(worktree).args(["rev-parse", "--verify", "HEAD"]), Vec::new())
        .await
        .inspect_err(|e| tracing::warn!(error = %e, "attempt: HEAD unknown"))
        .ok()?;
    Some(String::from_utf8_lossy(&head).trim().to_string())
}
