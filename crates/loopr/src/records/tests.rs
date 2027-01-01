#![allow(clippy::unwrap_used)]

use std::path::Path;
use std::process::Command;

use store::TASKSTORE_SUBPATH;
use tempfile::TempDir;

use super::*;

fn git(repo: &Path, args: &[&str]) {
    let out = Command::new("git").arg("-C").arg(repo).args(args).output().unwrap();
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
}

/// A repo with a file in the folder where `store` keeps the records.
fn repo() -> TempDir {
    let dir = TempDir::new().unwrap();
    git(dir.path(), &["init", "-q", "-b", "main"]);
    let records = dir.path().join(TASKSTORE_SUBPATH);
    std::fs::create_dir_all(&records).unwrap();
    std::fs::write(records.join("works.jsonl"), "a record\n").unwrap();
    dir
}

/// `worktree` has the path as text of its own, because it does not know `store`.
#[test]
fn the_folder_of_the_store_is_the_one_that_is_hidden_and_looked_for() {
    let dir = repo();
    assert!(hide(dir.path()).unwrap().is_ignored);
    let file = format!("{TASKSTORE_SUBPATH}/works.jsonl");
    git(dir.path(), &["check-ignore", "--quiet", &file]);
    refuse_tracked(dir.path()).unwrap();
    git(dir.path(), &["add", "--force", &file]);
    let refused = refuse_tracked(dir.path()).unwrap_err();
    assert!(matches!(refused, LooprError::RecordsInGit { .. }), "{refused}");
    assert!(refused.to_string().contains(TASKSTORE_SUBPATH), "{refused}");
}

#[test]
fn a_negation_of_the_user_is_noticed() {
    let dir = repo();
    std::fs::write(dir.path().join(".gitignore"), "!.loopr/taskstore/\n").unwrap();
    assert!(!hide(dir.path()).unwrap().is_ignored);
}

#[test]
fn a_git_that_fails_stops_the_start() {
    let dir = repo();
    std::fs::write(dir.path().join(".git/HEAD"), "nonsense").unwrap();
    let refused = refuse_tracked(dir.path()).unwrap_err();
    assert!(matches!(refused, LooprError::DaemonStartup(_)), "{refused}");
}

#[test]
fn a_folder_without_git_is_not_refused() {
    let dir = TempDir::new().unwrap();
    refuse_tracked(dir.path()).unwrap();
}

/// What an older daemon left where there is no repo. One that lost a part is a repo.
#[test]
fn a_git_folder_without_a_repo_in_it_is_no_git() {
    let dir = TempDir::new().unwrap();
    std::fs::create_dir_all(dir.path().join(".git/info")).unwrap();
    std::fs::write(dir.path().join(".git/info/exclude"), "# loopr-managed\n").unwrap();
    assert!(!has_git(dir.path()));
    refuse_tracked(dir.path()).unwrap();

    let damaged = repo();
    std::fs::remove_file(damaged.path().join(".git/HEAD")).unwrap();
    assert!(has_git(damaged.path()));
    refuse_tracked(damaged.path()).unwrap_err();
}
