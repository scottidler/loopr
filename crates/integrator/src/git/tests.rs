//! Tests for the Phase C no-branch-override git helpers: `current_branch`
//! and `working_tree_dirty`. These back the cleanliness guard that keeps
//! the override from merging onto an operator's uncommitted work.

#![allow(clippy::unwrap_used)]

use std::path::Path;
use std::process::Command;
use std::time::Duration;

use tempfile::TempDir;

use super::{clean_fd, current_branch, working_tree_dirty};

const TIMEOUT: Duration = Duration::from_secs(30);

/// `git init -b main` with a single empty commit so HEAD resolves.
fn init_repo(path: &Path) {
    let run = |args: &[&str]| {
        let out = Command::new("git").arg("-C").arg(path).args(args).output().unwrap();
        assert!(
            out.status.success(),
            "git {args:?}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
    };
    run(&["init", "-q", "-b", "main"]);
    run(&["config", "user.email", "t@example.com"]);
    run(&["config", "user.name", "t"]);
    run(&["config", "commit.gpgsign", "false"]);
    // A developer's global ignore file (often listing `target/`) would hide
    // the untracked artifacts these tests plant from `git clean -fd`.
    run(&["config", "core.excludesFile", "/dev/null"]);
    run(&["commit", "--allow-empty", "-q", "-m", "init"]);
}

#[tokio::test]
async fn current_branch_returns_checked_out_branch() {
    let td = TempDir::new().unwrap();
    init_repo(td.path());
    assert_eq!(current_branch(td.path(), TIMEOUT).await.unwrap(), "main");
}

#[tokio::test]
async fn working_tree_dirty_is_false_when_clean() {
    let td = TempDir::new().unwrap();
    init_repo(td.path());
    assert!(
        !working_tree_dirty(td.path(), TIMEOUT).await.unwrap(),
        "clean tree must not be dirty"
    );
}

#[tokio::test]
async fn working_tree_dirty_is_true_with_untracked_file() {
    let td = TempDir::new().unwrap();
    init_repo(td.path());
    std::fs::write(td.path().join("scratch.txt"), b"uncommitted\n").unwrap();
    assert!(
        working_tree_dirty(td.path(), TIMEOUT).await.unwrap(),
        "an untracked file must register as dirty (conservative override guard)"
    );
}

#[tokio::test]
async fn working_tree_dirty_is_true_with_tracked_modification() {
    let td = TempDir::new().unwrap();
    init_repo(td.path());
    let f = td.path().join("tracked.txt");
    std::fs::write(&f, b"v1\n").unwrap();
    let run = |args: &[&str]| {
        Command::new("git")
            .arg("-C")
            .arg(td.path())
            .args(args)
            .output()
            .unwrap();
    };
    run(&["add", "tracked.txt"]);
    run(&["commit", "-q", "-m", "add tracked"]);
    std::fs::write(&f, b"v2\n").unwrap();
    assert!(
        working_tree_dirty(td.path(), TIMEOUT).await.unwrap(),
        "a modified tracked file must register as dirty"
    );
}

/// loopr's own run-local state under `.loopr/` (here an UNTRACKED
/// `.loopr/taskstore/`, the test-harness / pre-first-commit shape) must NOT
/// count as dirty — it is loopr's bookkeeping, not the operator's work.
/// Break-to-prove: against the pre-fix plain `git status --porcelain` this
/// returns `?? .loopr/` and the assertion below fails (dirty == true), which
/// is exactly what wedged the integrator in the reject->retry->accept path.
#[tokio::test]
async fn working_tree_dirty_ignores_untracked_loopr_state() {
    let td = TempDir::new().unwrap();
    init_repo(td.path());
    std::fs::create_dir_all(td.path().join(".loopr").join("taskstore")).unwrap();
    std::fs::write(td.path().join(".loopr").join("taskstore").join("plans.jsonl"), b"{}\n").unwrap();
    assert!(
        !working_tree_dirty(td.path(), TIMEOUT).await.unwrap(),
        "loopr's own untracked .loopr/ state must not register as dirty"
    );
}

/// The production shape: `.loopr/taskstore/` is committed (per vision) but
/// goes dirty between the taskstore git-hook commits. A modified TRACKED
/// taskstore file is still loopr's own state and must not trip the guard.
#[tokio::test]
async fn working_tree_dirty_ignores_modified_tracked_loopr_taskstore() {
    let td = TempDir::new().unwrap();
    init_repo(td.path());
    let run = |args: &[&str]| {
        Command::new("git")
            .arg("-C")
            .arg(td.path())
            .args(args)
            .output()
            .unwrap();
    };
    std::fs::create_dir_all(td.path().join(".loopr").join("taskstore")).unwrap();
    let jsonl = td.path().join(".loopr").join("taskstore").join("plans.jsonl");
    std::fs::write(&jsonl, b"{}\n").unwrap();
    run(&["add", "-f", ".loopr/taskstore/plans.jsonl"]);
    run(&["commit", "-q", "-m", "commit taskstore"]);
    std::fs::write(&jsonl, b"{\"updated\":1}\n").unwrap();
    assert!(
        !working_tree_dirty(td.path(), TIMEOUT).await.unwrap(),
        "a modified tracked .loopr/taskstore file is loopr's own state, not operator work"
    );
}

/// `clean_fd` must remove validation's untracked build artifacts while
/// leaving loopr's own `.loopr/taskstore/` truth files untouched. The
/// taskstore JSONL is untracked in every real target (nothing commits it
/// yet) and deliberately NOT in `ensure_loopr_excludes`, so a bare
/// `git clean -fd` deletes the Store's entire history on every successful
/// Tick — Rejected-bundle audit rows, Reviews, retry-feedback source.
/// Break-to-prove: against the pre-fix bare `-fd` the taskstore assertion
/// below fails (bundles.jsonl removed), which is exactly the lost
/// attempt-1 Bundle in failure_paths::reject_then_recover_reaches_tick.
///
/// Also covers Link 5 (`crates/integrator/src/lib.rs:278`): an untracked
/// root `Cargo.lock`, generated by the target's own `cargo` build, is
/// exactly the kind of artifact that must be removed here too, since the
/// pre-guard clean now runs `clean_fd` before the dirty-tree guard
/// evaluates the tree.
#[tokio::test]
async fn clean_fd_preserves_loopr_state_and_removes_artifacts() {
    let td = TempDir::new().unwrap();
    init_repo(td.path());
    let taskstore = td.path().join(".loopr").join("taskstore");
    std::fs::create_dir_all(&taskstore).unwrap();
    std::fs::write(taskstore.join("bundles.jsonl"), b"{}\n").unwrap();
    let artifact_dir = td.path().join("target");
    std::fs::create_dir_all(&artifact_dir).unwrap();
    std::fs::write(artifact_dir.join("debug.bin"), b"build output\n").unwrap();
    std::fs::write(td.path().join("artifact.txt"), b"validation leftover\n").unwrap();
    std::fs::write(td.path().join("Cargo.lock"), b"# untracked build artifact\n").unwrap();

    clean_fd(td.path(), TIMEOUT).await;

    assert!(
        taskstore.join("bundles.jsonl").exists(),
        "clean_fd must not delete loopr's own .loopr/taskstore/ truth files"
    );
    assert!(
        !td.path().join("artifact.txt").exists(),
        "clean_fd must still remove untracked files outside .loopr/"
    );
    assert!(
        !artifact_dir.exists(),
        "clean_fd must still remove untracked directories outside .loopr/"
    );
    assert!(
        !td.path().join("Cargo.lock").exists(),
        "clean_fd must remove an untracked root Cargo.lock (Link 5 build artifact)"
    );
}

/// The guard must still bite: genuine operator work OUTSIDE `.loopr/` is
/// reported dirty even when loopr's own `.loopr/` state is also present, so
/// the exclusion narrows the guard without blinding it.
#[tokio::test]
async fn working_tree_dirty_still_reports_operator_work_alongside_loopr() {
    let td = TempDir::new().unwrap();
    init_repo(td.path());
    std::fs::create_dir_all(td.path().join(".loopr").join("taskstore")).unwrap();
    std::fs::write(td.path().join(".loopr").join("taskstore").join("plans.jsonl"), b"{}\n").unwrap();
    std::fs::write(td.path().join("operator.txt"), b"uncommitted operator edit\n").unwrap();
    assert!(
        working_tree_dirty(td.path(), TIMEOUT).await.unwrap(),
        "operator work outside .loopr/ must still register as dirty"
    );
}

#[tokio::test]
async fn git_hook_does_not_get_the_key_from_the_integrator() {
    // `cargo test` sets it, so no test changes the environment of the others.
    assert!(std::env::var_os("CARGO_MANIFEST_DIR").is_some());
    tools::env::register_secret("CARGO_MANIFEST_DIR");
    let td = TempDir::new().unwrap();
    init_repo(td.path());
    use std::os::unix::fs::PermissionsExt;
    let hook = td.path().join(".git/hooks/post-checkout");
    std::fs::write(
        &hook,
        "#!/bin/sh\nenv | grep -E '^(PATH|CARGO_MANIFEST_DIR)=' >&2\nexit 1\n",
    )
    .unwrap();
    std::fs::set_permissions(&hook, std::fs::Permissions::from_mode(0o755)).unwrap();

    let error = super::checkout(td.path(), "main", TIMEOUT)
        .await
        .unwrap_err()
        .to_string();
    assert!(error.contains("PATH="), "the hook did not run: {error}");
    assert!(!error.contains("CARGO_MANIFEST_DIR"), "{error}");
}
