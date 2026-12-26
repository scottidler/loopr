//! A new Plan whose random id, or the branch of it, is taken already.

use std::path::Path;
use std::process::Command;

use super::*;

fn git(repo: &Path, args: &[&str]) -> String {
    let out = Command::new("git").arg("-C").arg(repo).args(args).output().unwrap();
    assert!(
        out.status.success(),
        "git {args:?}: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8_lossy(&out.stdout).trim().to_string()
}

/// `branch` with one commit of its own. `main` stays checked out.
fn branch_with_work(repo: &Path, branch: &str) -> String {
    git(repo, &["checkout", "-q", "-b", branch]);
    git(repo, &["commit", "-q", "--allow-empty", "-m", "the work of a Plan"]);
    let tip = git(repo, &["rev-parse", "HEAD"]);
    git(repo, &["checkout", "-q", "main"]);
    tip
}

fn branches(repo: &Path) -> Vec<String> {
    let listed = git(
        repo,
        &["for-each-ref", "--format=%(refname:short)", "refs/heads/loopr/"],
    );
    listed.lines().map(str::to_string).collect()
}

/// The branch is there, with or without a record of its Plan.
#[tokio::test]
async fn a_plan_whose_branch_is_taken_gets_another_id_and_the_branch_stays() {
    for with_record in [true, false] {
        let (td, ctx) = stub_ctx().await;
        let taken = domain::Plan::new("- the first".to_string());
        let old_branch = domain::own_plan_branch(&taken.id);
        let tip = branch_with_work(td.path(), &old_branch);
        if with_record {
            ctx.store.plans().create(taken.clone()).await.unwrap();
        }
        let mut next = domain::Plan::new("- the next".to_string());
        next.id = taken.id.clone();

        let saved = save_new_plan(&ctx, next).await.unwrap();

        assert_ne!(saved.id, taken.id);
        assert_eq!(git(td.path(), &["rev-parse", &old_branch]), tip);
        let main = git(td.path(), &["rev-parse", "main"]);
        let branch = saved.branch.clone().unwrap();
        assert_eq!(branch, domain::own_plan_branch(&saved.id));
        assert_eq!(git(td.path(), &["rev-parse", &branch]), main);
        assert_eq!(saved.base_commit, Some(main));
        assert_eq!(ctx.store.plans().get(&saved.id).await.unwrap().goal, "- the next");
    }
}

/// The operator has merged the first Plan and deleted its branch.
#[tokio::test]
async fn a_plan_whose_id_is_taken_gets_another_one_and_leaves_no_branch() {
    let (td, ctx) = stub_ctx().await;
    let taken = domain::Plan::new("- the first".to_string());
    ctx.store.plans().create(taken.clone()).await.unwrap();
    let mut next = domain::Plan::new("- the next".to_string());
    next.id = taken.id.clone();

    let saved = save_new_plan(&ctx, next).await.unwrap();

    assert_ne!(saved.id, taken.id);
    assert_eq!(branches(td.path()), [saved.branch.unwrap()]);
    assert_eq!(ctx.store.plans().get(&taken.id).await.unwrap().goal, "- the first");
}
