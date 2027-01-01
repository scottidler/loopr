//! Where git has loopr's records. Git changes or deletes tracked files when it
//! switches, merges or resets, so loopr does no work in a target where one of
//! these functions finds them.
//!
//! A git command that fails is an error here, never a "no".

use std::path::Path;

use tracing::instrument;

use crate::error::WorktreeError;
use crate::ops;

/// Relative to the target, like `store::TASKSTORE_SUBPATH`.
pub(crate) const RECORDS_DIR: &str = ".loopr/taskstore";

/// A place where git has the records.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RecordsPlace {
    Index,
    /// The tree of this revision, as the caller named it.
    Revision(String),
    /// What this revision changes since its merge base with another one.
    Change(String),
}

impl RecordsPlace {
    /// What the user has to know and do. `so` is what loopr does not do because
    /// of it, such as "loopr does not start".
    pub fn explain(&self, repo_path: &Path, so: &str) -> String {
        let git = format!("git -C {}", for_a_shell(&repo_path.display().to_string()));
        let untrack = format!("    {git} rm -r --cached --force --quiet {RECORDS_DIR}\n");
        let commit = format!(
            "    {git} commit -m \"Stop tracking loopr's records\"\n\
             The commit takes everything that is staged, so look at `git status` before it.\n\
             Do not switch by hand to an older branch that still has the records: git would overwrite the files."
        );
        let could = "A rollback or a switch of branches could then lose records";
        match self {
            Self::Index => format!(
                "git tracks loopr's records in {RECORDS_DIR}/. {could}, so {so}.\n\
                 Copy {RECORDS_DIR}/ first. Then stop tracking it, which keeps the files:\n{untrack}{commit}"
            ),
            Self::Revision(rev) if rev == "HEAD" => format!(
                "The last commit still has loopr's records in {RECORDS_DIR}/, and their removal from git is not \
                 committed. {could}, so {so}.\n\
                 Copy {RECORDS_DIR}/ first. Then commit the removal, which keeps the files:\n{commit}"
            ),
            Self::Revision(branch) => format!(
                "The branch {branch} has loopr's records in {RECORDS_DIR}/. The switch to it would overwrite the \
                 files, so {so}.\n{NEW_PLAN}\n\
                 Do not switch to {branch} by hand: git would overwrite the files."
            ),
            Self::Change(branch) => format!(
                "The branch {branch} changes loopr's records in {RECORDS_DIR}/. Its merge would overwrite the \
                 files, so {so}.\n{NEW_PLAN}"
            ),
        }
    }

    /// Whether what `explain` says to do is enough for a Plan that runs already.
    pub fn can_be_untracked(&self) -> bool {
        match self {
            Self::Index => true,
            Self::Revision(rev) => rev == "HEAD",
            Self::Change(_) => false,
        }
    }
}

const NEW_PLAN: &str = "This Plan cannot go on. A new Plan from the current commit can.";

/// `text` as one word of a shell command.
fn for_a_shell(text: &str) -> String {
    let is_plain = |c: char| c.is_ascii_alphanumeric() || "/._-+:@%,".contains(c);
    if !text.is_empty() && text.chars().all(is_plain) {
        return text.to_string();
    }
    format!("'{}'", text.replace('\'', r"'\''"))
}

/// The first place that has the records: the index, then each of `revs` in
/// order. `HEAD` is skipped in a repo that has no commit yet.
#[instrument(name = "worktree.records_in_git", level = "debug", skip_all, fields(repo_path = %repo_path.display(), revs = ?revs), err)]
pub fn records_in_git(repo_path: &Path, revs: &[&str]) -> Result<Option<RecordsPlace>, WorktreeError> {
    if !ops::stdout_of(repo_path, &["ls-files", "-z", "--", RECORDS_DIR])?.is_empty() {
        return Ok(Some(RecordsPlace::Index));
    }
    for rev in revs {
        match ops::stdout_of(repo_path, &["ls-tree", "-z", rev, RECORDS_DIR]) {
            Ok(entries) if entries.is_empty() => {}
            Ok(_) => return Ok(Some(RecordsPlace::Revision(rev.to_string()))),
            Err(_) if *rev == "HEAD" && no_commit_yet(repo_path)? => {}
            Err(e) => return Err(e),
        }
    }
    Ok(None)
}

/// Whether a merge of `rev` into `branch` brings records: what `rev` changes
/// since the merge base. Its tree does not answer that. A branch from before
/// the records left git still has the files, and its merge writes none of them.
#[instrument(name = "worktree.records_in_change", level = "debug", skip_all, fields(repo_path = %repo_path.display(), branch, rev), err)]
pub fn records_in_change(repo_path: &Path, branch: &str, rev: &str) -> Result<Option<RecordsPlace>, WorktreeError> {
    // Two branches can have more than one merge base, and a merge then uses all.
    let bases = ops::stdout_of(repo_path, &["merge-base", "--all", branch, rev])?;
    for base in String::from_utf8_lossy(&bases).lines() {
        let args = ["diff-tree", "-r", "-z", "--name-only", base, rev, "--", RECORDS_DIR];
        if !ops::stdout_of(repo_path, &args)?.is_empty() {
            return Ok(Some(RecordsPlace::Change(rev.to_string())));
        }
    }
    Ok(None)
}

/// Whether `HEAD` names a branch that does not exist. A ref that git cannot
/// read is no such case: git then warns and leaves it out of its list.
fn no_commit_yet(repo_path: &Path) -> Result<bool, WorktreeError> {
    let head = ops::git_cmd(repo_path)
        .args(["symbolic-ref", "--quiet", "HEAD"])
        .output()?;
    if !head.status.success() {
        return Ok(false);
    }
    let branch = String::from_utf8_lossy(&head.stdout).trim().to_string();
    let refs = ops::git_cmd(repo_path)
        .args(["for-each-ref", "--format=%(refname)", &branch])
        .output()?;
    let listed = String::from_utf8_lossy(&refs.stdout).lines().any(|name| name == branch);
    Ok(refs.status.success() && refs.stderr.is_empty() && !listed)
}

#[cfg(test)]
mod tests;
