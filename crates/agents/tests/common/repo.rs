//! A git repository of recorded files.

use std::path::Path;
use std::process::Command;

use tools::env::scrubbed;

/// The dates are fixed, so that the same files get the same commit ids.
pub fn git(repo: &Path, args: &[&str]) -> String {
    let out = scrubbed(Command::new("git"))
        .arg("-C")
        .arg(repo)
        .args(args)
        .env("GIT_AUTHOR_DATE", "2026-12-25T00:00:00Z")
        .env("GIT_COMMITTER_DATE", "2026-12-25T00:00:00Z")
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "git {args:?} failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8_lossy(&out.stdout).trim().to_string()
}

pub fn init(repo: &Path) {
    git(repo, &["init", "-q", "-b", "main"]);
    git(repo, &["config", "user.email", "test@example.com"]);
    git(repo, &["config", "user.name", "Test"]);
    // The diff shows abbreviated blob ids, and a test pins them.
    git(repo, &["config", "core.abbrev", "7"]);
}

/// Commit `files`, pairs of path and text, on top of what is there.
pub fn commit(repo: &Path, files: &[(&str, &str)], message: &str) -> String {
    for (path, text) in files {
        let path = repo.join(path);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    }
    git(repo, &["add", "-A"]);
    git(repo, &["commit", "-q", "-m", message, "--no-gpg-sign"]);
    git(repo, &["rev-parse", "HEAD"])
}
