//! Where git has loopr's records, or something else in the place of their folder.
//! Git changes or deletes files when it switches, merges or resets, so loopr does
//! no work in a target where one of these functions finds either.
//!
//! A git command that fails is an error here, never a "no".

use std::path::Path;

use tracing::instrument;

use crate::error::WorktreeError;
use crate::ops;

/// Relative to the target, like `store::TASKSTORE_SUBPATH`.
pub(crate) const RECORDS_DIR: &str = ".loopr/taskstore";
/// The folder of `RECORDS_DIR`.
const LOOPR_DIR: &str = ".loopr";

/// What git has that endangers the records, and where.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InGit {
    pub what: GitHas,
    pub place: RecordsPlace,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GitHas {
    Records,
    /// This path as a file, a link or a submodule. To write it, git deletes the
    /// folder that is there, with the ignored records in it.
    NoFolder(&'static str),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RecordsPlace {
    /// The index and the last commit.
    Index,
    /// The index alone: staged, and never committed.
    Staged,
    /// The tree of this revision, as the caller named it.
    Revision(String),
    /// What this revision changes since its merge base with another one.
    Change(String),
}

impl InGit {
    /// What the user has to know and do. `so` is what loopr does not do because
    /// of it, such as "loopr does not start".
    pub fn explain(&self, repo_path: &Path, so: &str) -> String {
        let git = format!("git -C {}", for_a_shell(&repo_path.display().to_string()));
        let (path, has, it, loss) = match self.what {
            GitHas::Records => (
                RECORDS_DIR,
                format!("loopr's records in {RECORDS_DIR}/"),
                "the records",
                "overwrite",
            ),
            GitHas::NoFolder(path) => (
                path,
                format!(
                    "{path} as a file, a link or a submodule, and loopr keeps its records in the folder {RECORDS_DIR}/"
                ),
                path,
                "delete",
            ),
        };
        let could = format!("A rollback or a switch of branches could then lose records, so {so}.");
        let copy = format!("Copy {RECORDS_DIR}/ first.");
        let untrack = format!("    {git} rm -r --cached --force --quiet {path}");
        let commit = format!(
            "    {git} commit -m \"Stop tracking loopr's records\"\n\
             The commit takes everything that is staged, so look at `git status` before it."
        );
        let older =
            format!("Do not switch by hand to an older branch that still has {it}: git would {loss} the files.");
        // The commands leave the disk alone.
        let on_disk = match self.what {
            GitHas::Records => String::new(),
            GitHas::NoFolder(path) => {
                format!("\nIf {path} is no folder on the disk either, take it away too: loopr makes one there.")
            }
        };
        match &self.place {
            RecordsPlace::Index => format!(
                "git tracks {has}. {could}\n\
                 {copy} Then stop tracking it, which keeps the files:\n{untrack}\n{commit}\n{older}{on_disk}"
            ),
            RecordsPlace::Staged => format!(
                "git tracks {has}. It is staged, and the last commit does not have it. {could}\n\
                 {copy} Then take it out of the index, which keeps the files. Nothing has to be committed:\n\
                 {untrack}\n{older}{on_disk}"
            ),
            RecordsPlace::Revision(rev) if rev == "HEAD" => format!(
                "The last commit still has {has}. The removal from git is not committed. {could}\n\
                 {copy} Then commit the removal, which keeps the files:\n{commit}\n{older}{on_disk}"
            ),
            RecordsPlace::Revision(branch) => format!(
                "The branch {branch} has {has}. The switch to it would {loss} the files, so {so}.\n{NEW_PLAN}\n\
                 Do not switch to {branch} by hand: git would {loss} the files."
            ),
            RecordsPlace::Change(branch) => {
                let changes = match self.what {
                    GitHas::Records => "changes",
                    GitHas::NoFolder(_) => "brings",
                };
                format!("The branch {branch} {changes} {has}. Its merge would {loss} the files, so {so}.\n{NEW_PLAN}")
            }
        }
    }
}

impl RecordsPlace {
    /// Whether what `explain` says to do is enough for a Plan that runs already.
    pub fn can_be_untracked(&self) -> bool {
        match self {
            Self::Index | Self::Staged => true,
            Self::Revision(rev) => rev == "HEAD",
            Self::Change(_) => false,
        }
    }
}

/// `loopr plan create` refuses a target that has the branch of a Plan checked
/// out, and the integrator leaves it there.
const NEW_PLAN: &str = "This Plan cannot go on. A new Plan can: first check out the branch that it shall start from. \
     That is none of loopr's own, `loopr/plan-*`, and none that has these files.";

/// `text` as one word of a shell command.
pub fn for_a_shell(text: &str) -> String {
    let is_plain = |c: char| c.is_ascii_alphanumeric() || "/._-+:@%,".contains(c);
    if !text.is_empty() && text.chars().all(is_plain) {
        return text.to_string();
    }
    format!("'{}'", text.replace('\'', r"'\''"))
}

/// The first place that has them: the index, then each of `revs` in order.
/// `HEAD` is skipped in a repo that has no commit yet.
#[instrument(name = "worktree.records_in_git", level = "debug", skip_all, fields(repo_path = %repo_path.display(), revs = ?revs), err)]
pub fn records_in_git(repo_path: &Path, revs: &[&str]) -> Result<Option<InGit>, WorktreeError> {
    let index = ops::stdout_of(repo_path, &["ls-files", "-z", "--", LOOPR_DIR])?;
    if let Some(what) = among(&index) {
        let place = match in_revision(repo_path, "HEAD")? {
            Some(_) => RecordsPlace::Index,
            None => RecordsPlace::Staged,
        };
        return Ok(Some(InGit { what, place }));
    }
    for rev in revs {
        if let Some(what) = in_revision(repo_path, rev)? {
            let place = RecordsPlace::Revision(rev.to_string());
            return Ok(Some(InGit { what, place }));
        }
    }
    Ok(None)
}

fn in_revision(repo_path: &Path, rev: &str) -> Result<Option<GitHas>, WorktreeError> {
    let args = ["ls-tree", "-r", "-z", "--name-only", rev, LOOPR_DIR];
    match ops::stdout_of(repo_path, &args) {
        Ok(paths) => Ok(among(&paths)),
        Err(_) if rev == "HEAD" && no_commit_yet(repo_path)? => Ok(None),
        Err(e) => Err(e),
    }
}

/// Whether a merge of `rev` into `branch` brings records, or something else in
/// the place of their folder: what `rev` changes since the merge base. Its tree
/// does not answer that. A branch from before the records left git still has the
/// files, and its merge writes none of them.
///
/// For a `branch` that has none itself, so a removal changes nothing there.
#[instrument(name = "worktree.records_in_change", level = "debug", skip_all, fields(repo_path = %repo_path.display(), branch, rev), err)]
pub fn records_in_change(repo_path: &Path, branch: &str, rev: &str) -> Result<Option<InGit>, WorktreeError> {
    // Two branches can have more than one merge base, and a merge then uses all.
    let bases = ops::stdout_of(repo_path, &["merge-base", "--all", branch, rev])?;
    for base in String::from_utf8_lossy(&bases).lines() {
        let args = [
            "diff-tree",
            "-r",
            "-z",
            "--diff-filter=d",
            "--name-only",
            base,
            rev,
            "--",
            LOOPR_DIR,
        ];
        if let Some(what) = among(&ops::stdout_of(repo_path, &args)?) {
            let place = RecordsPlace::Change(rev.to_string());
            return Ok(Some(InGit { what, place }));
        }
    }
    Ok(None)
}

/// `paths` are files, links and submodules, as git prints them with `-z`. So one
/// that has the name of a folder is none.
fn among(paths: &[u8]) -> Option<GitHas> {
    paths.split(|byte| *byte == 0).find_map(|path| {
        if path == LOOPR_DIR.as_bytes() {
            return Some(GitHas::NoFolder(LOOPR_DIR));
        }
        match path.strip_prefix(RECORDS_DIR.as_bytes())? {
            [] => Some(GitHas::NoFolder(RECORDS_DIR)),
            [b'/', ..] => Some(GitHas::Records),
            _ => None,
        }
    })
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
