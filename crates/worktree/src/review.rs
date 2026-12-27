//! The checkout that a review makes for itself when the worktree of the attempt
//! is gone: `<work-id>-<attempt>-review`, at a commit and without a branch. A
//! killed review leaves it behind, and `list` does not show it. The final audit runs
//! the configured checks in one of its own, `<audit-id>-review`.

use std::path::{Path, PathBuf};

use domain::{AuditId, WorkId};
use tracing::{instrument, warn};

use crate::cleanup_at;
use crate::error::WorktreeError;

const SUFFIX: &str = "-review";

/// Where the checkout for a review of this attempt goes.
pub fn review_checkout(worktree_root: &Path, work_id: &WorkId, attempt: u32) -> PathBuf {
    worktree_root.join(format!("{work_id}-{attempt}{SUFFIX}"))
}

/// Where the checkout for the configured checks of a final audit goes.
pub fn audit_checkout(worktree_root: &Path, audit_id: &AuditId) -> PathBuf {
    worktree_root.join(format!("{audit_id}{SUFFIX}"))
}

/// Remove the review checkout at `path`, also when git does not know it, because
/// the kill came while it was made. No review may be running in it.
#[instrument(name = "worktree.remove_review_checkout", level = "info", skip_all, fields(path = %path.display()), err)]
pub fn remove_review_checkout(repo_path: &Path, path: &Path) -> Result<(), WorktreeError> {
    if !is_review_checkout(path) {
        return Err(WorktreeError::NotFound(path.to_path_buf()));
    }
    cleanup_at(repo_path, path)?;
    match std::fs::remove_dir_all(path) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e.into()),
        _ => Ok(()),
    }
}

/// Remove every review checkout under `worktree_root`, and say how many. For the
/// start of the daemon, when no review runs yet.
pub fn remove_review_checkouts(repo_path: &Path, worktree_root: &Path) -> Result<usize, WorktreeError> {
    let mut removed = 0;
    for entry in std::fs::read_dir(worktree_root)? {
        let path = entry?.path();
        if is_review_checkout(&path) {
            remove_review_checkout(repo_path, &path)?;
            warn!(path = %path.display(), "removed the checkout that a killed review left");
            removed += 1;
        }
    }
    Ok(removed)
}

fn is_review_checkout(path: &Path) -> bool {
    let name = path.file_name().and_then(|name| name.to_str());
    let Some(owner) = name.and_then(|name| name.strip_suffix(SUFFIX)) else {
        return false;
    };
    let is_audit = owner
        .strip_prefix("ad-")
        .is_some_and(|id| !id.is_empty() && !id.contains('-'));
    let attempt = owner.rsplit_once('-');
    is_audit || attempt.is_some_and(|(work_id, attempt)| work_id.starts_with("wk-") && attempt.parse::<u32>().is_ok())
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use super::*;

    #[test]
    fn only_a_folder_with_the_name_of_a_review_checkout_is_removed() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join(".loopr").join("worktrees");
        let init = crate::ops::git_cmd(dir.path()).args(["init", "-q"]).status();
        assert!(init.unwrap().success());
        let ours = review_checkout(&root, &WorkId::new(), 2);
        let of_audit = audit_checkout(&root, &AuditId::new());
        for ours in [&ours, &of_audit] {
            std::fs::create_dir_all(ours.join("target")).unwrap();
        }
        let others = [
            "wk-abc12-2",
            "my-2-review",
            "wk-abc12-x-review",
            "review",
            "ad-abc12",
            "ad--review",
            "ad-abc12-2-review",
        ];
        for name in others {
            std::fs::create_dir(root.join(name)).unwrap();
            assert!(remove_review_checkout(dir.path(), &root.join(name)).is_err());
        }
        assert_eq!(remove_review_checkouts(dir.path(), &root).unwrap(), 2);
        assert!(!ours.exists() && !of_audit.exists());
        for name in others {
            assert!(root.join(name).exists(), "{name}");
        }
    }
}
