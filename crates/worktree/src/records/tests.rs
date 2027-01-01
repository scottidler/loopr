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

#[test]
fn the_commands_of_the_message_stop_git_from_tracking_and_keep_the_files() {
    let outer = tempfile::tempdir().unwrap();
    let repo = Repo::new();
    // A path that a shell would split.
    let path = outer.path().join("it's a repo");
    std::os::unix::fs::symlink(repo.path(), &path).unwrap();
    let file = format!("{RECORDS_DIR}/works.jsonl");
    repo.commit(&file, "one\n");
    // Staged and changed again, which git refuses to untrack without `--force`.
    repo.write(&file, "one\ntwo\n");
    repo.git(&["add", "--force", "--", &file]);
    repo.write(&file, "one\ntwo\nthree\n");

    let run = |place: RecordsPlace, lines: usize| {
        let text = place.explain(&path, "loopr does not start");
        let commands: Vec<&str> = text.lines().filter(|l| l.starts_with("    git ")).collect();
        assert_eq!(commands.len(), lines, "{text}");
        for command in commands.iter().take(1) {
            let ran = std::process::Command::new("sh").args(["-c", command]).output().unwrap();
            assert!(
                ran.status.success(),
                "{command}: {}",
                String::from_utf8_lossy(&ran.stderr)
            );
        }
    };
    run(records_in_git(&path, &["HEAD"]).unwrap().unwrap(), 2);
    let staged = records_in_git(&path, &["HEAD"]).unwrap().unwrap();
    assert_eq!(staged, RecordsPlace::Revision("HEAD".to_string()));
    run(staged, 1);
    assert_eq!(records_in_git(&path, &["HEAD"]).unwrap(), None);
    assert_eq!(repo.read(&file).unwrap(), "one\ntwo\nthree\n");
}

#[test]
fn only_what_can_be_untracked_names_commands() {
    for (place, can_go_on) in [
        (RecordsPlace::Index, true),
        (RecordsPlace::Revision("HEAD".to_string()), true),
        (RecordsPlace::Revision("loopr/plan-1".to_string()), false),
        (RecordsPlace::Change("loopr/plan-1".to_string()), false),
    ] {
        let text = place.explain(Path::new("/repo"), "loopr merges nothing");
        assert!(text.contains("so loopr merges nothing."), "{text}");
        assert_eq!(place.can_be_untracked(), can_go_on);
        assert_eq!(text.contains("git -C /repo commit"), can_go_on, "{text}");
        assert_eq!(text.contains("The branch loopr/plan-1 "), !can_go_on, "{text}");
        assert_eq!(
            text.contains("A new Plan from the current commit can."),
            !can_go_on,
            "{text}"
        );
    }
}
