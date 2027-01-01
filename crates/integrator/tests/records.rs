//! `integrate` in a target where git has loopr's records. Git is real, and so is
//! the store.

#![allow(clippy::unwrap_used)]

use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Arc;

use domain::{Bundle, BundleStatus, Plan, Work, WorkStatus};
use integrator::{IntegrationError, IntegratorConfig, IntegratorDeps, integrate};
use store::{Store, TASKSTORE_SUBPATH};
use tempfile::TempDir;
use tokio::sync::Mutex;
use worktree::RecordsPlace;

fn git(repo: &Path, args: &[&str]) -> String {
    let out = Command::new("git").arg("-C").arg(repo).args(args).output().unwrap();
    assert!(
        out.status.success(),
        "git {args:?}: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8_lossy(&out.stdout).trim().to_string()
}

fn works(repo: &Path) -> PathBuf {
    repo.join(TASKSTORE_SUBPATH).join("works.jsonl")
}

/// A Plan with one accepted Bundle. The target ignores the records, as after
/// `loopr init`.
struct Case {
    dir: TempDir,
    /// Where the commits are made that the target must not notice.
    elsewhere: TempDir,
    store: Store,
    plan: Plan,
    bundle: Bundle,
}

impl Case {
    async fn new() -> Self {
        let (dir, elsewhere) = (TempDir::new().unwrap(), TempDir::new().unwrap());
        let repo = dir.path();
        git(repo, &["init", "-q", "-b", "main"]);
        git(repo, &["config", "user.email", "test@example.com"]);
        git(repo, &["config", "user.name", "Test"]);
        git(repo, &["config", "commit.gpgsign", "false"]);
        git(repo, &["commit", "-q", "--allow-empty", "-m", "initial"]);
        worktree::ensure_loopr_excludes(repo).unwrap();

        let plan = Plan::new("ship".to_string());
        let mut work = Work::new(plan.id.clone(), "ship it".to_string());
        (work.attempt_count, work.status) = (1, WorkStatus::InReview);
        let branch = format!("loopr/wk-{}-1", work.id);
        let mut bundle = Bundle::new(work.id.clone(), branch.clone(), Vec::new());
        bundle.status = BundleStatus::Accepted;
        git(repo, &["branch", &format!("loopr/plan-{}", plan.id)]);
        git(repo, &["branch", &branch]);

        let store = Store::open(repo).await.unwrap();
        store.plans().create(plan.clone()).await.unwrap();
        store.works().create(work).await.unwrap();
        let mut case = Self {
            dir,
            elsewhere,
            store,
            plan,
            bundle,
        };
        case.bundle.head_commit = Some(case.commit_on(&branch, "feature.txt"));
        case.store.bundles().create(case.bundle.clone()).await.unwrap();
        case
    }

    fn repo(&self) -> &Path {
        self.dir.path()
    }

    fn plan_branch(&self) -> String {
        format!("loopr/plan-{}", self.plan.id)
    }

    /// A commit of `file` on `branch`, without a change in the target's own files.
    fn commit_on(&self, branch: &str, file: &str) -> String {
        let checkout = self.elsewhere.path().join("checkout");
        git(
            self.repo(),
            &["worktree", "add", "-q", checkout.to_str().unwrap(), branch],
        );
        std::fs::create_dir_all(checkout.join(file).parent().unwrap()).unwrap();
        std::fs::write(checkout.join(file), "old\n").unwrap();
        git(&checkout, &["add", "--force", file]);
        git(&checkout, &["commit", "-q", "-m", file]);
        let commit = git(&checkout, &["rev-parse", "HEAD"]);
        git(
            self.repo(),
            &["worktree", "remove", "--force", checkout.to_str().unwrap()],
        );
        commit
    }

    fn commit_records_on(&self, branch: &str) -> String {
        self.commit_on(branch, &format!("{TASKSTORE_SUBPATH}/works.jsonl"))
    }

    async fn integrate(&self) -> Result<domain::Tick, IntegrationError> {
        let deps = IntegratorDeps {
            bundle_sink: &self.store,
            works: &self.store,
            ticks: &self.store,
            config: IntegratorConfig::default(),
            target: self.repo().to_path_buf(),
            git_lock: Arc::new(Mutex::new(())),
        };
        integrate(std::slice::from_ref(&self.bundle), &self.plan, &deps).await
    }

    /// It is refused because of `expected`, and nothing was written.
    async fn is_refused(&self, expected: RecordsPlace) {
        let state = || {
            let refs = git(self.repo(), &["for-each-ref", "--format=%(refname) %(objectname)"]);
            let head = std::fs::read_to_string(self.repo().join(".git/HEAD")).unwrap();
            (refs, head, std::fs::read(works(self.repo())).ok())
        };
        let before = state();
        let refused = self.integrate().await.unwrap_err();
        assert!(
            matches!(&refused, IntegrationError::RecordsInGit { found, .. } if found.place == expected),
            "{refused}"
        );
        assert!(refused.to_string().contains("loopr merges nothing"), "{refused}");
        assert_eq!(refused.kind(), "records-in-git");
        assert_eq!(state(), before);
        let bundle = self.store.bundles().get(&self.bundle.id).await.unwrap();
        assert_eq!(bundle.status, BundleStatus::Accepted);
    }
}

#[tokio::test]
async fn records_in_the_index_are_refused_before_a_merge_is_aborted() {
    let case = Case::new().await;
    // One file that is as git has it: the abort below would delete it.
    git(
        case.repo(),
        &["add", "--force", &format!("{TASKSTORE_SUBPATH}/works.jsonl")],
    );
    // What a crash in the middle of a merge leaves. To abort it is a reset.
    let merge_head = case.repo().join(".git/MERGE_HEAD");
    std::fs::write(&merge_head, format!("{}\n", git(case.repo(), &["rev-parse", "HEAD"]))).unwrap();
    case.is_refused(RecordsPlace::Staged).await;
    assert!(merge_head.exists());
}

#[tokio::test]
async fn records_in_the_last_commit_are_refused() {
    let case = Case::new().await;
    git(case.repo(), &["add", "--force", TASKSTORE_SUBPATH]);
    git(case.repo(), &["commit", "-q", "-m", "records"]);
    git(case.repo(), &["rm", "-r", "-q", "--cached", TASKSTORE_SUBPATH]);
    case.is_refused(RecordsPlace::Revision("HEAD".to_string())).await;
}

#[tokio::test]
async fn records_in_the_branch_of_the_plan_are_refused() {
    let case = Case::new().await;
    case.commit_records_on(&case.plan_branch());
    case.is_refused(RecordsPlace::Revision(case.plan_branch())).await;
}

/// The name of the branch says more than the commit that is merged.
#[tokio::test]
async fn records_in_the_change_of_a_bundle_are_refused() {
    let mut case = Case::new().await;
    case.bundle.head_commit = Some(case.commit_records_on(&case.bundle.branch_name));
    case.is_refused(RecordsPlace::Change(case.bundle.branch_name.clone()))
        .await;
}

/// It began before the records left git, so its tree has them. Its merge writes none.
#[tokio::test]
async fn a_bundle_that_only_began_with_the_records_is_merged() {
    let mut case = Case::new().await;
    let (plan, bundle) = (case.plan_branch(), case.bundle.branch_name.clone());
    case.commit_records_on(&plan);
    git(case.repo(), &["branch", "-f", &bundle, &plan]);
    case.bundle.head_commit = Some(case.commit_on(&bundle, "feature.txt"));
    let checkout = case.elsewhere.path().join("checkout");
    git(
        case.repo(),
        &["worktree", "add", "-q", checkout.to_str().unwrap(), &plan],
    );
    git(&checkout, &["rm", "-r", "-q", "--cached", TASKSTORE_SUBPATH]);
    git(&checkout, &["commit", "-q", "-m", "untracked"]);
    git(
        case.repo(),
        &["worktree", "remove", "--force", checkout.to_str().unwrap()],
    );

    let before = std::fs::read(works(case.repo())).unwrap();
    case.integrate().await.unwrap();
    assert!(case.repo().join("feature.txt").exists());
    assert_eq!(std::fs::read(works(case.repo())).unwrap(), before);
}
