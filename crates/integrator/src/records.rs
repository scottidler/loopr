//! Refuses an integration that could change or delete loopr's records.
//!
//! They lie in the target, and git ignores them. But a switch to a branch that
//! has them overwrites the files, and so does a merge that brings them.

use std::path::Path;
use std::time::Duration;

use tokio::time::timeout;
use tracing::instrument;
use worktree::{InGit, RecordsPlace, WorktreeError, records_in_change, records_in_git};

use crate::IntegrationError;

/// `Err(RecordsInGit)` when git has the records, or something else in the place
/// of their folder, in the index, in `HEAD`, in `branch`, or in what one of
/// `bundles` changes. The search ends after `git_timeout`, and only reads.
#[instrument(name = "integrator.records.refuse", level = "debug", skip_all, fields(branch), err)]
pub(crate) async fn refuse(
    bundles: &[domain::Bundle],
    branch: &str,
    target: &Path,
    git_timeout: Duration,
) -> Result<(), IntegrationError> {
    let changes: Vec<(String, String)> = bundles
        .iter()
        .filter_map(|b| Some((b.head_commit.clone()?, b.branch_name.clone())))
        .collect();
    let (repo, branch) = (target.to_path_buf(), branch.to_string());
    let search = tokio::task::spawn_blocking(move || search(&repo, &branch, &changes));
    let in_git = |reason: String| IntegrationError::Git(format!("looking for loopr's records in git: {reason}"));
    match timeout(git_timeout, search).await {
        Err(_) => Err(in_git(format!("timed out after {git_timeout:?}"))),
        Ok(Err(broken)) => Err(in_git(broken.to_string())),
        Ok(Ok(Err(e))) => Err(in_git(e.to_string())),
        Ok(Ok(Ok(None))) => Ok(()),
        Ok(Ok(Ok(Some(found)))) => Err(IntegrationError::RecordsInGit {
            target: target.to_path_buf(),
            found,
        }),
    }
}

/// `changes` has the commit of each Bundle and the name of its branch.
fn search(repo: &Path, branch: &str, changes: &[(String, String)]) -> Result<Option<InGit>, WorktreeError> {
    if let Some(found) = records_in_git(repo, &["HEAD", branch])? {
        return Ok(Some(found));
    }
    for (commit, name) in changes {
        if let Some(found) = records_in_change(repo, branch, commit)? {
            let place = RecordsPlace::Change(name.clone());
            return Ok(Some(InGit { place, ..found }));
        }
    }
    Ok(None)
}

#[cfg(test)]
mod tests;
