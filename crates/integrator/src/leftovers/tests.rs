#![allow(clippy::unwrap_used)]

use std::process::Command;

use tempfile::TempDir;

use super::*;

const TIMEOUT: Duration = Duration::from_secs(30);

fn git(repo: &Path, args: &[&str]) {
    let out = Command::new("git").arg("-C").arg(repo).args(args).output().unwrap();
    assert!(
        out.status.success(),
        "git {args:?}: {}",
        String::from_utf8_lossy(&out.stderr)
    );
}

fn write(repo: &Path, file: &str) {
    let path = repo.join(file);
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, file).unwrap();
}

/// A repo on `main` with a tracked `src/lib.rs` and the store of loopr, which
/// git does not track.
fn target() -> TempDir {
    let td = TempDir::new().unwrap();
    let repo = td.path();
    git(repo, &["init", "-q", "-b", "main"]);
    for (key, value) in [
        ("user.email", "t@example.com"),
        ("user.name", "t"),
        ("commit.gpgsign", "false"),
        // A developer's own ignore file often lists `target/`.
        ("core.excludesFile", "/dev/null"),
    ] {
        git(repo, &["config", key, value]);
    }
    write(repo, "src/lib.rs");
    git(repo, &["add", "."]);
    git(repo, &["commit", "-q", "-m", "init"]);
    write(repo, ".loopr/taskstore/bundles.jsonl");
    td
}

#[tokio::test]
async fn only_what_appeared_during_the_validation_is_removed() {
    let td = target();
    let repo = td.path();
    for file in ["idea.rs", "notes/mine.txt"] {
        write(repo, file);
    }
    let before = begin(repo, "main", TIMEOUT).await.unwrap();
    for file in ["Cargo.lock", "target/debug/app", "notes/log ä.txt", "src/generated.rs"] {
        write(repo, file);
    }

    clean(repo, &before, TIMEOUT).await;

    let left = untracked(repo, false, TIMEOUT).await.unwrap();
    assert_eq!(left, [PathBuf::from("idea.rs"), PathBuf::from("notes/mine.txt")]);
    for file in [
        "idea.rs",
        "notes/mine.txt",
        "src/lib.rs",
        ".loopr/taskstore/bundles.jsonl",
    ] {
        assert_eq!(std::fs::read_to_string(repo.join(file)).unwrap(), file);
    }
    assert!(!repo.join("target").exists(), "no empty folders");
    assert!(!note(repo).exists());
}

/// The note is only about the commit that was validated, on its branch. After a
/// validation that was cleaned up, there is no note.
#[tokio::test]
async fn nothing_is_moved_unless_the_validated_commit_is_checked_out() {
    let td = target();
    let repo = td.path();
    let before = begin(repo, "main", TIMEOUT).await.unwrap();
    clean(repo, &before, TIMEOUT).await;
    write(repo, "idea.rs");
    recover(repo, "main", TIMEOUT).await.unwrap();
    assert!(repo.join("idea.rs").exists());

    begin(repo, "main", TIMEOUT).await.unwrap();
    git(repo, &["checkout", "-q", "-b", "other"]);
    recover(repo, "main", TIMEOUT).await.unwrap();
    assert!(repo.join("idea.rs").exists(), "another branch is checked out");
    git(repo, &["checkout", "-q", "main"]);
    git(repo, &["commit", "-q", "--allow-empty", "-m", "the operator went on"]);
    recover(repo, "main", TIMEOUT).await.unwrap();
    assert!(repo.join("idea.rs").exists(), "another commit is checked out");

    git(repo, &["reset", "-q", "--hard", "HEAD~1"]);
    recover(repo, "main", TIMEOUT).await.unwrap();
    assert!(!repo.join("idea.rs").exists());
}
