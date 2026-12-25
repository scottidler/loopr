#![allow(clippy::unwrap_used)]

use std::os::unix::fs::{PermissionsExt, symlink};
use std::process::Command as StdCommand;

use tempfile::TempDir;

use super::*;

fn git(path: &Path, args: &[&str]) {
    let out = StdCommand::new("git").arg("-C").arg(path).args(args).output().unwrap();
    assert!(
        out.status.success(),
        "git {args:?}: {}",
        String::from_utf8_lossy(&out.stderr)
    );
}

/// A repo with a tracked `src/a.txt`, scoped to `src/`.
fn repo() -> (TempDir, Vec<String>) {
    let dir = TempDir::new().unwrap();
    git(dir.path(), &["init", "-q"]);
    std::fs::create_dir(dir.path().join("src")).unwrap();
    std::fs::write(dir.path().join("src/a.txt"), "one\n").unwrap();
    git(dir.path(), &["add", "-A"]);
    (dir, vec!["src/".to_string()])
}

async fn changes(edit: impl FnOnce(&Path)) -> bool {
    let (dir, scope) = repo();
    let before = ScopeSnapshot::take(dir.path(), &scope).await;
    assert!(matches!(before, ScopeSnapshot::Hashed(_)));
    edit(dir.path());
    let after = ScopeSnapshot::take(dir.path(), &scope).await;
    assert!(matches!(after, ScopeSnapshot::Hashed(_)));
    after.changed_since(&before)
}

#[tokio::test]
async fn untouched_files_and_the_index_are_not_a_change() {
    assert!(!changes(|_| {}).await);
    assert!(!changes(|p| std::fs::write(p.join("src/a.txt"), "one\n").unwrap()).await);
    assert!(!changes(|p| git(p, &["rm", "-q", "--cached", "src/a.txt"])).await);
    assert!(!changes(|p| std::fs::write(p.join("outside.txt"), "x").unwrap()).await);
}

#[tokio::test]
async fn new_content_is_a_change() {
    assert!(changes(|p| std::fs::write(p.join("src/a.txt"), "two\n").unwrap()).await);
    assert!(changes(|p| std::fs::write(p.join("src/b c.txt"), "").unwrap()).await);
}

#[tokio::test]
async fn deleting_a_tracked_file_is_a_change() {
    assert!(changes(|p| std::fs::remove_file(p.join("src/a.txt")).unwrap()).await);
    // The parent directory becomes a file: the listed path is ENOTDIR.
    assert!(
        changes(|p| {
            std::fs::remove_dir_all(p.join("src")).unwrap();
            std::fs::write(p.join("src"), "now a file").unwrap();
        })
        .await
    );
}

#[tokio::test]
async fn the_executable_bit_is_a_change() {
    assert!(
        changes(|p| {
            std::fs::set_permissions(p.join("src/a.txt"), std::fs::Permissions::from_mode(0o755)).unwrap();
        })
        .await
    );
}

#[tokio::test]
async fn a_symlink_is_hashed_by_its_target_text() {
    let (dir, scope) = repo();
    let link = dir.path().join("src/link");
    symlink("nowhere", &link).unwrap();
    let dangling = ScopeSnapshot::take(dir.path(), &scope).await;
    assert!(matches!(dangling, ScopeSnapshot::Hashed(_)));
    std::fs::remove_file(&link).unwrap();
    symlink("elsewhere", &link).unwrap();
    assert!(ScopeSnapshot::take(dir.path(), &scope).await.changed_since(&dangling));
}

#[tokio::test]
async fn a_failed_snapshot_counts_as_a_change() {
    let not_a_repo = TempDir::new().unwrap();
    let scope = vec!["src/".to_string()];
    let failed = ScopeSnapshot::take(not_a_repo.path(), &scope).await;
    assert_eq!(failed, ScopeSnapshot::Failed);
    assert!(failed.changed_since(&ScopeSnapshot::Failed));
    assert!(ScopeSnapshot::Hashed([0; 32]).changed_since(&failed));
}

#[tokio::test]
async fn an_unreadable_file_is_a_failed_snapshot() {
    let (dir, scope) = repo();
    let file = dir.path().join("src/a.txt");
    std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o000)).unwrap();
    // Root reads it anyway.
    if std::fs::read(&file).is_err() {
        assert_eq!(ScopeSnapshot::take(dir.path(), &scope).await, ScopeSnapshot::Failed);
    }
}

#[tokio::test]
async fn an_empty_scope_is_not_hashed() {
    let not_a_repo = TempDir::new().unwrap();
    let skipped = ScopeSnapshot::take(not_a_repo.path(), &[]).await;
    assert_eq!(skipped, ScopeSnapshot::Unscoped);
    assert!(!skipped.changed_since(&ScopeSnapshot::Unscoped));
}
