//! Full round-trip validation wiring tests. Exercises the complete flow:
//! real git tempdir + store + integrate() with validation_commands set.
//!
//! Asserts the two critical outcomes:
//! - Passing commands: Tick written, Bundle is Merged.
//! - Failing commands: no Tick, integration branch reset, Bundle is IntegrationFailed.

#![allow(clippy::unwrap_used)]

use std::path::{Path, PathBuf};
use std::process::Command as StdCommand;
use std::sync::Arc;

use tempfile::TempDir;
use tokio::sync::Mutex as AsyncMutex;

use domain::{AcceptanceCriteria, Bundle, BundleStatus, Plan, Role, TargetKind, Work, WorkStatus};
use integrator::{IntegrationError, IntegratorConfig, IntegratorDeps, integrate};
use store::Store;

// ---------------------------------------------------------------------------
// Shared git helpers
// ---------------------------------------------------------------------------

fn git(path: &Path, args: &[&str]) {
    let out = StdCommand::new("git").arg("-C").arg(path).args(args).output().unwrap();
    assert!(
        out.status.success(),
        "git {:?} failed: {}",
        args,
        String::from_utf8_lossy(&out.stderr)
    );
}

fn git_capture(path: &Path, args: &[&str]) -> String {
    let out = StdCommand::new("git").arg("-C").arg(path).args(args).output().unwrap();
    assert!(out.status.success(), "git {:?} failed", args);
    String::from_utf8_lossy(&out.stdout).trim().to_string()
}

// ---------------------------------------------------------------------------
// Fixture
// ---------------------------------------------------------------------------

async fn setup(plan: &Plan) -> (TempDir, Store, PathBuf) {
    let dir = TempDir::new().unwrap();
    let path = dir.path().to_path_buf();

    git(&path, &["init", "-q", "-b", "main"]);
    git(&path, &["config", "user.email", "test@example.com"]);
    git(&path, &["config", "user.name", "Test"]);
    git(&path, &["config", "commit.gpgsign", "false"]);
    std::fs::write(path.join(".gitignore"), ".loopr/\n").unwrap();
    std::fs::write(path.join("README.md"), "initial\n").unwrap();
    git(&path, &["add", "-A"]);
    git(&path, &["commit", "-q", "-m", "initial", "--no-gpg-sign"]);

    let integ = format!("loopr/plan-{}", plan.id);
    git(&path, &["branch", &integ]);

    let loopr_dir = path.join(".loopr");
    std::fs::create_dir_all(&loopr_dir).unwrap();
    let store = Store::open(loopr_dir.to_str().unwrap()).await.unwrap();

    (dir, store, path)
}

fn sample_work(plan: &Plan) -> Work {
    let mut w = Work::new(plan.id.clone(), "implement feature".to_string());
    w.attempt_count = 1;
    w.status = WorkStatus::InReview;
    w.acceptance_criteria = AcceptanceCriteria::from_texts(vec!["feature works".to_string()]);
    w
}

fn create_bundle_branch(repo: &Path, plan: &Plan, branch: &str, file: &str, contents: &str) -> String {
    let integ = format!("loopr/plan-{}", plan.id);
    git(repo, &["checkout", "-q", "-b", branch, &integ]);
    std::fs::write(repo.join(file), contents).unwrap();
    git(repo, &["add", "-A"]);
    git(
        repo,
        &[
            "commit",
            "-q",
            "-m",
            &format!("bundle commit for {branch}"),
            "--no-gpg-sign",
        ],
    );
    let sha = git_capture(repo, &["rev-parse", "HEAD"]);
    git(repo, &["checkout", "-q", "main"]);
    sha
}

async fn persist_accepted_bundle(store: &Store, work: &Work, branch: &str, head: &str) -> Bundle {
    let mut b = Bundle::new(work.id.clone(), branch.to_string(), vec!["claim".to_string()]);
    b.head_commit = Some(head.to_string());
    b.paths = vec!["feature.rs".to_string()];
    store.bundles().create(b.clone()).await.unwrap();

    let current = store.bundles().get(&b.id).await.unwrap();
    let mut next = current.clone();
    next.transition(BundleStatus::Triaged, Role::Reactor).unwrap();
    store
        .bundles()
        .update(next.clone(), current.updated_at, Role::Reactor, TargetKind::Normal)
        .await
        .unwrap();

    let current = store.bundles().get(&b.id).await.unwrap();
    let mut next = current.clone();
    next.transition(BundleStatus::Reviewed, Role::Reviewer).unwrap();
    store
        .bundles()
        .update(next.clone(), current.updated_at, Role::Reviewer, TargetKind::Normal)
        .await
        .unwrap();

    let current = store.bundles().get(&b.id).await.unwrap();
    let mut next = current.clone();
    next.transition(BundleStatus::Accepted, Role::Reactor).unwrap();
    store
        .bundles()
        .update(next.clone(), current.updated_at, Role::Reactor, TargetKind::Normal)
        .await
        .unwrap();

    store.bundles().get(&b.id).await.unwrap()
}

fn deps_with_validation<'a>(
    store: &'a Store,
    target: &Path,
    commands: Vec<String>,
) -> IntegratorDeps<&'a Store, &'a Store, &'a Store> {
    IntegratorDeps {
        bundle_sink: store,
        works: store,
        ticks: store,
        config: IntegratorConfig {
            validation_commands: commands,
            ..IntegratorConfig::default()
        },
        target: target.to_path_buf(),
        git_lock: Arc::new(AsyncMutex::new(())),
    }
}

// ---------------------------------------------------------------------------
// Round-trip: passing validation → Tick written, Bundle Merged
// ---------------------------------------------------------------------------

#[tokio::test]
async fn passing_validation_produces_tick_and_merged_bundle() {
    let plan = Plan::new("ship".to_string());
    let (_dir, store, repo) = setup(&plan).await;
    store.plans().create(plan.clone()).await.unwrap();
    let work = sample_work(&plan);
    store.works().create(work.clone()).await.unwrap();

    let branch = format!("loopr/wk-{}-1", work.id);
    let head = create_bundle_branch(&repo, &plan, &branch, "feature.rs", "pub fn f() {}\n");
    let bundle = persist_accepted_bundle(&store, &work, &branch, &head).await;

    let deps = deps_with_validation(&store, &repo, vec!["true".to_string()]);
    let tick = integrate(std::slice::from_ref(&bundle), &plan, &deps).await.unwrap();

    assert_eq!(tick.plan_id, plan.id);

    let final_bundle = store.bundles().get(&bundle.id).await.unwrap();
    assert_eq!(final_bundle.status, BundleStatus::Merged);

    let ticks = store.ticks().list_by_plan_id(&plan.id).await.unwrap();
    assert_eq!(ticks.len(), 1);

    // Phase 12: the Integrator persists a CheckRun per validation command,
    // executor Integrator, on the green path too ("every Tick carries
    // executed proof" must be literally true).
    let check_runs = store.check_runs().list_by_bundle(&bundle.id).await.unwrap();
    assert_eq!(check_runs.len(), 1, "one CheckRun per validation command");
    assert_eq!(check_runs[0].command, "true");
    assert_eq!(check_runs[0].exit_code, 0);
    assert!(check_runs[0].passed());
    assert_eq!(check_runs[0].executor, Role::Integrator);

    store.close().await.unwrap();
}

// ---------------------------------------------------------------------------
// Round-trip: failing validation → no Tick, branch reset, Bundle IntegrationFailed
// ---------------------------------------------------------------------------

#[tokio::test]
async fn failing_validation_resets_branch_and_no_tick_written() {
    let plan = Plan::new("ship".to_string());
    let (_dir, store, repo) = setup(&plan).await;
    store.plans().create(plan.clone()).await.unwrap();
    let work = sample_work(&plan);
    store.works().create(work.clone()).await.unwrap();

    let branch = format!("loopr/wk-{}-1", work.id);
    let head = create_bundle_branch(&repo, &plan, &branch, "feature.rs", "pub fn f() {}\n");
    let bundle = persist_accepted_bundle(&store, &work, &branch, &head).await;

    let integ = format!("loopr/plan-{}", plan.id);
    let pre_sha = git_capture(&repo, &["rev-parse", &integ]);

    let deps = deps_with_validation(&store, &repo, vec!["false".to_string()]);
    let result = integrate(std::slice::from_ref(&bundle), &plan, &deps).await;

    match result {
        Err(IntegrationError::ValidationFailed {
            ref command, exit_code, ..
        }) => {
            assert_eq!(command, "false");
            assert_eq!(exit_code, Some(1));
        }
        other => panic!("expected ValidationFailed, got {other:?}"),
    }

    // Branch back at pre-merge SHA.
    let post_sha = git_capture(&repo, &["rev-parse", &integ]);
    assert_eq!(pre_sha, post_sha, "integration branch should be reset");

    // Bundle is IntegrationFailed.
    let final_bundle = store.bundles().get(&bundle.id).await.unwrap();
    assert_eq!(final_bundle.status, BundleStatus::IntegrationFailed);

    // No Tick.
    let ticks = store.ticks().list_by_plan_id(&plan.id).await.unwrap();
    assert!(ticks.is_empty(), "no Tick should exist after validation failure");

    // Phase 12: the red command's CheckRun is persisted too — evidence
    // survives even though the merge itself was rolled back.
    let check_runs = store.check_runs().list_by_bundle(&bundle.id).await.unwrap();
    assert_eq!(check_runs.len(), 1, "the failing command's CheckRun is persisted");
    assert_eq!(check_runs[0].command, "false");
    assert_eq!(check_runs[0].exit_code, 1);
    assert!(!check_runs[0].passed());
    assert_eq!(check_runs[0].executor, Role::Integrator);

    store.close().await.unwrap();
}

// ---------------------------------------------------------------------------
// Round-trip: first command passes, second fails → no Tick, rolled back
// ---------------------------------------------------------------------------

#[tokio::test]
async fn second_command_failure_rolls_back() {
    let plan = Plan::new("ship".to_string());
    let (_dir, store, repo) = setup(&plan).await;
    store.plans().create(plan.clone()).await.unwrap();
    let work = sample_work(&plan);
    store.works().create(work.clone()).await.unwrap();

    let branch = format!("loopr/wk-{}-1", work.id);
    let head = create_bundle_branch(&repo, &plan, &branch, "feature.rs", "pub fn f() {}\n");
    let bundle = persist_accepted_bundle(&store, &work, &branch, &head).await;

    let integ = format!("loopr/plan-{}", plan.id);
    let pre_sha = git_capture(&repo, &["rev-parse", &integ]);

    let deps = deps_with_validation(&store, &repo, vec!["true".to_string(), "false".to_string()]);
    let result = integrate(std::slice::from_ref(&bundle), &plan, &deps).await;

    match result {
        Err(IntegrationError::ValidationFailed { ref command, .. }) => {
            assert_eq!(command, "false");
        }
        other => panic!("expected ValidationFailed, got {other:?}"),
    }

    let post_sha = git_capture(&repo, &["rev-parse", &integ]);
    assert_eq!(pre_sha, post_sha);

    let ticks = store.ticks().list_by_plan_id(&plan.id).await.unwrap();
    assert!(ticks.is_empty());

    // Phase 12: both commands ran (the first passed, the second failed),
    // so both get a persisted CheckRun — the passing prefix's evidence is
    // not discarded just because the sequence ultimately failed.
    let check_runs = store.check_runs().list_by_bundle(&bundle.id).await.unwrap();
    assert_eq!(check_runs.len(), 2, "both executed commands persist a CheckRun");
    let mut by_command: Vec<(&str, i32)> = check_runs.iter().map(|c| (c.command.as_str(), c.exit_code)).collect();
    by_command.sort();
    assert_eq!(by_command, vec![("false", 1), ("true", 0)]);

    store.close().await.unwrap();
}

// ---------------------------------------------------------------------------
// Environment of the validation commands
// ---------------------------------------------------------------------------

#[tokio::test]
async fn validation_env_lacks_the_removed_variables_and_keeps_the_others() {
    // SAFETY: no other test of this binary reads or writes this variable.
    unsafe { std::env::set_var("ANTHROPIC_API_KEY", "not-a-key") };
    let plan = Plan::new("ship".to_string());
    let (_dir, store, repo) = setup(&plan).await;
    store.plans().create(plan.clone()).await.unwrap();
    let work = sample_work(&plan);
    store.works().create(work.clone()).await.unwrap();
    let branch = format!("loopr/wk-{}-1", work.id);
    let head = create_bundle_branch(&repo, &plan, &branch, "feature.rs", "pub fn f() {}\n");
    let bundle = persist_accepted_bundle(&store, &work, &branch, &head).await;

    // Names only: the other values are the ones of whoever runs the test.
    let deps = deps_with_validation(&store, &repo, vec!["env | cut -d= -f1".to_string()]);
    integrate(std::slice::from_ref(&bundle), &plan, &deps).await.unwrap();

    let runs = store.check_runs().list_by_bundle(&bundle.id).await.unwrap();
    let names: Vec<&str> = runs[0].output_excerpt.lines().collect();
    assert!(names.contains(&"PATH"), "{names:?}");
    assert!(!names.contains(&"ANTHROPIC_API_KEY"), "{names:?}");
}

// ---------------------------------------------------------------------------
// A Bundle that declares that no change is needed
// ---------------------------------------------------------------------------

/// Store an accepted Bundle without a commit, as `done` makes it.
async fn accepted_without_a_commit(store: &Store, plan: &Plan, reason: Option<&str>, status: BundleStatus) -> Bundle {
    store.plans().create(plan.clone()).await.unwrap();
    let work = sample_work(plan);
    store.works().create(work.clone()).await.unwrap();
    let mut bundle = Bundle::new(work.id.clone(), format!("loopr/wk-{}-1", work.id), Vec::new());
    bundle.noop_reason = reason.map(str::to_string);
    bundle.status = status;
    store.bundles().create(bundle.clone()).await.unwrap();
    bundle
}

#[tokio::test]
async fn a_bundle_without_a_change_is_validated_and_gets_a_tick_without_a_merge() {
    // `Integrating` is what a crash leaves behind.
    for status in [BundleStatus::Accepted, BundleStatus::Integrating] {
        let plan = Plan::new("ship".to_string());
        let (_dir, store, repo) = setup(&plan).await;
        let bundle = accepted_without_a_commit(&store, &plan, Some("it is there"), status).await;
        let integ = format!("loopr/plan-{}", plan.id);
        let before = git_capture(&repo, &["rev-parse", &integ]);

        let deps = deps_with_validation(&store, &repo, vec!["true".to_string()]);
        let tick = integrate(std::slice::from_ref(&bundle), &plan, &deps).await.unwrap();

        assert_eq!((&tick.sha, &tick.merge_commits), (&before, &vec![before.clone()]));
        assert_eq!(git_capture(&repo, &["rev-parse", &integ]), before);
        assert_eq!(
            store.bundles().get(&bundle.id).await.unwrap().status,
            BundleStatus::Merged
        );
        let runs = store.check_runs().list_by_bundle(&bundle.id).await.unwrap();
        assert_eq!(runs.len(), 1);
        store.close().await.unwrap();
    }
}

#[tokio::test]
async fn a_bundle_without_a_change_fails_with_its_validation() {
    let plan = Plan::new("ship".to_string());
    let (_dir, store, repo) = setup(&plan).await;
    let bundle = accepted_without_a_commit(&store, &plan, Some("it is there"), BundleStatus::Accepted).await;
    let deps = deps_with_validation(&store, &repo, vec!["false".to_string()]);
    let error = integrate(std::slice::from_ref(&bundle), &plan, &deps)
        .await
        .unwrap_err();
    assert!(matches!(error, IntegrationError::ValidationFailed { .. }), "{error}");
    let status = store.bundles().get(&bundle.id).await.unwrap().status;
    assert_eq!(status, BundleStatus::IntegrationFailed);
    assert!(store.ticks().list_by_plan_id(&plan.id).await.unwrap().is_empty());
    store.close().await.unwrap();
}

#[tokio::test]
async fn a_bundle_that_lost_its_commit_is_refused() {
    let plan = Plan::new("ship".to_string());
    let (_dir, store, repo) = setup(&plan).await;
    let bundle = accepted_without_a_commit(&store, &plan, None, BundleStatus::Accepted).await;
    let deps = deps_with_validation(&store, &repo, vec!["true".to_string()]);
    let error = integrate(std::slice::from_ref(&bundle), &plan, &deps)
        .await
        .unwrap_err();
    assert!(error.to_string().contains("has no head_commit"), "{error}");
    assert!(store.ticks().list_by_plan_id(&plan.id).await.unwrap().is_empty());
    store.close().await.unwrap();
}
