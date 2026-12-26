#![allow(clippy::unwrap_used)]

use std::path::Path;
use std::process::Command;
use std::sync::Arc;

use tempfile::TempDir;

use domain::{BundleStatus, Plan, Work, WorkId, WorkStatus};

use super::*;
use crate::daemon::context::tests::shutdown::ctx_for_test;

const MISSING_COMMIT: &str = "2222222222222222222222222222222222222222";

fn git(repo: &Path, args: &[&str]) {
    let out = Command::new("git").arg("-C").arg(repo).args(args).output().unwrap();
    assert!(
        out.status.success(),
        "git {args:?}: {}",
        String::from_utf8_lossy(&out.stderr)
    );
}

fn repo() -> TempDir {
    let td = TempDir::new().unwrap();
    git(td.path(), &["init", "-q", "-b", "main"]);
    git(td.path(), &["config", "user.email", "t@example.com"]);
    git(td.path(), &["config", "user.name", "t"]);
    git(td.path(), &["config", "commit.gpgsign", "false"]);
    git(td.path(), &["commit", "--allow-empty", "-q", "-m", "initial"]);
    td
}

fn bundle(work_id: &WorkId, head_commit: Option<&str>) -> Bundle {
    let mut b = Bundle::new(work_id.clone(), format!("loopr/wk-{work_id}-1"), Vec::new());
    b.head_commit = head_commit.map(str::to_string);
    b
}

fn checks() -> Vec<String> {
    vec!["true".to_string()]
}

fn environment_detail(result: Result<(PathBuf, bool, Option<EphemeralCheckout>), ReviewerError>) -> String {
    match result {
        Err(ReviewerError::CheckEnvironment { command, detail }) => {
            assert_eq!(command, "true");
            detail
        }
        Err(other) => panic!("expected CheckEnvironment, got {other:?}"),
        Ok((path, ..)) => panic!("expected CheckEnvironment, got checkout {}", path.display()),
    }
}

#[tokio::test]
async fn unrecreatable_checkout_is_an_environment_failure_not_the_target() {
    let td = repo();
    let b = bundle(&WorkId::new(), Some(MISSING_COMMIT));
    let detail = environment_detail(resolve_review_checkout(td.path(), &checks(), &b).await);
    assert!(detail.contains("cannot recreate the Bundle's checkout"), "{detail}");
}

#[tokio::test]
async fn unparseable_branch_is_an_environment_failure() {
    let td = repo();
    let mut b = bundle(&WorkId::new(), None);
    b.branch_name = "not-a-loopr-branch".to_string();
    let detail = environment_detail(resolve_review_checkout(td.path(), &checks(), &b).await);
    assert!(detail.contains("not-a-loopr-branch"), "{detail}");
}

#[tokio::test]
async fn noop_bundle_is_recreated_from_its_branch() {
    let td = repo();
    let b = bundle(&WorkId::new(), None);
    git(td.path(), &["branch", &b.branch_name]);
    let (path, ephemeral, guard) = resolve_review_checkout(td.path(), &checks(), &b).await.unwrap();
    assert!(ephemeral);
    assert_ne!(path, td.path());
    assert!(path.join(".git").exists());
    drop(guard);
    assert!(!path.exists(), "the guard reaps the checkout");
}

/// What a killed daemon leaves: a registered checkout, or a folder that git does
/// not know because the kill came while it was made.
#[tokio::test]
async fn the_checkout_of_a_killed_review_is_made_again() {
    let td = repo();
    std::fs::write(td.path().join("a.txt"), "a").unwrap();
    git(td.path(), &["add", "-A"]);
    git(td.path(), &["commit", "-q", "-m", "a"]);
    let b = bundle(&WorkId::new(), None);
    git(td.path(), &["branch", &b.branch_name]);
    let (path, _, guard) = resolve_review_checkout(td.path(), &checks(), &b).await.unwrap();
    std::mem::forget(guard);
    std::fs::write(path.join("a.txt"), "broken").unwrap();

    let (again, ephemeral, guard) = resolve_review_checkout(td.path(), &checks(), &b).await.unwrap();
    assert_eq!((&again, ephemeral), (&path, true));
    assert_eq!(std::fs::read_to_string(path.join("a.txt")).unwrap(), "a");
    drop(guard);

    std::fs::create_dir_all(&path).unwrap();
    std::fs::write(path.join("half.txt"), "half").unwrap();
    let (_, _, _guard) = resolve_review_checkout(td.path(), &checks(), &b).await.unwrap();
    assert!(!path.join("half.txt").exists());
}

/// The commands can go from the config between the kill and the next start.
#[tokio::test]
async fn a_leftover_is_restored_without_check_commands_too() {
    let td = repo();
    std::fs::create_dir(td.path().join("src")).unwrap();
    std::fs::write(td.path().join("src/a.rs"), "whole").unwrap();
    git(td.path(), &["add", "-A"]);
    git(td.path(), &["commit", "-q", "-m", "a"]);
    let work_id = WorkId::new();
    let b = bundle(&work_id, None);
    let warm = td.path().join(format!(".loopr/worktrees/{work_id}-1"));
    git(
        td.path(),
        &["worktree", "add", "-q", "-b", &b.branch_name, warm.to_str().unwrap()],
    );
    let output = |args: &[&str]| {
        let out = Command::new("git").arg("-C").arg(&warm).args(args).output().unwrap();
        String::from_utf8(out.stdout).unwrap().trim().to_string()
    };
    let stored = serde_json::json!({
        "commit": output(&["rev-parse", "HEAD"]),
        "file": "src/a.rs",
        "temporary": ".a.rs.loopr-break-0198a7a4-0000-7000-8000-000000000000",
        "mode": 0o100_644,
        "original": "whole",
        "broken": "broken",
    });
    let store = Path::new(&output(&["rev-parse", "--absolute-git-dir"])).join("loopr-break.json");
    std::fs::write(&store, stored.to_string()).unwrap();
    std::fs::write(warm.join("src/a.rs"), "broken").unwrap();

    let (path, ..) = resolve_review_checkout(td.path(), &[], &b).await.unwrap();
    assert_eq!(path, td.path());
    assert_eq!(std::fs::read_to_string(warm.join("src/a.rs")).unwrap(), "whole");
    assert!(!store.exists());
}

#[tokio::test]
async fn noop_bundle_uses_its_warm_worktree() {
    let td = repo();
    let work_id = WorkId::new();
    let warm = td.path().join(".loopr").join("worktrees").join(format!("{work_id}-1"));
    std::fs::create_dir_all(&warm).unwrap();
    let (path, ephemeral, _guard) = resolve_review_checkout(td.path(), &checks(), &bundle(&work_id, None))
        .await
        .unwrap();
    assert_eq!(path, warm);
    assert!(!ephemeral);
}

#[tokio::test]
async fn without_checks_the_target_is_returned() {
    let td = repo();
    let b = bundle(&WorkId::new(), Some(MISSING_COMMIT));
    let (path, ephemeral, _guard) = resolve_review_checkout(td.path(), &[], &b).await.unwrap();
    assert_eq!(path, td.path());
    assert!(!ephemeral);
}

/// The daemon path: the Work goes Blocked, and no Review is written, so the
/// retry reads the Bundle as never judged.
#[tokio::test]
async fn unrecreatable_checkout_blocks_the_work_without_a_review() {
    let td = repo();
    let mut ctx = ctx_for_test(td.path().to_path_buf()).await;
    Arc::get_mut(&mut ctx).unwrap().reviewer_config.check_commands = checks();
    let plan = Plan::new("lost checkout".to_string());
    ctx.store.plans().create(plan.clone()).await.unwrap();
    let mut work = Work::new(plan.id.clone(), "w".to_string());
    (work.status, work.attempt_count) = (WorkStatus::InReview, 1);
    ctx.store.works().create(work.clone()).await.unwrap();
    let id = ctx
        .store
        .bundles()
        .create(bundle(&work.id, Some(MISSING_COMMIT)))
        .await
        .unwrap();
    let proposed = ctx.store.bundles().get(&id).await.unwrap();

    tokio::spawn(Arc::clone(&ctx).spawn_reviewer_for_bundle(proposed))
        .await
        .unwrap();

    let after = ctx.store.works().get(&work.id).await.unwrap();
    assert_eq!(after.status, WorkStatus::Blocked);
    let reason = after.blocked_reason.unwrap();
    assert!(reason.contains("cannot recreate the Bundle's checkout"), "{reason}");
    assert_eq!(
        ctx.store.bundles().get(&id).await.unwrap().status,
        BundleStatus::Superseded
    );
    assert!(ctx.store.reviews().list_by_bundle(&id).await.unwrap().is_empty());
}

#[tokio::test]
async fn git_hook_does_not_get_the_key_from_a_review_checkout() {
    // `cargo test` sets it, so no test changes the environment of the others.
    assert!(std::env::var_os("CARGO_MANIFEST_DIR").is_some());
    tools::env::register_secret("CARGO_MANIFEST_DIR");
    let td = repo();
    let b = bundle(&WorkId::new(), None);
    git(td.path(), &["branch", &b.branch_name]);
    use std::os::unix::fs::PermissionsExt;
    let hook = td.path().join(".git/hooks/post-checkout");
    std::fs::write(
        &hook,
        "#!/bin/sh\nenv | grep -E '^(PATH|CARGO_MANIFEST_DIR)=' >&2\nexit 1\n",
    )
    .unwrap();
    std::fs::set_permissions(&hook, std::fs::Permissions::from_mode(0o755)).unwrap();

    let error = environment_detail(resolve_review_checkout(td.path(), &checks(), &b).await);
    assert!(error.contains("PATH="), "the hook did not run: {error}");
    assert!(!error.contains("CARGO_MANIFEST_DIR"), "{error}");
}
