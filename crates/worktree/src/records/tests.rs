#![allow(clippy::unwrap_used)]

use crate::tests::repo::Repo;

use super::*;

const WORKS: &str = ".loopr/taskstore/works.jsonl";

fn untrack(repo: &Repo) {
    repo.git(&["rm", "-r", "--cached", "--force", "--quiet", RECORDS_DIR]);
}

#[test]
fn records_that_git_does_not_track_are_in_no_place() {
    let repo = Repo::new();
    repo.write(WORKS, "r1\n");
    // Neighbours with a name that begins the same.
    repo.commit(".loopr/taskstore-notes.md", "n\n");
    assert_eq!(records_in_git(repo.path(), &["HEAD"]).unwrap(), None);
}

#[test]
fn the_index_is_the_first_place() {
    let repo = Repo::new();
    repo.commit(WORKS, "r1\n");
    assert_eq!(
        records_in_git(repo.path(), &["HEAD"]).unwrap(),
        Some(RecordsPlace::Index)
    );
}

#[test]
fn a_staged_removal_leaves_the_records_in_head() {
    let repo = Repo::new();
    repo.commit(WORKS, "r1\n");
    untrack(&repo);
    assert_eq!(
        records_in_git(repo.path(), &["HEAD"]).unwrap(),
        Some(RecordsPlace::Revision("HEAD".into()))
    );
}

#[test]
fn an_older_branch_is_found_by_its_name() {
    let repo = Repo::new();
    repo.commit(WORKS, "r1\n");
    repo.git(&["branch", "older"]);
    untrack(&repo);
    repo.git(&["commit", "--quiet", "-m", "untrack"]);
    assert_eq!(records_in_git(repo.path(), &["HEAD"]).unwrap(), None);
    assert_eq!(
        records_in_git(repo.path(), &["HEAD", "older"]).unwrap(),
        Some(RecordsPlace::Revision("older".into()))
    );
}

#[test]
fn a_repo_without_a_commit_has_no_head_to_look_in() {
    let repo = Repo::unborn();
    assert_eq!(records_in_git(repo.path(), &["HEAD"]).unwrap(), None);
    repo.write(WORKS, "r1\n");
    repo.git(&["add", "--force", WORKS]);
    assert_eq!(
        records_in_git(repo.path(), &["HEAD"]).unwrap(),
        Some(RecordsPlace::Index)
    );
}

#[test]
fn a_git_command_that_fails_is_an_error() {
    let repo = Repo::new();
    assert!(records_in_git(repo.path(), &["no-such-branch"]).is_err());
    repo.write(".git/index", "garbage");
    assert!(records_in_git(repo.path(), &[]).is_err());
    let no_repo = tempfile::tempdir().unwrap();
    assert!(records_in_git(no_repo.path(), &["HEAD"]).is_err());
}

/// Not the same as a branch without a commit.
#[test]
fn a_head_that_git_cannot_read_is_an_error() {
    for broken in ["garbage\n".to_string(), "0".repeat(40) + "\n"] {
        let repo = Repo::new();
        repo.write(".git/refs/heads/main", &broken);
        assert!(records_in_git(repo.path(), &["HEAD"]).is_err(), "{broken:?}");
    }
}

#[test]
fn a_linked_worktree_is_searched_too() {
    let repo = Repo::new();
    repo.commit(WORKS, "r1\n");
    let linked = repo.linked_worktree();
    assert_eq!(
        records_in_git(linked.path(), &["HEAD"]).unwrap(),
        Some(RecordsPlace::Index)
    );
}

/// `bundle` begins while git still has the records, then `main` stops that.
fn bundle_from_before_the_untracking() -> Repo {
    let repo = Repo::new();
    repo.commit(WORKS, "r1\n");
    repo.git(&["switch", "--quiet", "--create", "bundle"]);
    repo.commit("code.rs", "fn f() {}\n");
    repo.git(&["switch", "--quiet", "main"]);
    untrack(&repo);
    repo.git(&["commit", "--quiet", "-m", "untrack"]);
    repo
}

#[test]
fn a_bundle_is_judged_by_its_change_and_not_by_its_tree() {
    let repo = bundle_from_before_the_untracking();
    assert_eq!(
        records_in_git(repo.path(), &["bundle"]).unwrap(),
        Some(RecordsPlace::Revision("bundle".into()))
    );
    assert_eq!(records_in_change(repo.path(), "main", "bundle").unwrap(), None);
}

#[test]
fn a_bundle_that_changes_records_is_found() {
    let repo = bundle_from_before_the_untracking();
    repo.git(&["switch", "--quiet", "--force", "bundle"]);
    repo.commit(WORKS, "r1\nr2\n");
    assert_eq!(
        records_in_change(repo.path(), "main", "bundle").unwrap(),
        Some(RecordsPlace::Change("bundle".into()))
    );
}

#[test]
fn a_bundle_that_adds_records_is_found() {
    let repo = Repo::new();
    repo.git(&["switch", "--quiet", "--create", "bundle"]);
    repo.commit(WORKS, "r1\n");
    assert_eq!(
        records_in_change(repo.path(), "main", "bundle").unwrap(),
        Some(RecordsPlace::Change("bundle".into()))
    );
}

/// `main` and `bundle` have two merge bases, and only one has the records. The
/// bundle does not differ from that one, and its merge brings them all the same.
#[test]
fn every_merge_base_counts() {
    let repo = Repo::new();
    repo.commit(WORKS, "r1\n");
    let without = repo.git(&["rev-parse", "HEAD~1^{tree}"]);
    let with = repo.git(&["rev-parse", "HEAD^{tree}"]);
    let root = repo.git(&["rev-parse", "HEAD"]);
    let commit = |tree: &str, parents: [&str; 2], text: &str| {
        let [a, b] = parents;
        repo.git(&["commit-tree", tree, "-p", a, "-p", b, "-m", text])
    };
    let first = repo.git(&["commit-tree", &without, "-p", &root, "-m", "first"]);
    let second = repo.git(&["commit-tree", &with, "-p", &root, "-m", "second"]);
    // In both orders, so that the base which git names first does not matter.
    for parents in [[first.as_str(), second.as_str()], [second.as_str(), first.as_str()]] {
        let main = commit(&without, parents, "main");
        let bundle = commit(&with, parents, "bundle");
        assert_eq!(
            records_in_change(repo.path(), &main, &bundle).unwrap(),
            Some(RecordsPlace::Change(bundle.clone()))
        );
    }
}

#[test]
fn a_bundle_without_a_merge_base_is_an_error() {
    let repo = Repo::new();
    repo.git(&["switch", "--quiet", "--orphan", "bundle"]);
    repo.git(&["commit", "--quiet", "--allow-empty", "-m", "other root"]);
    assert!(records_in_change(repo.path(), "main", "bundle").is_err());
    assert!(records_in_change(repo.path(), "main", "no-such-branch").is_err());
}
