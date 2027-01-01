//! `integrate` in a target where git has loopr's records. Git is real, and so is
//! the store.

#![allow(clippy::unwrap_used)]

use std::os::unix::fs::PermissionsExt;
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
    config: IntegratorConfig,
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
            config: IntegratorConfig::default(),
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

    /// A commit on `branch` that has `path` as an entry of this mode, and nothing below it.
    fn commit_entry_on(&self, branch: &str, mode: &str, path: &str) -> String {
        let object = match mode {
            "160000" => git(self.repo(), &["rev-parse", "HEAD"]),
            _ => {
                let content = self.elsewhere.path().join("content");
                std::fs::write(&content, "elsewhere").unwrap();
                git(self.repo(), &["hash-object", "-w", content.to_str().unwrap()])
            }
        };
        // Never in the target itself, where it would take the place of the records.
        let checkout = self.elsewhere.path().join("checkout");
        git(
            self.repo(),
            &["worktree", "add", "-q", checkout.to_str().unwrap(), branch],
        );
        let entry = format!("{mode},{object},{path}");
        git(&checkout, &["update-index", "--add", "--cacheinfo", &entry]);
        git(&checkout, &["commit", "-q", "-m", path]);
        let commit = git(&checkout, &["rev-parse", "HEAD"]);
        git(
            self.repo(),
            &["worktree", "remove", "--force", checkout.to_str().unwrap()],
        );
        commit
    }

    /// A hook of the target that runs once: between the commands of loopr.
    fn once(&self, hook: &str, command: &str) {
        let path = self.repo().join(".git/hooks").join(hook);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, format!("#!/bin/sh\nrm -- \"$0\"\n{command}\n")).unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
    }

    fn records(&self) -> Option<String> {
        std::fs::read_to_string(works(self.repo())).ok()
    }

    fn tip(&self, branch: &str) -> String {
        git(self.repo(), &["rev-parse", branch])
    }

    async fn status(&self, bundle: &Bundle) -> BundleStatus {
        self.store.bundles().get(&bundle.id).await.unwrap().status
    }

    async fn integrate(&self) -> Result<domain::Tick, IntegrationError> {
        self.integrate_all(std::slice::from_ref(&self.bundle)).await
    }

    async fn integrate_all(&self, bundles: &[Bundle]) -> Result<domain::Tick, IntegrationError> {
        let deps = IntegratorDeps {
            bundle_sink: &self.store,
            works: &self.store,
            ticks: &self.store,
            config: self.config.clone(),
            target: self.repo().to_path_buf(),
            git_lock: Arc::new(Mutex::new(())),
        };
        integrate(bundles, &self.plan, &deps).await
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

// ---------- Something else in the place of the folder ----------

const FILE: &str = "100644";
const LINK: &str = "120000";
const SUBMODULE: &str = "160000";

/// Git ignores the records, so its merge would delete them to make room for the entry.
#[tokio::test]
async fn a_bundle_that_brings_no_folder_is_refused_and_the_records_stay() {
    for mode in [FILE, LINK, SUBMODULE] {
        for path in [".loopr", TASKSTORE_SUBPATH] {
            let mut case = Case::new().await;
            case.bundle.head_commit = Some(case.commit_entry_on(&case.bundle.branch_name, mode, path));
            let before = case.records();
            let refused = case.integrate().await.unwrap_err();
            assert_eq!(case.records(), before, "{mode} {path}");
            assert_eq!(refused.kind(), "records-in-git", "{mode} {path}: {refused}");
            let named = format!("The branch {} brings {path} as a file", case.bundle.branch_name);
            assert!(refused.to_string().contains(&named), "{refused}");
            assert_eq!(case.status(&case.bundle).await, BundleStatus::Accepted);
        }
    }
}

#[tokio::test]
async fn a_branch_of_the_plan_without_the_folder_is_refused() {
    for mode in [FILE, LINK, SUBMODULE] {
        let case = Case::new().await;
        case.commit_entry_on(&case.plan_branch(), mode, ".loopr");
        let before = case.records();
        let refused = case.integrate().await.unwrap_err();
        assert_eq!(case.records(), before, "{mode}");
        assert_eq!(refused.kind(), "records-in-git", "{mode}: {refused}");
        let named = format!("The branch {} has .loopr as a file", case.plan_branch());
        assert!(refused.to_string().contains(&named), "{refused}");
    }
}

// ---------- After the first look ----------

/// A rollback deletes what is in the index and not in the commit that it goes back to.
#[tokio::test]
async fn records_that_a_validation_stages_survive_the_rollback() {
    let stage = format!("git add --force {TASKSTORE_SUBPATH}/works.jsonl");
    for validation in [
        format!("{stage}; exit 1"),
        format!("{stage}; git commit -q -m records; exit 1"),
    ] {
        let mut case = Case::new().await;
        case.config.validation_commands = vec![validation.clone()];
        let (before, tip) = (case.records(), case.tip(&case.plan_branch()));
        let failed = case.integrate().await.unwrap_err();
        assert!(matches!(failed, IntegrationError::ValidationFailed { .. }), "{failed}");
        assert_eq!(case.records(), before, "{validation}");
        assert_eq!(case.tip(&case.plan_branch()), tip, "the merge is gone: {validation}");
        assert_eq!(git(case.repo(), &["status", "--porcelain"]), "", "{validation}");
        assert_eq!(case.status(&case.bundle).await, BundleStatus::IntegrationFailed);
    }
}

/// The Bundle began with the records, so a branch without that commit gets them by the merge.
#[tokio::test]
async fn a_branch_that_moves_after_the_first_look_is_looked_at_again() {
    let mut case = Case::new().await;
    let (plan, own) = (case.plan_branch(), case.bundle.branch_name.clone());
    let initial = case.tip(&plan);
    let with_records = case.commit_records_on(&plan);
    git(case.repo(), &["branch", "-f", &own, &with_records]);
    case.bundle.head_commit = Some(case.commit_on(&own, "feature.txt"));
    // The records leave git on the branch of the Plan.
    let untracked = git(
        case.repo(),
        &[
            "commit-tree",
            &format!("{initial}^{{tree}}"),
            "-p",
            &with_records,
            "-m",
            "untracked",
        ],
    );
    git(case.repo(), &["branch", "-f", &plan, &untracked]);
    case.once("post-checkout", &format!("git reset -q --hard {initial}"));

    let before = case.records();
    let refused = case.integrate().await.unwrap_err();
    assert_eq!(case.records(), before);
    assert_eq!(refused.kind(), "records-in-git", "{refused}");
    assert_eq!(case.tip(&plan), initial, "nothing was merged");
    assert_eq!(case.status(&case.bundle).await, BundleStatus::Integrating);

    // The branch is back, and the same Bundle is merged.
    git(case.repo(), &["reset", "-q", "--hard", &untracked]);
    case.bundle = case.store.bundles().get(&case.bundle.id).await.unwrap();
    case.integrate().await.unwrap();
    assert!(case.repo().join("feature.txt").exists());
    assert_eq!(case.records(), before);
    assert_eq!(case.status(&case.bundle).await, BundleStatus::Merged);
}

#[tokio::test]
async fn a_refusal_before_the_second_merge_takes_the_first_one_back() {
    let mut case = Case::new().await;
    case.config.allow_multi_bundle = true;
    let mut work = Work::new(case.plan.id.clone(), "ship more".to_string());
    (work.attempt_count, work.status) = (1, WorkStatus::InReview);
    let branch = format!("loopr/wk-{}-1", work.id);
    git(case.repo(), &["branch", &branch, "main"]);
    let mut second = Bundle::new(work.id.clone(), branch.clone(), Vec::new());
    second.status = BundleStatus::Accepted;
    second.head_commit = Some(case.commit_on(&branch, "more.txt"));
    case.store.works().create(work).await.unwrap();
    case.store.bundles().create(second.clone()).await.unwrap();
    case.once(
        "post-merge",
        &format!("git add --force {TASKSTORE_SUBPATH}/works.jsonl"),
    );

    let (before, tip) = (case.records(), case.tip(&case.plan_branch()));
    let bundles = [case.bundle.clone(), second];
    let refused = case.integrate_all(&bundles).await.unwrap_err();
    assert_eq!(refused.kind(), "records-in-git", "{refused}");
    assert_eq!(case.records(), before);
    assert_eq!(case.tip(&case.plan_branch()), tip, "the first merge is gone");
    let mut again = Vec::new();
    for bundle in &bundles {
        let bundle = case.store.bundles().get(&bundle.id).await.unwrap();
        assert_eq!(bundle.status, BundleStatus::Integrating);
        again.push(bundle);
    }
    case.integrate_all(&again).await.unwrap();
    assert!(case.repo().join("feature.txt").exists() && case.repo().join("more.txt").exists());
    assert_eq!(case.records(), before);
}
