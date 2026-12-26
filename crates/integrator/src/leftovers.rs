//! The untracked files that a validation leaves in the target.
//!
//! The target is also the operator's checkout, so an untracked file is loopr's
//! only when it appeared while a validation of loopr ran. [`begin`] lists what is
//! there before the commands start, and [`clean`] removes what came after.
//!
//! A daemon that dies in between never gets to `clean`. For that, `begin` leaves
//! a note with the commit it validates. When the target still has that commit of
//! the Plan's branch checked out, [`recover`] moves the untracked files to
//! `.loopr/leftovers/`. It does not delete them, because the operator can have
//! added some since then.

use std::collections::HashSet;
use std::ffi::OsStr;
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::time::Duration;

use tracing::{debug, instrument, warn};

use crate::IntegrationError;
use crate::git::{current_branch, rev_parse_head, run_git};

/// The state folder of loopr. Its untracked files belong to the store.
const NOT_LOOPR: &str = ":(exclude).loopr/";

fn note(target: &Path) -> PathBuf {
    target.join(".loopr/validating")
}

/// The untracked files that git does not ignore, each on its own, or a folder
/// where everything is untracked as one entry.
async fn untracked(
    target: &Path,
    whole_folders: bool,
    git_timeout: Duration,
) -> Result<Vec<PathBuf>, IntegrationError> {
    let mut args = vec!["ls-files", "--others", "--exclude-standard", "-z"];
    if whole_folders {
        args.extend(["--directory", "--no-empty-directory"]);
    }
    args.extend(["--", ".", NOT_LOOPR]);
    let out = run_git(target, &args, git_timeout).await?;
    if !out.status.success() {
        return Err(IntegrationError::Git(format!(
            "git ls-files --others failed: {}",
            String::from_utf8_lossy(&out.stderr)
        )));
    }
    let names = out.stdout.split(|b| *b == 0).filter(|name| !name.is_empty());
    Ok(names.map(|name| PathBuf::from(OsStr::from_bytes(name))).collect())
}

/// What was untracked before the validation began.
pub(crate) struct Before(HashSet<PathBuf>);

/// Call it with the merge checked out, right before the first command.
pub(crate) async fn begin(target: &Path, branch: &str, git_timeout: Duration) -> Result<Before, IntegrationError> {
    let before = untracked(target, false, git_timeout).await?;
    let commit = rev_parse_head(target, git_timeout).await?;
    let note = note(target);
    if let Some(folder) = note.parent() {
        std::fs::create_dir_all(folder)?;
    }
    std::fs::write(note, format!("{commit}\n{branch}\n"))?;
    Ok(Before(before.into_iter().collect()))
}

/// Remove what the validation left. Best-effort: what stays makes the next
/// integration refuse the target.
#[instrument(name = "integrator.leftovers.clean", level = "debug", skip_all)]
pub(crate) async fn clean(target: &Path, before: &Before, git_timeout: Duration) {
    let after = match untracked(target, false, git_timeout).await {
        Ok(after) => after,
        Err(e) => {
            warn!(error = %e, "what the validation left cannot be listed; it stays");
            return;
        }
    };
    for file in after.iter().filter(|file| !before.0.contains(*file)) {
        remove(target, file);
    }
    forget(target);
}

/// Remove one file, and the folders that it leaves empty.
fn remove(target: &Path, file: &Path) {
    // Git lists a repository inside the target as a folder. It stays.
    if let Err(e) = std::fs::remove_file(target.join(file)) {
        warn!(file = %file.display(), error = %e, "a file that the validation left could not be removed");
        return;
    }
    let folders = file.ancestors().skip(1).filter(|folder| !folder.as_os_str().is_empty());
    for folder in folders {
        // Fails on one that is not empty.
        if std::fs::remove_dir(target.join(folder)).is_err() {
            break;
        }
    }
}

fn forget(target: &Path) {
    if let Err(e) = std::fs::remove_file(note(target)) {
        debug!(error = %e, "no note of a validation to remove");
    }
}

/// Move what a validation left that was cut off. Without the note of one, or with
/// something else checked out, nothing changes.
#[instrument(name = "integrator.leftovers.recover", level = "debug", skip_all, err)]
pub(crate) async fn recover(target: &Path, branch: &str, git_timeout: Duration) -> Result<(), IntegrationError> {
    let Ok(noted) = std::fs::read_to_string(note(target)) else {
        return Ok(());
    };
    let commit = rev_parse_head(target, git_timeout).await?;
    if current_branch(target, git_timeout).await? != branch || noted != format!("{commit}\n{branch}\n") {
        return Ok(());
    }
    let left = untracked(target, true, git_timeout).await?;
    if !left.is_empty() {
        let folder = target.join(".loopr/leftovers").join(format!(
            "{}-{}",
            domain::now_millis(),
            &commit[..12.min(commit.len())]
        ));
        for entry in &left {
            let to = folder.join(entry);
            if let Some(parent) = to.parent() {
                std::fs::create_dir_all(parent)?;
            }
            std::fs::rename(target.join(entry), to)?;
        }
        warn!(
            entries = left.len(),
            moved_to = %folder.display(),
            "a validation was cut off; the untracked files of the target were moved"
        );
    }
    forget(target);
    Ok(())
}

#[cfg(test)]
mod tests;
