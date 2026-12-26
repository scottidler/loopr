#![allow(clippy::unwrap_used)]

use std::process::Command;
use std::sync::Arc;

use domain::{BundleStatus, Work, WorkStatus};
use store::Store;
use tempfile::TempDir;
use tokio::sync::Mutex;

use super::*;
use crate::integrate;

fn git(repo: &Path, args: &[&str]) -> String {
    let out = Command::new("git").arg("-C").arg(repo).args(args).output().unwrap();
    assert!(
        out.status.success(),
        "git {args:?}: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8_lossy(&out.stdout).trim().to_string()
}

fn commit_file(repo: &Path, name: &str) -> String {
    std::fs::write(repo.join(name), name).unwrap();
    git(repo, &["add", name]);
    git(repo, &["commit", "-q", "-m", name]);
    git(repo, &["rev-parse", "HEAD"])
}

/// A Plan on the branch `release`, and one Bundle of its Work's first attempt.
struct Rig {
    dir: TempDir,
    store: Store,
    plan: Plan,
    work: Work,
    bundle: Bundle,
}

impl Rig {
    async fn new() -> Self {
        let dir = TempDir::new().unwrap();
        let repo = dir.path();
        git(repo, &["init", "-q", "-b", "main"]);
        for (key, value) in [
            ("user.email", "t@example.com"),
            ("user.name", "t"),
            ("commit.gpgsign", "false"),
        ] {
            git(repo, &["config", key, value]);
        }
        std::fs::write(repo.join(".git/info/exclude"), ".loopr/\n").unwrap();
        commit_file(repo, "README");
        git(repo, &["branch", "release"]);

        let mut plan = Plan::new("- a goal".to_string());
        plan.branch = Some("release".to_string());
        let mut work = Work::new(plan.id.clone(), "a Work".to_string());
        (work.status, work.attempt_count) = (WorkStatus::InReview, 1);
        let branch = format!("loopr/wk-{}-1", work.id);
        git(repo, &["checkout", "-q", "-b", &branch, "release"]);
        let mut bundle = Bundle::new(work.id.clone(), branch, Vec::new());
        bundle.head_commit = Some(commit_file(repo, "feature"));
        bundle.status = BundleStatus::Integrating;
        git(repo, &["checkout", "-q", "main"]);

        let store = Store::open(repo).await.unwrap();
        store.works().create(work.clone()).await.unwrap();
        store.bundles().create(bundle.clone()).await.unwrap();
        Self {
            dir,
            store,
            plan,
            work,
            bundle,
        }
    }

    fn deps(&self) -> IntegratorDeps<&Store, &Store, &Store> {
        IntegratorDeps {
            bundle_sink: &self.store,
            works: &self.store,
            ticks: &self.store,
            config: IntegratorConfig::default(),
            target: self.dir.path().to_path_buf(),
            git_lock: Arc::new(Mutex::new(())),
        }
    }

    async fn landed(&self) -> Result<Landed, IntegrationError> {
        find_landed(&self.bundle, "release", self.dir.path(), &IntegratorConfig::default()).await
    }

    /// What `integrate` leaves on the branch when the daemon dies after it.
    fn merge(&self) -> String {
        let repo = self.dir.path();
        git(repo, &["checkout", "-q", "release"]);
        git(repo, &["merge", "-q", "--no-ff", "--no-edit", &self.bundle.branch_name]);
        let merge = git(repo, &["rev-parse", "HEAD"]);
        git(repo, &["checkout", "-q", "main"]);
        merge
    }
}

/// `main` is checked out all the time, so nothing is read from `HEAD`.
#[tokio::test]
async fn only_a_merge_of_this_bundle_on_the_branch_of_the_plan_counts() {
    let rig = Rig::new().await;
    let repo = rig.dir.path();
    assert_eq!(rig.landed().await.unwrap(), Landed::No);

    // The commit is on the branch, but no merge of this Bundle brought it.
    let head = rig.bundle.head_commit.clone().unwrap();
    git(repo, &["branch", "-f", "release", &head]);
    assert_eq!(rig.landed().await.unwrap(), Landed::No);
    git(repo, &["branch", "-f", "release", "main"]);

    let merge_commit = rig.merge();
    assert_eq!(rig.landed().await.unwrap(), Landed::At { merge_commit });

    git(repo, &["branch", "-D", "release"]);
    assert!(rig.landed().await.is_err(), "without the branch it cannot be told");
}

#[tokio::test]
async fn adopting_writes_the_tick_and_the_merged_bundle() {
    let rig = Rig::new().await;
    let merge = rig.merge();
    let tick = adopt(
        &rig.bundle,
        &rig.plan,
        "release".to_string(),
        merge.clone(),
        &rig.deps(),
    )
    .await
    .unwrap();
    assert_eq!((&tick.sha, &tick.merge_commits), (&merge, &vec![merge.clone()]));
    assert_eq!(tick.branch, "release");
    let bundle = rig.store.bundles().get(&rig.bundle.id).await.unwrap();
    assert_eq!(bundle.status, BundleStatus::Merged);
}

#[tokio::test]
async fn integrate_merges_into_the_branch_of_the_plan() {
    let rig = Rig::new().await;
    let tick = integrate(std::slice::from_ref(&rig.bundle), &rig.plan, &rig.deps())
        .await
        .unwrap();
    assert_eq!(tick.branch, "release");
    let repo = rig.dir.path();
    assert_eq!(git(repo, &["rev-parse", "release"]), tick.sha);
    assert_ne!(git(repo, &["rev-parse", "main"]), tick.sha);
}

/// Neither an attempt that is over nor one that failed and waits for its retry.
#[tokio::test]
async fn integrate_refuses_a_bundle_that_is_not_from_the_current_attempt() {
    for (status, attempt_count) in [(WorkStatus::InProgress, 2), (WorkStatus::Blocked, 1)] {
        let rig = Rig::new().await;
        let mut work = rig.work.clone();
        (work.status, work.attempt_count) = (status, attempt_count);
        let repo = rig.dir.path();
        let before = git(repo, &["rev-parse", "release"]);
        let elsewhere = TempDir::new().unwrap();
        let store = Store::open(elsewhere.path()).await.unwrap();
        store.works().create(work).await.unwrap();
        let deps = IntegratorDeps {
            bundle_sink: &rig.store,
            works: &store,
            ticks: &rig.store,
            config: IntegratorConfig::default(),
            target: repo.to_path_buf(),
            git_lock: Arc::new(Mutex::new(())),
        };
        let result = integrate(std::slice::from_ref(&rig.bundle), &rig.plan, &deps).await;
        assert!(
            matches!(result, Err(IntegrationError::NotCurrentAttempt { .. })),
            "{status}: {result:?}"
        );
        assert_eq!(git(repo, &["rev-parse", "release"]), before);
        let bundle = rig.store.bundles().get(&rig.bundle.id).await.unwrap();
        assert_eq!(bundle.status, BundleStatus::Integrating);
    }
}

#[tokio::test]
async fn a_plan_from_before_the_field_has_the_branch_it_had() {
    let rig = Rig::new().await;
    let old = Plan::new("- a goal".to_string());
    let mut config = IntegratorConfig::default();
    let branch = branch_of(&old, rig.dir.path(), &config).await.unwrap();
    assert_eq!(branch, format!("loopr/plan-{}", old.id));
    config.integration_branch = false;
    assert_eq!(branch_of(&old, rig.dir.path(), &config).await.unwrap(), "main");
    assert_eq!(branch_of(&rig.plan, rig.dir.path(), &config).await.unwrap(), "release");
}

#[test]
fn validation_reads_the_newest_run_of_every_command() {
    let bundle = Bundle::new(domain::WorkId::new(), "loopr/wk-wk-abcde-1".to_string(), Vec::new());
    let run = |command: &str, exit_code, executor, created_at| {
        let (id, work_id) = (bundle.id.clone(), bundle.work_id.clone());
        let empty = String::new();
        let mut run = CheckRun::new(
            id,
            work_id,
            command.to_string(),
            exit_code,
            empty.clone(),
            empty,
            executor,
            1,
        );
        run.created_at = created_at;
        run
    };
    let commands = ["build".to_string(), "test".to_string()];
    let runs = |test_exit, executor| {
        vec![
            run("build", 0, Role::Integrator, 1),
            run("test", 0, Role::Integrator, 1),
            run("test", test_exit, executor, 2),
        ]
    };
    let command = || "test".to_string();
    let of = |runs: &[CheckRun]| validation_of(runs, &commands);

    assert_eq!(of(&runs(0, Role::Integrator)), Validation::Green);
    assert_eq!(of(&runs(1, Role::Integrator)), Validation::Red { command: command() });
    // It timed out after an earlier green run.
    assert_eq!(
        of(&runs(NO_EXIT_CODE, Role::Integrator)),
        Validation::Unknown { command: command() }
    );
    // The Reviewer's runs are not about the merge.
    assert_eq!(of(&runs(1, Role::Reviewer)), Validation::Green);
    assert_eq!(
        of(&runs(0, Role::Integrator)[..1]),
        Validation::Unknown { command: command() }
    );
    assert_eq!(validation_of(&[], &[]), Validation::Green);
}
