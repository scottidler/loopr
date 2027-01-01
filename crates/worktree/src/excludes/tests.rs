//! Tests for `ensure_loopr_excludes` and `records_ignored`, in real git repos.

#![allow(clippy::unwrap_used)]

use crate::tests::repo::Repo;

use super::*;

fn set_up() -> tempfile::TempDir {
    let tmp = tempfile::tempdir().unwrap();
    crate::ops::stdout_of(tmp.path(), &["init", "--quiet"]).unwrap();
    // `git init` puts a text of its own there.
    std::fs::remove_file(tmp.path().join(".git/info/exclude")).unwrap();
    tmp
}

fn exclude_file(tmp: &tempfile::TempDir) -> std::path::PathBuf {
    tmp.path().join(".git").join("info").join("exclude")
}

#[test]
fn writes_marker_and_patterns_on_fresh_file() {
    let tmp = set_up();
    ensure_loopr_excludes(tmp.path()).unwrap();

    let body = std::fs::read_to_string(exclude_file(&tmp)).unwrap();
    assert!(body.contains(LOOPR_EXCLUDE_MARKER));
    for pattern in LOOPR_EXCLUDES {
        assert!(body.contains(pattern), "missing {pattern}");
    }
    // Stale pattern dropped in Phase 8; the daemon glob replaces daemon.pid.
    assert!(!body.contains(".loopr/runs/"));
    assert!(body.contains(".loopr/daemon.*"));
    assert!(body.lines().any(|line| line == ".loopr/taskstore/"), "{body}");
}

#[test]
fn appends_to_existing_file_preserving_prior_content() {
    let tmp = set_up();
    let exclude = exclude_file(&tmp);
    std::fs::write(&exclude, "# user pattern\nmy-tmp/\n").unwrap();

    ensure_loopr_excludes(tmp.path()).unwrap();

    let body = std::fs::read_to_string(&exclude).unwrap();
    assert!(body.contains("# user pattern"));
    assert!(body.contains("my-tmp/"));
    assert!(body.contains(LOOPR_EXCLUDE_MARKER));
}

#[test]
fn is_idempotent_when_all_patterns_present() {
    let tmp = set_up();
    ensure_loopr_excludes(tmp.path()).unwrap();
    let first = std::fs::read_to_string(exclude_file(&tmp)).unwrap();
    ensure_loopr_excludes(tmp.path()).unwrap();
    let second = std::fs::read_to_string(exclude_file(&tmp)).unwrap();
    assert_eq!(first, second, "second call must not change anything");
}

#[test]
fn grows_list_on_already_initialized_target() {
    // Simulate an old target initialized with a marker + a SUBSET of the
    // current patterns. A re-run must append the now-missing patterns
    // (per-pattern growth), not skip on seeing the marker.
    let tmp = set_up();
    let exclude = exclude_file(&tmp);
    std::fs::write(
        &exclude,
        format!("{LOOPR_EXCLUDE_MARKER}\n.loopr/worktrees/\n.loopr/socket\n"),
    )
    .unwrap();

    ensure_loopr_excludes(tmp.path()).unwrap();

    let body = std::fs::read_to_string(&exclude).unwrap();
    // The previously-missing records/ pattern must now be present.
    assert!(body.contains(".loopr/records/"), "list did not grow: {body}");
    assert!(body.contains(".loopr/costs.jsonl"));
    // The marker is not duplicated.
    assert_eq!(
        body.matches(LOOPR_EXCLUDE_MARKER).count(),
        1,
        "marker duplicated: {body}"
    );
    // Pre-existing patterns are not re-appended.
    assert_eq!(
        body.matches(".loopr/worktrees/").count(),
        1,
        "worktrees re-appended: {body}"
    );
}

#[test]
fn unreadable_file_propagates_error_without_clobbering() {
    // A read error other than NotFound must propagate, never silently
    // clobber. We simulate by making `exclude` a directory: `read_to_string`
    // fails with an error whose kind is NOT NotFound.
    let tmp = set_up();
    let exclude = exclude_file(&tmp);
    std::fs::create_dir_all(&exclude).unwrap();

    let err = ensure_loopr_excludes(tmp.path());
    assert!(err.is_err(), "expected propagated read error, got Ok");
    // The directory we created is still there (not clobbered into a file).
    assert!(exclude.is_dir(), "exclude path was clobbered");
}

/// What `taskstore sync` makes in a new worktree is hidden there too. A store
/// that the target keeps at the same place is not.
#[test]
fn hides_the_files_of_the_taskstore_hook_and_no_others() {
    let tmp = tempfile::tempdir().unwrap();
    let git = |args: &[&str]| {
        let out = crate::ops::git_cmd(tmp.path()).args(args).output().unwrap();
        assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
        String::from_utf8_lossy(&out.stdout).trim().to_string()
    };
    git(&["init", "-q"]);
    ensure_loopr_excludes(tmp.path()).unwrap();
    let store = tmp.path().join(".taskstore");
    std::fs::create_dir(&store).unwrap();
    for name in [".gitignore", ".version", "works.jsonl"] {
        std::fs::write(store.join(name), "").unwrap();
    }
    let status = git(&["status", "--porcelain", "--untracked-files=all"]);
    assert_eq!(status, "?? .taskstore/works.jsonl");
}

#[test]
fn the_checkouts_of_an_audit_are_hidden() {
    let tmp = set_up();
    ensure_loopr_excludes(tmp.path()).unwrap();
    let body = std::fs::read_to_string(exclude_file(&tmp)).unwrap();
    assert!(body.lines().any(|line| line == ".loopr/audits/"), "{body}");
}

#[test]
fn the_records_are_hidden_and_ignored() {
    let repo = Repo::new();
    repo.write(".loopr/taskstore/works.jsonl", "r1\n");
    assert!(!records_ignored(repo.path()).unwrap());
    ensure_loopr_excludes(repo.path()).unwrap();
    assert!(records_ignored(repo.path()).unwrap());
    assert_eq!(repo.git(&["status", "--porcelain"]), "");
}

#[test]
fn a_negation_of_the_user_wins_over_the_pattern() {
    let repo = Repo::new();
    repo.write(".gitignore", "!.loopr/taskstore/\n");
    ensure_loopr_excludes(repo.path()).unwrap();
    assert!(!records_ignored(repo.path()).unwrap());
}

#[test]
fn a_linked_worktree_gets_the_patterns_of_the_main_repo() {
    let repo = Repo::new();
    let linked = repo.linked_worktree();
    ensure_loopr_excludes(linked.path()).unwrap();
    let body = std::fs::read_to_string(repo.path().join(".git/info/exclude")).unwrap();
    assert!(body.contains(".loopr/taskstore/"), "{body}");
    assert!(records_ignored(linked.path()).unwrap());
}

/// An error, and no `.git` folder made for it.
#[test]
fn a_folder_without_git_is_an_error() {
    let tmp = tempfile::tempdir().unwrap();
    assert!(ensure_loopr_excludes(tmp.path()).is_err());
    assert!(records_ignored(tmp.path()).is_err());
    assert!(!tmp.path().join(".git").exists());
}
