//! Keeps loopr's records out of the git repo of the target. `loopr init` and
//! each start of the daemon take the same steps, in this order:
//!
//! 1. the old taskstore setup goes, because its `pre-commit` can stop the commit
//!    that step 2 asks for
//! 2. nothing starts when git has the records
//! 3. git is told to ignore them, and asked whether it does. Not before step 2:
//!    a switch of branches overwrites ignored files without a word.
//!
//! What fails in step 1 and 3 is an error for `loopr init` and a warning for the
//! daemon. A target without git is skipped.

use std::path::Path;

use tracing::{debug, info, instrument, warn};
use worktree::{
    SetupReport, WorktreeError, ensure_loopr_excludes, records_ignored, records_in_git, remove_taskstore_setup,
};

use crate::error::LooprError;

/// What to say when git does not ignore the records. They are safe: git refuses
/// to overwrite a file that it neither tracks nor ignores.
pub(crate) const NOT_IGNORED: &str = "git does not ignore .loopr/taskstore/, loopr's records. Something wins over the \
     pattern in the exclude file, such as a `!` line in .gitignore. Do not commit that folder";

/// `.git` is a file in a linked worktree. A folder with none of what makes a repo
/// is no git: an older daemon wrote `.git/info/exclude` also where there was no
/// repo. One that has lost a part only is a repo, and git says what is wrong.
pub(crate) fn has_git(target: &Path) -> bool {
    let git = target.join(".git");
    let has_repo = || ["HEAD", "objects", "refs"].iter().any(|part| git.join(part).exists());
    git.exists() && (!git.is_dir() || has_repo())
}

pub(crate) fn take_setup_away(target: &Path) -> Result<SetupReport, LooprError> {
    if !has_git(target) {
        return Ok(SetupReport::default());
    }
    remove_taskstore_setup(target)
        .map_err(|e| LooprError::DaemonStartup(format!("the old taskstore setup could not be removed: {e}")))
}

pub(crate) fn refuse_tracked(target: &Path) -> Result<(), LooprError> {
    if !has_git(target) {
        return Ok(());
    }
    match records_in_git(target, &["HEAD"]) {
        Ok(None) => Ok(()),
        Ok(Some(found)) => Err(LooprError::RecordsInGit {
            target: target.to_path_buf(),
            found,
        }),
        Err(e) => Err(LooprError::DaemonStartup(format!(
            "it cannot be told whether git tracks loopr's records: {e}"
        ))),
    }
}

pub(crate) struct Hidden {
    /// The patterns that were missing in the exclude file.
    pub(crate) added: usize,
    /// `false` when git does not ignore the records all the same. See [`NOT_IGNORED`].
    pub(crate) is_ignored: bool,
}

pub(crate) fn hide(target: &Path) -> Result<Hidden, LooprError> {
    let hidden = || {
        Ok(Hidden {
            added: ensure_loopr_excludes(target)?,
            is_ignored: records_ignored(target)?,
        })
    };
    hidden().map_err(|e: WorktreeError| {
        LooprError::DaemonStartup(format!("git could not be told to ignore loopr's files: {e}"))
    })
}

/// Steps 1 and 2, for the start of the daemon.
#[instrument(name = "daemon.leave_git", level = "debug", skip_all, fields(target = %target.display()), err)]
pub(crate) async fn leave_git(target: &Path) -> Result<(), LooprError> {
    blocking(target, |target| {
        match take_setup_away(target) {
            Ok(report) if report.is_empty() => debug!("no old taskstore setup"),
            Ok(report) => info!("git-setup: {report}"),
            Err(e) => warn!("{e}"),
        }
        refuse_tracked(target)
    })
    .await
}

/// Step 3, for the start of the daemon.
#[instrument(name = "daemon.hide_from_git", level = "debug", skip_all, fields(target = %target.display()))]
pub(crate) async fn hide_from_git(target: &Path) {
    let is_ignored = |target: &Path| Ok(!has_git(target) || hide(target)?.is_ignored);
    match blocking(target, is_ignored).await {
        Ok(true) => debug!("git ignores the records"),
        Ok(false) => warn!("{NOT_IGNORED}"),
        Err(e) => warn!("{e}"),
    }
}

/// Git is asked in a thread of its own, so that the time limit of the start holds.
async fn blocking<T: Send + 'static>(
    target: &Path,
    work: impl FnOnce(&Path) -> Result<T, LooprError> + Send + 'static,
) -> Result<T, LooprError> {
    let (target, span) = (target.to_path_buf(), tracing::Span::current());
    tokio::task::spawn_blocking(move || span.in_scope(|| work(&target)))
        .await
        .map_err(|e| LooprError::DaemonStartup(format!("the check of the target's git repo broke off: {e}")))?
}

#[cfg(test)]
mod tests;
