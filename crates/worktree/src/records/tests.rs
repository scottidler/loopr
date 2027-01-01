#![allow(clippy::unwrap_used)]

use crate::tests::repo::Repo;

use super::*;

const WORKS: &str = ".loopr/taskstore/works.jsonl";

fn untrack(repo: &Repo) {
    repo.git(&["rm", "-r", "--cached", "--force", "--quiet", RECORDS_DIR]);
}

/// The records themselves, in this place.
fn records(place: RecordsPlace) -> Option<InGit> {
    let what = GitHas::Records;
    Some(InGit { what, place })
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
        records(RecordsPlace::Index)
    );
}

#[test]
fn a_staged_removal_leaves_the_records_in_head() {
    let repo = Repo::new();
    repo.commit(WORKS, "r1\n");
    untrack(&repo);
    assert_eq!(
        records_in_git(repo.path(), &["HEAD"]).unwrap(),
        records(RecordsPlace::Revision("HEAD".into()))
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
        records(RecordsPlace::Revision("older".into()))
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
        records(RecordsPlace::Staged)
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
        records(RecordsPlace::Index)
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
        records(RecordsPlace::Revision("bundle".into()))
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
        records(RecordsPlace::Change("bundle".into()))
    );
}

#[test]
fn a_bundle_that_adds_records_is_found() {
    let repo = Repo::new();
    repo.git(&["switch", "--quiet", "--create", "bundle"]);
    repo.commit(WORKS, "r1\n");
    assert_eq!(
        records_in_change(repo.path(), "main", "bundle").unwrap(),
        records(RecordsPlace::Change("bundle".into()))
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
            records(RecordsPlace::Change(bundle.clone()))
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

/// Runs the commands of the message, as a shell does. Returns how many there are.
fn run_commands(found: &InGit, repo_path: &Path) -> usize {
    let text = found.explain(repo_path, "loopr does not start");
    let commands: Vec<&str> = text.lines().filter(|l| l.starts_with("    git ")).collect();
    for command in &commands {
        let ran = std::process::Command::new("sh").args(["-c", command]).output().unwrap();
        assert!(
            ran.status.success(),
            "{command}: {}{}",
            String::from_utf8_lossy(&ran.stdout),
            String::from_utf8_lossy(&ran.stderr)
        );
    }
    commands.len()
}

#[test]
fn the_commands_of_the_message_stop_git_from_tracking_and_keep_the_files() {
    let outer = tempfile::tempdir().unwrap();
    let repo = Repo::new();
    // A path that a shell would split.
    let path = outer.path().join("it's a repo");
    std::os::unix::fs::symlink(repo.path(), &path).unwrap();
    repo.commit(WORKS, "one\n");
    // Staged and changed again, which git refuses to untrack without `--force`.
    repo.write(WORKS, "one\ntwo\n");
    repo.git(&["add", "--force", "--", WORKS]);
    repo.write(WORKS, "one\ntwo\nthree\n");

    let found = records_in_git(&path, &["HEAD"]).unwrap();
    assert_eq!(found, records(RecordsPlace::Index));
    assert_eq!(run_commands(&found.unwrap(), &path), 2);
    assert_eq!(records_in_git(&path, &["HEAD"]).unwrap(), None);

    // The removal is staged, and the commit is missing.
    repo.git(&["reset", "--quiet", "--soft", "HEAD~1"]);
    let found = records_in_git(&path, &["HEAD"]).unwrap();
    assert_eq!(found, records(RecordsPlace::Revision("HEAD".to_string())));
    assert_eq!(run_commands(&found.unwrap(), &path), 1);
    assert_eq!(records_in_git(&path, &["HEAD"]).unwrap(), None);
    assert_eq!(repo.read(WORKS).unwrap(), "one\ntwo\nthree\n");
}

/// After the first command there would be nothing to commit, and git says so with an error.
#[test]
fn records_that_are_only_staged_need_no_commit() {
    for repo in [Repo::new(), Repo::unborn()] {
        repo.write(WORKS, "r1\n");
        repo.git(&["add", "--force", "--", WORKS]);
        let found = records_in_git(repo.path(), &["HEAD"]).unwrap();
        assert_eq!(found, records(RecordsPlace::Staged));
        assert_eq!(run_commands(&found.unwrap(), repo.path()), 1);
        assert_eq!(records_in_git(repo.path(), &["HEAD"]).unwrap(), None);
        assert_eq!(repo.read(WORKS).unwrap(), "r1\n");
    }
}

#[test]
fn only_what_can_be_untracked_names_commands() {
    for what in [
        GitHas::Records,
        GitHas::NoFolder(LOOPR_DIR),
        GitHas::NoFolder(RECORDS_DIR),
    ] {
        for (place, can_go_on) in [
            (RecordsPlace::Index, true),
            (RecordsPlace::Staged, true),
            (RecordsPlace::Revision("HEAD".to_string()), true),
            (RecordsPlace::Revision("loopr/plan-1".to_string()), false),
            (RecordsPlace::Change("loopr/plan-1".to_string()), false),
        ] {
            assert_eq!(place.can_be_untracked(), can_go_on);
            let text = InGit { what, place }.explain(Path::new("/repo"), "loopr merges nothing");
            assert!(text.contains("so loopr merges nothing."), "{text}");
            assert_eq!(text.contains("    git -C /repo "), can_go_on, "{text}");
            assert_eq!(text.contains("The branch loopr/plan-1 "), !can_go_on, "{text}");
            assert_eq!(text.contains("A new Plan can: first check out"), !can_go_on, "{text}");
        }
    }
}

// ---------- Something else in the place of the folder ----------

const FILE: &str = "100644";
const LINK: &str = "120000";
const SUBMODULE: &str = "160000";

/// Every kind of entry that is no folder, in both places.
fn no_folders() -> impl Iterator<Item = (&'static str, &'static str)> {
    let paths = |mode| [LOOPR_DIR, RECORDS_DIR].map(|path| (mode, path));
    [FILE, LINK, SUBMODULE].into_iter().flat_map(paths)
}

/// Stages an entry without a change on the disk.
fn stage(repo: &Repo, mode: &str, path: &str) {
    repo.write(".git/content", "elsewhere");
    let object = match mode {
        SUBMODULE => repo.git(&["rev-parse", "HEAD"]),
        _ => repo.git(&["hash-object", "-w", ".git/content"]),
    };
    let entry = format!("{mode},{object},{path}");
    repo.git(&["update-index", "--add", "--cacheinfo", &entry]);
}

#[test]
fn what_is_no_folder_is_found_and_its_commands_keep_the_records() {
    for (mode, path) in no_folders() {
        let repo = Repo::new();
        repo.write(WORKS, "r1\n");
        let what = GitHas::NoFolder(path);
        let is_in = |place: RecordsPlace| {
            let found = records_in_git(repo.path(), &["HEAD"]).unwrap();
            assert_eq!(found, Some(InGit { what, place }), "{mode} {path}");
            let text = found.as_ref().unwrap().explain(repo.path(), "loopr does not start");
            assert!(
                text.contains(&format!("{path} as a file, a link or a submodule")),
                "{text}"
            );
            assert!(!text.contains("loopr's records in"), "{text}");
            run_commands(&found.unwrap(), repo.path())
        };
        stage(&repo, mode, path);
        assert_eq!(is_in(RecordsPlace::Staged), 1);

        stage(&repo, mode, path);
        repo.git(&["commit", "--quiet", "-m", "no folder"]);
        repo.git(&["branch", "older"]);
        assert_eq!(is_in(RecordsPlace::Index), 2);
        assert_eq!(records_in_git(repo.path(), &["HEAD"]).unwrap(), None);
        assert_eq!(repo.read(WORKS).unwrap(), "r1\n");

        let place = RecordsPlace::Revision("older".to_string());
        assert_eq!(
            records_in_git(repo.path(), &["HEAD", "older"]).unwrap(),
            Some(InGit { what, place })
        );
    }
}

#[test]
fn a_bundle_that_brings_no_folder_is_found() {
    for (mode, path) in no_folders() {
        let repo = Repo::new();
        repo.git(&["switch", "--quiet", "--create", "bundle"]);
        stage(&repo, mode, path);
        repo.git(&["commit", "--quiet", "-m", "no folder"]);
        let (what, place) = (GitHas::NoFolder(path), RecordsPlace::Change("bundle".to_string()));
        assert_eq!(
            records_in_change(repo.path(), "main", "bundle").unwrap(),
            Some(InGit { what, place }),
            "{mode} {path}"
        );
    }
}

/// The branch that it is merged into has none of it, so nothing is left to remove there.
#[test]
fn a_bundle_that_only_removes_is_no_danger() {
    let with_a_file = |repo: &Repo| {
        stage(repo, FILE, LOOPR_DIR);
        repo.git(&["commit", "--quiet", "-m", "a file"]);
    };
    let with_records = |repo: &Repo| repo.commit(WORKS, "r1\n");
    for before in [&with_a_file as &dyn Fn(&Repo), &with_records] {
        let repo = Repo::new();
        before(&repo);
        repo.git(&["branch", "bundle"]);
        for branch in ["main", "bundle"] {
            repo.git(&["switch", "--quiet", "--force", branch]);
            repo.git(&["rm", "-r", "--cached", "--force", "--quiet", LOOPR_DIR]);
            repo.git(&["commit", "--quiet", "-m", branch]);
        }
        assert_eq!(records_in_change(repo.path(), "main", "bundle").unwrap(), None);
    }
}
