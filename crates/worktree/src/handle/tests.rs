//! Handle tests. Phase 3: real-git integration tests that exercise
//! `Worktree::create`, the seq-retry loop, and Drop cleanup, plus
//! unit-style assertions on the accessors and `consumed` flag.

#![allow(clippy::unwrap_used)]

use std::path::{Path, PathBuf};
use std::str::FromStr;

use domain::WorkId;

use crate::ops;

use super::*;

fn wk(prefix: &str) -> WorkId {
    WorkId::from_str(prefix).unwrap()
}

/// Initialize a fresh git repo at `path` with a single seed commit and
/// return the commit SHA. Disables GPG signing so tests are hermetic
/// regardless of the host's `~/.gitconfig`.
fn seed_repo(path: &Path) -> String {
    for args in [
        &["init", "-q", "--initial-branch=main"][..],
        &["config", "user.email", "test@example.com"][..],
        &["config", "user.name", "Test"][..],
        &["config", "commit.gpgsign", "false"][..],
        &["config", "tag.gpgsign", "false"][..],
        &["commit", "-q", "--allow-empty", "-m", "init"][..],
    ] {
        let out = ops::git_cmd(path).args(args).output().unwrap();
        assert!(
            out.status.success(),
            "git {args:?} failed: {}",
            String::from_utf8_lossy(&out.stderr)
        );
    }
    let out = ops::git_cmd(path).args(["rev-parse", "HEAD"]).output().unwrap();
    String::from_utf8_lossy(&out.stdout).trim().to_string()
}

fn branch_exists(repo: &Path, branch: &str) -> bool {
    let out = ops::git_cmd(repo).args(["branch", "--list", branch]).output().unwrap();
    !String::from_utf8_lossy(&out.stdout).trim().is_empty()
}

#[test]
fn accessors_return_stored_fields() {
    let wt = Worktree::from_parts(
        PathBuf::from("/tmp/target/.loopr/worktrees/wk-abc12-1"),
        "loopr/wk-wk-abc12-1".to_string(),
        wk("wk-abc12"),
        1,
        PathBuf::from("/tmp/target"),
        true,
    );
    assert_eq!(
        wt.path(),
        std::path::Path::new("/tmp/target/.loopr/worktrees/wk-abc12-1")
    );
    assert_eq!(wt.branch(), "loopr/wk-wk-abc12-1");
    assert_eq!(wt.work_id().as_ref(), "wk-abc12");
    assert_eq!(wt.seq(), 1);
}

#[test]
fn drop_with_consumed_is_a_noop() {
    let wt = Worktree::from_parts(
        PathBuf::from("/definitely/does/not/exist"),
        "loopr/wk-wk-abc12-1".to_string(),
        wk("wk-abc12"),
        1,
        PathBuf::from("/also/nonexistent"),
        true,
    );
    drop(wt);
}

#[test]
fn create_succeeds_at_seq_1_on_fresh_repo() {
    let tmp = tempfile::tempdir().unwrap();
    let repo = tmp.path().join("repo");
    std::fs::create_dir(&repo).unwrap();
    let sha = seed_repo(&repo);

    let wt_root = repo.join(".loopr").join("worktrees");
    let wt = Worktree::create(&repo, &wt_root, wk("wk-abc12"), &sha).unwrap();

    assert_eq!(wt.seq(), 1);
    assert_eq!(wt.branch(), "loopr/wk-wk-abc12-1");
    assert_eq!(wt.path(), wt_root.join("wk-abc12-1"));
    assert!(wt.path().exists());
    // Cleanup so Drop doesn't warn on a tempdir that will be gone.
    wt.cleanup().unwrap();
}

#[test]
fn create_allocates_next_seq_when_prior_branch_survives() {
    let tmp = tempfile::tempdir().unwrap();
    let repo = tmp.path().join("repo");
    std::fs::create_dir(&repo).unwrap();
    let sha = seed_repo(&repo);
    let wt_root = repo.join(".loopr").join("worktrees");

    // Create first attempt; cleanup keeps the branch alive.
    let wt1 = Worktree::create(&repo, &wt_root, wk("wk-abc12"), &sha).unwrap();
    assert_eq!(wt1.seq(), 1);
    wt1.cleanup().unwrap();
    assert!(branch_exists(&repo, "loopr/wk-wk-abc12-1"));

    // Second attempt: branch-name collision on seq=1 forces seq=2.
    let wt2 = Worktree::create(&repo, &wt_root, wk("wk-abc12"), &sha).unwrap();
    assert_eq!(wt2.seq(), 2, "branch collision on seq=1 must bump to seq=2");
    assert_eq!(wt2.branch(), "loopr/wk-wk-abc12-2");
    wt2.cleanup().unwrap();
}

#[test]
fn two_sequential_creates_without_cleanup_both_coexist() {
    // Parallel/queued attempt for the same work_id while the first is
    // still live must allocate to seq=2.
    let tmp = tempfile::tempdir().unwrap();
    let repo = tmp.path().join("repo");
    std::fs::create_dir(&repo).unwrap();
    let sha = seed_repo(&repo);
    let wt_root = repo.join(".loopr").join("worktrees");

    let wt1 = Worktree::create(&repo, &wt_root, wk("wk-abc12"), &sha).unwrap();
    let wt2 = Worktree::create(&repo, &wt_root, wk("wk-abc12"), &sha).unwrap();

    assert_eq!(wt1.seq(), 1);
    assert_eq!(wt2.seq(), 2);
    assert!(wt1.path().exists());
    assert!(wt2.path().exists());

    wt2.cleanup().unwrap();
    wt1.cleanup().unwrap();
}

#[test]
fn drop_cleans_worktree_keeps_branch() {
    let tmp = tempfile::tempdir().unwrap();
    let repo = tmp.path().join("repo");
    std::fs::create_dir(&repo).unwrap();
    let sha = seed_repo(&repo);
    let wt_root = repo.join(".loopr").join("worktrees");

    let path;
    let branch;
    {
        let wt = Worktree::create(&repo, &wt_root, wk("wk-abc12"), &sha).unwrap();
        path = wt.path().to_path_buf();
        branch = wt.branch().to_string();
        // wt drops here
    }
    assert!(!path.exists(), "Drop must remove the worktree dir");
    assert!(branch_exists(&repo, &branch), "Drop must NOT delete the branch");
}

#[test]
fn cleanup_removes_worktree_keeps_branch() {
    let tmp = tempfile::tempdir().unwrap();
    let repo = tmp.path().join("repo");
    std::fs::create_dir(&repo).unwrap();
    let sha = seed_repo(&repo);
    let wt_root = repo.join(".loopr").join("worktrees");

    let wt = Worktree::create(&repo, &wt_root, wk("wk-abc12"), &sha).unwrap();
    let path = wt.path().to_path_buf();
    let branch = wt.branch().to_string();

    wt.cleanup().unwrap();

    assert!(!path.exists());
    assert!(branch_exists(&repo, &branch));
}

#[test]
fn create_sha_becomes_worktree_head() {
    let tmp = tempfile::tempdir().unwrap();
    let repo = tmp.path().join("repo");
    std::fs::create_dir(&repo).unwrap();
    let sha = seed_repo(&repo);
    let wt_root = repo.join(".loopr").join("worktrees");

    let wt = Worktree::create(&repo, &wt_root, wk("wk-abc12"), &sha).unwrap();

    let out = ops::git_cmd(wt.path()).args(["rev-parse", "HEAD"]).output().unwrap();
    let head = String::from_utf8_lossy(&out.stdout).trim().to_string();
    assert_eq!(head, sha, "worktree HEAD must match the sha we passed");

    wt.cleanup().unwrap();
}

#[test]
fn concurrent_creates_for_same_work_id_all_get_distinct_seqs() {
    // 10 threads race to create worktrees for the same work_id.
    // Git's internal serialization of `worktree add` + the SeqTaken retry
    // loop must produce 10 distinct seq values without any error.
    use std::sync::Arc;
    use std::thread;

    let tmp = Arc::new(tempfile::tempdir().unwrap());
    let repo = Arc::new(tmp.path().join("repo"));
    std::fs::create_dir(repo.as_ref()).unwrap();
    let sha = Arc::new(seed_repo(&repo));
    let wt_root = Arc::new(repo.join(".loopr").join("worktrees"));

    const THREADS: u32 = 10;
    let handles: Vec<_> = (0..THREADS)
        .map(|_| {
            let repo = Arc::clone(&repo);
            let wt_root = Arc::clone(&wt_root);
            let sha = Arc::clone(&sha);
            thread::spawn(move || Worktree::create(&repo, &wt_root, wk("wk-seqtest"), &sha).unwrap())
        })
        .collect();

    let mut seqs: Vec<u32> = handles.into_iter().map(|h| h.join().unwrap().seq()).collect();
    seqs.sort_unstable();
    // All 10 succeed; seqs are contiguous 1..=10 (no gaps, no duplicates).
    assert_eq!(seqs, (1..=THREADS).collect::<Vec<_>>());
}

// ---------- carry ----------

fn git(dir: &Path, args: &[&str]) -> String {
    let out = ops::git_cmd(dir).args(args).output().unwrap();
    assert!(
        out.status.success(),
        "git {args:?} failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8_lossy(&out.stdout).trim_end().to_string()
}

fn write(dir: &Path, file: &str, text: &str) {
    std::fs::write(dir.join(file), text).unwrap();
}

fn read(dir: &Path, file: &str) -> String {
    std::fs::read_to_string(dir.join(file)).unwrap()
}

fn commit_all(dir: &Path) -> String {
    git(dir, &["add", "-A"]);
    git(dir, &["commit", "-q", "-m", "change"]);
    git(dir, &["rev-parse", "HEAD"])
}

fn status(dir: &Path) -> String {
    git(dir, &["status", "--porcelain", "--untracked-files=all"])
}

/// A target repo whose own config is hostile to a carry: `merge.ff=only`,
/// rerere on, and hooks that leave a marker file when they run.
struct CarryRepo {
    tmp: tempfile::TempDir,
    repo: PathBuf,
    base: String,
}

impl CarryRepo {
    fn new() -> Self {
        let tmp = tempfile::tempdir().unwrap();
        let repo = tmp.path().join("repo");
        std::fs::create_dir(&repo).unwrap();
        seed_repo(&repo);

        let hooks = tmp.path().join("hooks");
        std::fs::create_dir(&hooks).unwrap();
        for hook in ["post-merge", "post-index-change"] {
            use std::os::unix::fs::PermissionsExt;
            let script = hooks.join(hook);
            let marker = tmp.path().join(format!("{hook}-ran"));
            std::fs::write(&script, format!("#!/bin/sh\ntouch '{}'\n", marker.display())).unwrap();
            std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
        git(&repo, &["config", "core.hooksPath", hooks.to_str().unwrap()]);
        git(&repo, &["config", "merge.ff", "only"]);
        git(&repo, &["config", "rerere.enabled", "true"]);

        write(&repo, "shared.txt", "one\n");
        write(&repo, "doomed.txt", "doomed\n");
        write(&repo, ".gitignore", ".loopr/\n");
        let base = commit_all(&repo);
        Self { tmp, repo, base }
    }

    fn attempt(&self, sha: &str) -> Worktree {
        let root = self.repo.join(".loopr").join("worktrees");
        Worktree::create(&self.repo, &root, wk("wk-carry"), sha).unwrap()
    }

    /// Attempt 1 on `self.base`: `edit` runs in its worktree and is committed.
    fn rejected(&self, edit: impl FnOnce(&Path)) -> String {
        let wt = self.attempt(&self.base);
        edit(wt.path());
        commit_all(wt.path())
    }

    /// Setup fires the hooks too; after this, a marker comes from the carry.
    fn clear_markers(&self) {
        for marker in self.markers() {
            std::fs::remove_file(marker).unwrap();
        }
    }

    fn markers(&self) -> Vec<PathBuf> {
        std::fs::read_dir(self.tmp.path())
            .unwrap()
            .map(|e| e.unwrap().path())
            .filter(|p| p.to_str().unwrap().ends_with("-ran"))
            .collect()
    }
}

#[test]
fn carry_applies_rejected_diff_on_an_advanced_base() {
    let target = CarryRepo::new();
    let head = target.rejected(|dir| {
        write(dir, "shared.txt", "one\nrejected\n");
        write(dir, "feature.txt", "feature\n");
    });
    write(&target.repo, "sibling.txt", "sibling\n");
    let advanced = commit_all(&target.repo);

    let mut wt = target.attempt(&advanced);
    target.clear_markers();
    let outcome = wt.carry(&target.base, &head).unwrap();
    assert_eq!(target.markers(), Vec::<PathBuf>::new(), "a carry runs no target hook");

    let paths = vec!["feature.txt".to_string(), "shared.txt".to_string()];
    assert_eq!(outcome, CarryOutcome::Carried { paths: paths.clone() });
    assert_eq!(wt.carried_paths(), paths);
    assert_eq!(read(wt.path(), "shared.txt"), "one\nrejected\n");
    assert_eq!(read(wt.path(), "feature.txt"), "feature\n");
    assert_eq!(read(wt.path(), "sibling.txt"), "sibling\n");
    assert_eq!(git(wt.path(), &["rev-parse", "HEAD"]), advanced);
    assert_eq!(
        git(wt.path(), &["diff", "--cached", "--name-only"]),
        "",
        "index is clean"
    );
}

#[test]
fn carry_conflict_names_the_paths_and_leaves_the_base() {
    let target = CarryRepo::new();
    let head = target.rejected(|dir| {
        write(dir, "shared.txt", "rejected\n");
        write(dir, "feature.txt", "feature\n");
    });
    write(&target.repo, "shared.txt", "sibling\n");
    let advanced = commit_all(&target.repo);

    let mut wt = target.attempt(&advanced);
    let outcome = wt.carry(&target.base, &head).unwrap();

    let paths = vec!["shared.txt".to_string()];
    assert_eq!(outcome, CarryOutcome::Conflict { paths });
    assert!(wt.carried_paths().is_empty());
    assert_eq!(status(wt.path()), "");
    assert_eq!(read(wt.path(), "shared.txt"), "sibling\n");
    assert_eq!(git(wt.path(), &["rev-parse", "HEAD"]), advanced);

    let rerere = target.repo.join(".git").join("rr-cache");
    let records = std::fs::read_dir(rerere).map_or(0, |dir| dir.count());
    assert_eq!(records, 0, "a conflict writes no rerere record into the target");
}

#[test]
fn carry_finds_the_change_already_on_the_base() {
    let target = CarryRepo::new();
    let head = target.rejected(|dir| write(dir, "feature.txt", "feature\n"));
    write(&target.repo, "feature.txt", "feature\n");
    write(&target.repo, "sibling.txt", "sibling\n");
    let advanced = commit_all(&target.repo);

    let mut wt = target.attempt(&advanced);
    assert_eq!(wt.carry(&target.base, &head).unwrap(), CarryOutcome::AlreadyOnBase);
    assert!(wt.carried_paths().is_empty());
    assert_eq!(status(wt.path()), "");
}

#[test]
fn carry_refuses_work_built_on_a_rolled_back_base() {
    let target = CarryRepo::new();
    let old_tip = target.base.clone();
    write(&target.repo, "sibling.txt", "sibling\n");
    let undone = commit_all(&target.repo);
    let rejected = target.attempt(&undone);
    write(rejected.path(), "feature.txt", "feature\n");
    let head = commit_all(rejected.path());
    git(&target.repo, &["reset", "-q", "--hard", &old_tip]);

    let mut wt = target.attempt(&old_tip);
    assert_eq!(wt.carry(&undone, &head).unwrap(), CarryOutcome::BaseRolledBack);
    assert!(wt.carried_paths().is_empty());
    assert!(
        !wt.path().join("sibling.txt").exists(),
        "the undone sibling stays undone"
    );
    assert_eq!(status(wt.path()), "");
}

#[test]
fn carry_brings_every_commit_a_deletion_and_a_new_file() {
    let target = CarryRepo::new();
    let head = target.rejected(|dir| {
        write(dir, "shared.txt", "one\ntwo\n");
        commit_all(dir);
        std::fs::remove_file(dir.join("doomed.txt")).unwrap();
        commit_all(dir);
        write(dir, "naïve name.txt", "new\n");
    });

    let mut wt = target.attempt(&target.base);
    wt.carry(&target.base, &head).unwrap();

    assert_eq!(wt.carried_paths(), ["doomed.txt", "naïve name.txt", "shared.txt"]);
    assert_eq!(read(wt.path(), "shared.txt"), "one\ntwo\n");
    assert_eq!(read(wt.path(), "naïve name.txt"), "new\n");
    assert!(!wt.path().join("doomed.txt").exists());
    assert_eq!(git(wt.path(), &["rev-parse", "HEAD"]), target.base);
}

#[test]
fn carry_of_a_missing_commit_errors_on_a_clean_tree() {
    let target = CarryRepo::new();
    let mut wt = target.attempt(&target.base);

    let missing = "1111111111111111111111111111111111111111";
    let err = wt.carry(&target.base, missing).unwrap_err();
    assert!(matches!(err, WorktreeError::GitCommand(_)), "{err:?}");
    assert!(wt.carried_paths().is_empty());
    assert_eq!(status(wt.path()), "");
}

#[test]
fn carry_reports_a_tree_it_cannot_clean() {
    let target = CarryRepo::new();
    let mut wt = target.attempt(&target.base);
    write(wt.path(), "debris.txt", "debris\n");

    // Nothing to apply, so the tree must equal the base, and it does not.
    let err = wt.carry(&target.base, &target.base).unwrap_err();
    match err {
        WorktreeError::NotClean { path, detail } => {
            assert_eq!(path, wt.path());
            assert_eq!(detail, "?? debris.txt");
        }
        other => panic!("expected NotClean, got {other:?}"),
    }
}
