#![allow(clippy::unwrap_used)]

use tempfile::TempDir;

use super::*;

const LONG: Duration = Duration::from_secs(30);

fn repo() -> TempDir {
    let dir = TempDir::new().unwrap();
    for args in [
        &["init", "-q", "-b", "main"][..],
        &["config", "user.email", "t@example.com"],
        &["config", "user.name", "t"],
        &["commit", "--allow-empty", "--no-gpg-sign", "-q", "-m", "init"],
    ] {
        let git = std::process::Command::new("git")
            .arg("-C")
            .arg(dir.path())
            .args(args)
            .status();
        assert!(git.unwrap().success());
    }
    dir
}

#[tokio::test]
async fn the_search_ends_at_the_time_limit_of_git() {
    let dir = repo();
    refuse(&[], "main", dir.path(), LONG).await.unwrap();
    let late = refuse(&[], "main", dir.path(), Duration::ZERO).await.unwrap_err();
    assert!(
        matches!(&late, IntegrationError::Git(why) if why.contains("timed out")),
        "{late}"
    );
}

#[tokio::test]
async fn a_git_that_fails_stops_the_integration() {
    let dir = repo();
    let failed = refuse(&[], "no-such-branch", dir.path(), LONG).await.unwrap_err();
    assert!(
        matches!(&failed, IntegrationError::Git(why) if why.contains("no-such-branch")),
        "{failed}"
    );
}
