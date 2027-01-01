//! Tests for `daemon::startup::reconcile`.
//!
//! Exercises the three dispositional branches (terminal → cleanup, orphan →
//! log, non-terminal → carry forward) plus the foreign-branch skip. Uses a
//! real `Store` opened on a tempdir and a real `git init`'d repo so the
//! `worktree::list` + `Work` round-trip runs end-to-end.

#![allow(clippy::unwrap_used)]

use std::path::Path;
use std::sync::Arc;

use domain::{Bundle, BundleStatus, PlanId, Work, WorkId, WorkStatus};
use llm::ScriptedLlm;
use store::Store;
use telemetry::digest::process::ProcessSnapshot;
use telemetry::{ProcessId, SessionId};
use tools::SandboxMode;

use super::*;

/// Initialize a fresh git repo at `path` with a single seed commit. GPG
/// signing is disabled so the test is hermetic.
fn seed_repo(path: &Path) {
    for args in [
        &["init", "-q", "--initial-branch=main"][..],
        &["config", "user.email", "test@example.com"][..],
        &["config", "user.name", "Test"][..],
        &["config", "commit.gpgsign", "false"][..],
        &["config", "tag.gpgsign", "false"][..],
        &["commit", "-q", "--allow-empty", "-m", "init"][..],
    ] {
        let out = std::process::Command::new("git")
            .current_dir(path)
            .env("LC_ALL", "C")
            .args(args)
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "git {args:?} failed: {}",
            String::from_utf8_lossy(&out.stderr)
        );
    }
}

fn resolve_head(path: &Path) -> String {
    let out = std::process::Command::new("git")
        .current_dir(path)
        .env("LC_ALL", "C")
        .args(["rev-parse", "HEAD"])
        .output()
        .unwrap();
    String::from_utf8_lossy(&out.stdout).trim().to_string()
}

/// Set up: tempdir/repo with a seed commit and an opened Store. Returns
/// the tempdir (caller keeps alive), the repo path, and the store.
async fn setup() -> (tempfile::TempDir, std::path::PathBuf, Store) {
    let tmp = tempfile::tempdir().unwrap();
    let repo = tmp.path().join("repo");
    std::fs::create_dir(&repo).unwrap();
    seed_repo(&repo);
    let store = Store::open(&repo).await.unwrap();
    (tmp, repo, store)
}

#[tokio::test]
async fn reconcile_on_empty_target_is_noop() {
    let (_tmp, repo, store) = setup().await;
    let report = sweep_worktrees(&repo, &store).await.unwrap();
    assert_eq!(report, ReconcileReport::default());
}

#[tokio::test]
async fn reconcile_cleans_terminal_done_worktree_and_deletes_branch() {
    let (_tmp, repo, store) = setup().await;
    let sha = resolve_head(&repo);
    let wt_root = repo.join(".loopr").join("worktrees");

    // Create a worktree, persist a Work in `Done` state with the same id.
    let wt = worktree::Worktree::create(&repo, &wt_root, domain::WorkId::new(), 1, &sha).unwrap();
    let work_id = wt.work_id().clone();
    let branch = wt.branch().to_string();
    let path = wt.path().to_path_buf();
    // Drop the handle WITHOUT cleanup so the worktree survives for
    // reconcile to find — but we need branch alive too. Use cleanup() (keeps
    // branch) and then... no, cleanup removes the worktree. We need the
    // worktree to survive. Forget the handle to suppress Drop-cleanup.
    std::mem::forget(wt);

    let plan_id = PlanId::new();
    let mut work = Work::new(plan_id, "title".into());
    work.id = work_id.clone();
    // Drive Work directly to terminal Done (test-only shortcut; production
    // code uses `Work::transition` which the FSM enforces).
    work.status = WorkStatus::Done;
    store.works().create(work).await.unwrap();

    let report = sweep_worktrees(&repo, &store).await.unwrap();
    assert_eq!(report.cleaned, 1, "terminal Done worktree should be cleaned");
    assert_eq!(report.orphans_logged, 0);
    assert_eq!(report.carried_forward, 0);

    assert!(!path.exists(), "worktree dir should be gone");

    // Branch should be deleted because status was Done.
    let out = std::process::Command::new("git")
        .current_dir(&repo)
        .env("LC_ALL", "C")
        .args(["branch", "--list", &branch])
        .output()
        .unwrap();
    assert!(
        String::from_utf8_lossy(&out.stdout).trim().is_empty(),
        "Done → branch should be deleted"
    );
}

/// A killed review cannot remove its own checkout, and it has no branch by which
/// the sweep could find it.
#[tokio::test]
async fn reconcile_removes_the_checkout_of_a_killed_review() {
    let (_tmp, repo, store) = setup().await;
    let root = repo.join(".loopr").join("worktrees");
    let detached = |name: String| {
        let path = root.join(name);
        let args = ["worktree", "add", "-q", "--detach", path.to_str().unwrap()];
        let out = std::process::Command::new("git").current_dir(&repo).args(args).output();
        assert!(out.unwrap().status.success());
        path
    };
    let killed = detached(format!("{}-1-review", WorkId::new()));
    let mine = detached("my-review".to_string());
    sweep_worktrees(&repo, &store).await.unwrap();
    assert!(!killed.exists());
    assert!(mine.exists(), "it does not belong to an attempt");
}

/// Also in a target that has no worktree.
#[tokio::test]
async fn reconcile_removes_the_checkouts_of_a_killed_audit() {
    let (_tmp, repo, store) = setup().await;
    let left = repo.join(".loopr/audits/ad-abc12-0123/new");
    std::fs::create_dir_all(&left).unwrap();
    sweep_worktrees(&repo, &store).await.unwrap();
    assert!(!repo.join(".loopr/audits/ad-abc12-0123").exists());
}

/// Phase 19 (`docs/design/2026-07-11-verified-swarm.md`): break-to-prove
/// the "not only Done" extension. Before this phase, `sweep_worktrees`
/// removed the worktree dir for ANY terminal status but only deleted the
/// git branch when `status == Done` — an `Abandoned` Work (e.g. the
/// Director giving up on a Work stuck in `Blocked` after an
/// `IntegrationFailed` Bundle) left a dead `loopr/wk-*` branch behind
/// forever. This asserts the branch is now gone too.
#[tokio::test]
async fn reconcile_deletes_branch_for_abandoned_not_only_done() {
    let (_tmp, repo, store) = setup().await;
    let sha = resolve_head(&repo);
    let wt_root = repo.join(".loopr").join("worktrees");

    let wt = worktree::Worktree::create(&repo, &wt_root, domain::WorkId::new(), 1, &sha).unwrap();
    let work_id = wt.work_id().clone();
    let branch = wt.branch().to_string();
    let path = wt.path().to_path_buf();
    std::mem::forget(wt);

    let plan_id = PlanId::new();
    let mut work = Work::new(plan_id, "title".into());
    work.id = work_id.clone();
    // Test-only shortcut (direct field set, bypassing `Work::transition`),
    // matching the pattern already used for the Done case above.
    work.status = WorkStatus::Abandoned;
    store.works().create(work).await.unwrap();

    let report = sweep_worktrees(&repo, &store).await.unwrap();
    assert_eq!(report.cleaned, 1, "terminal Abandoned worktree should be cleaned");

    assert!(!path.exists(), "Abandoned worktree dir should be gone");

    let out = std::process::Command::new("git")
        .current_dir(&repo)
        .env("LC_ALL", "C")
        .args(["branch", "--list", &branch])
        .output()
        .unwrap();
    assert!(
        String::from_utf8_lossy(&out.stdout).trim().is_empty(),
        "Abandoned → branch should ALSO be deleted, not just Done"
    );
}

#[tokio::test]
async fn reconcile_carries_forward_non_terminal_worktree() {
    let (_tmp, repo, store) = setup().await;
    let sha = resolve_head(&repo);
    let wt_root = repo.join(".loopr").join("worktrees");

    let wt = worktree::Worktree::create(&repo, &wt_root, domain::WorkId::new(), 1, &sha).unwrap();
    let work_id = wt.work_id().clone();
    let path = wt.path().to_path_buf();
    std::mem::forget(wt);

    let plan_id = PlanId::new();
    let mut work = Work::new(plan_id, "title".into());
    work.id = work_id.clone();
    // InProgress is non-terminal.
    work.status = WorkStatus::InProgress;
    store.works().create(work).await.unwrap();

    let report = sweep_worktrees(&repo, &store).await.unwrap();
    assert_eq!(report.cleaned, 0);
    assert_eq!(report.carried_forward, 1);
    assert!(path.exists(), "non-terminal worktree must survive reconcile");
}

#[tokio::test]
async fn reconcile_logs_orphan_when_store_has_no_work_record() {
    let (_tmp, repo, store) = setup().await;
    let sha = resolve_head(&repo);
    let wt_root = repo.join(".loopr").join("worktrees");

    let wt = worktree::Worktree::create(&repo, &wt_root, domain::WorkId::new(), 1, &sha).unwrap();
    let path = wt.path().to_path_buf();
    std::mem::forget(wt);

    // NOTE: no Work record created in store → orphan.
    let report = sweep_worktrees(&repo, &store).await.unwrap();
    assert_eq!(report.orphans_logged, 1);
    assert_eq!(report.cleaned, 0);
    assert_eq!(report.carried_forward, 0);
    assert!(path.exists(), "orphan worktree must be left alone for human review");
}

#[tokio::test]
async fn reconcile_skips_foreign_branch_under_worktree_root() {
    let (_tmp, repo, store) = setup().await;
    let sha = resolve_head(&repo);
    let wt_root = repo.join(".loopr").join("worktrees");
    std::fs::create_dir_all(&wt_root).unwrap();

    // A human-created worktree living under our root with a non-loopr branch.
    let foreign_path = wt_root.join("human-experiment");
    let status = std::process::Command::new("git")
        .current_dir(&repo)
        .env("LC_ALL", "C")
        .args([
            "worktree",
            "add",
            foreign_path.to_str().unwrap(),
            "-b",
            "feature/user-thing",
            &sha,
        ])
        .status()
        .unwrap();
    assert!(status.success());

    let report = sweep_worktrees(&repo, &store).await.unwrap();
    assert_eq!(report.foreign_skipped, 1);
    assert_eq!(report.cleaned, 0);
    assert!(foreign_path.exists(), "foreign worktree must NOT be cleaned");
}

// ---------- check_legacy_runs_dir ----------

#[test]
fn check_legacy_runs_dir_fresh_target_returns_false() {
    let td = tempfile::TempDir::new().unwrap();
    std::fs::create_dir_all(td.path().join(".loopr")).unwrap();
    assert!(!check_legacy_runs_dir(td.path()));
}

#[test]
fn check_legacy_runs_dir_absent_loopr_returns_false() {
    let td = tempfile::TempDir::new().unwrap();
    // No `.loopr/` at all.
    assert!(!check_legacy_runs_dir(td.path()));
}

#[test]
fn check_legacy_runs_dir_present_returns_true() {
    let td = tempfile::TempDir::new().unwrap();
    std::fs::create_dir_all(td.path().join(".loopr").join("runs")).unwrap();
    assert!(check_legacy_runs_dir(td.path()));
}

#[test]
fn check_legacy_runs_dir_file_at_runs_path_returns_false() {
    // If a plain file happens to sit at `.loopr/runs` (unusual but not
    // impossible) the detector should not treat it as legacy state.
    let td = tempfile::TempDir::new().unwrap();
    std::fs::create_dir_all(td.path().join(".loopr")).unwrap();
    std::fs::write(td.path().join(".loopr").join("runs"), b"").unwrap();
    assert!(!check_legacy_runs_dir(td.path()));
}

// ---------- sweep_bundles cold-boot re-drive (2026-05-31 seam doc, Phase 2) ----------

/// Build a `DaemonContext` on a seeded git repo with a `ScriptedLlm`. Mirrors
/// `tests/director_stuck_states.rs::build_test_context`, but in-crate so the
/// private `sweep_bundles` is reachable via `super::*`.
async fn build_ctx(target: &Path) -> Arc<DaemonContext<ScriptedLlm>> {
    let llm = ScriptedLlm::new();
    let session_id = SessionId::parse("20260531-000000").unwrap();
    let process_id = ProcessId::parse("pc-swp001").unwrap();
    let mut config = crate::config::Config::default();
    config.tools.sandbox = SandboxMode::Off;
    // Phase 12: this fixture is not exercising validation semantics; opt
    // out of the require-validation-by-default startup gate.
    config.integrator.require_validation = false;
    let snapshot = Arc::new(std::sync::Mutex::new(ProcessSnapshot::new("test-sweep-model")));
    let trace = crate::daemon::context::calls::trace_for_test(target);
    crate::daemon::build_context(
        target.to_path_buf(),
        session_id,
        "-test-sweep".to_string(),
        process_id,
        0,
        llm,
        config,
        false,
        snapshot,
        trace,
    )
    .await
    .unwrap()
}

/// Phase 4 (closing Phase 3's deferred cap-validation wiring): a negative
/// `budgets.per-work-cost-usd` must abort daemon startup with a typed
/// error, not silently saturate the `(cap * 1e6) as u64` cast to 0 at
/// the per-Work runtime brake. `ImplementerConfig::validate()` (Phase 3,
/// `agents::config`) already rejects the value; this test proves it is
/// actually wired into loopr's config-load path
/// (`daemon::build_context`), not just exercised by the agents crate's
/// own unit test.
#[tokio::test]
async fn build_context_rejects_negative_per_work_cost_cap() {
    let tmp = tempfile::tempdir().unwrap();
    let repo = tmp.path().join("repo");
    std::fs::create_dir(&repo).unwrap();
    seed_repo(&repo);

    let llm = ScriptedLlm::new();
    let session_id = SessionId::parse("20260712-000000").unwrap();
    let process_id = ProcessId::parse("pc-negcap").unwrap();
    let mut config = crate::config::Config::default();
    config.tools.sandbox = SandboxMode::Off;
    config.integrator.require_validation = false;
    config.budgets.per_work_cost_usd = Some(-1.0);
    let snapshot = Arc::new(std::sync::Mutex::new(ProcessSnapshot::new("test-negcap-model")));

    let trace = crate::daemon::context::calls::trace_for_test(&repo);
    let result = crate::daemon::build_context(
        repo,
        session_id,
        "-test-negcap".to_string(),
        process_id,
        0,
        llm,
        config,
        false,
        snapshot,
        trace,
    )
    .await;
    // `DaemonContext<L>` has no `Debug` impl (it holds live task pools /
    // sockets), so `expect_err` (which requires `T: Debug` for its own
    // panic message on the Ok branch) doesn't apply — match instead.
    let err = match result {
        Err(e) => e,
        Ok(_) => panic!("a negative per-work cost cap must fail daemon startup, not silently saturate to 0"),
    };

    match err {
        crate::error::LooprError::DaemonStartup(msg) => {
            assert!(
                msg.contains("agents.implementer config"),
                "expected the wrapped ImplementerConfig::validate() error, got: {msg}"
            );
        }
        other => panic!("expected LooprError::DaemonStartup, got: {other:?}"),
    }
}

/// A NaN cap is rejected the same way as a negative one — `validate()`
/// treats "not finite" and "negative" as the same error class.
#[tokio::test]
async fn build_context_rejects_nan_per_work_cost_cap() {
    let tmp = tempfile::tempdir().unwrap();
    let repo = tmp.path().join("repo");
    std::fs::create_dir(&repo).unwrap();
    seed_repo(&repo);

    let llm = ScriptedLlm::new();
    let session_id = SessionId::parse("20260712-000001").unwrap();
    let process_id = ProcessId::parse("pc-nancap").unwrap();
    let mut config = crate::config::Config::default();
    config.tools.sandbox = SandboxMode::Off;
    config.integrator.require_validation = false;
    config.budgets.per_work_cost_usd = Some(f64::NAN);
    let snapshot = Arc::new(std::sync::Mutex::new(ProcessSnapshot::new("test-nancap-model")));

    let trace = crate::daemon::context::calls::trace_for_test(&repo);
    let result = crate::daemon::build_context(
        repo,
        session_id,
        "-test-nancap".to_string(),
        process_id,
        0,
        llm,
        config,
        false,
        snapshot,
        trace,
    )
    .await;
    let err = match result {
        Err(e) => e,
        Ok(_) => panic!("a NaN per-work cost cap must fail daemon startup"),
    };

    assert!(matches!(err, crate::error::LooprError::DaemonStartup(_)));
}

fn seed_bundle(status: BundleStatus) -> Bundle {
    let mut b = Bundle::new(WorkId::new(), "loopr/wk-x-1".to_string(), vec!["claim".to_string()]);
    // Direct status set is a test-only shortcut: terminal statuses like
    // Merged are not reachable from Proposed via a single FSM edge.
    b.status = status;
    b
}

/// Cold-boot crash recovery: `sweep_bundles` must re-drive every stranded
/// non-terminal Bundle to its next stage (Proposed/Triaged -> reviewer,
/// Accepted/Integrating -> integrator) and count terminal Bundles without
/// re-driving them. A regression here silently strands the pipeline after a
/// daemon restart. `shutting_down` is set first so the spawned reviewer/
/// integrator task bodies short-circuit at entry (the documented defensive
/// guard), keeping the test deterministic and free of background work while
/// `sweep_bundles` still records its routing counters.
#[tokio::test]
async fn sweep_bundles_redrives_stranded_and_counts_terminal_on_cold_boot() {
    let tmp = tempfile::tempdir().unwrap();
    let repo = tmp.path().join("repo");
    std::fs::create_dir(&repo).unwrap();
    seed_repo(&repo);
    let ctx = build_ctx(&repo).await;

    // Make every spawned task body no-op at entry.
    ctx.shutting_down.store(true, std::sync::atomic::Ordering::Relaxed);

    for status in [
        BundleStatus::Triaged,  // -> reviewer requeue
        BundleStatus::Accepted, // -> integrator requeue
        BundleStatus::Merged,   // -> terminal count
        BundleStatus::Rejected, // -> terminal count
    ] {
        ctx.store.bundles().create(seed_bundle(status)).await.unwrap();
    }

    let mut report = ReconcileReport::default();
    let bundles = scan_bundles(&ctx.store, &mut report).await;
    requeue_bundles(&ctx, bundles, &mut report).await;

    assert_eq!(report.reviewers_requeued, 1, "Triaged bundle re-driven to reviewer");
    assert_eq!(
        report.integrators_requeued, 1,
        "Accepted bundle re-driven to integrator"
    );
    assert_eq!(report.bundles_terminal, 2, "Merged + Rejected counted as terminal");

    // Drain the (no-op) spawned task pools so nothing leaks past the test.
    ctx.reviewer_tasks.lock().await.shutdown().await;
    ctx.integrator_tasks.lock().await.shutdown().await;
}

/// The error of a daemon that starts with this config.
async fn refusal(customize: impl FnOnce(&mut crate::config::Config)) -> String {
    let tmp = tempfile::tempdir().unwrap();
    let result = start_in(tmp.path(), customize).await;
    result.err().expect("the config fails daemon startup").to_string()
}

/// Start a daemon in a new repo under `dir`.
async fn start_in(
    dir: &Path,
    customize: impl FnOnce(&mut crate::config::Config),
) -> Result<Arc<DaemonContext<ScriptedLlm>>, crate::error::LooprError> {
    let repo = dir.join("repo");
    std::fs::create_dir(&repo).unwrap();
    seed_repo(&repo);
    let mut config = crate::config::Config::default();
    config.tools.sandbox = SandboxMode::Off;
    config.integrator.require_validation = false;
    customize(&mut config);
    let trace = crate::daemon::context::calls::trace_for_test(&repo);
    crate::daemon::build_context(
        repo,
        SessionId::parse("20261226-000000").unwrap(),
        "-test-nobreaks".to_string(),
        ProcessId::parse("pc-zerobk").unwrap(),
        0,
        ScriptedLlm::new(),
        config,
        false,
        Arc::new(std::sync::Mutex::new(ProcessSnapshot::new("test-model"))),
        trace,
    )
    .await
}

/// Codex was on by default before, so a config from then can count on it.
#[tokio::test]
async fn a_codex_key_without_codex_brings_a_warning_at_the_start() {
    type Change = fn(&mut crate::config::Config);
    let home: Change = |config| config.audit.codex_home = Some("/tmp/none".into());
    // Also with the word that is the default.
    let program: Change = |config| config.audit.codex_program = Some("codex".into());
    let nothing: Change = |_| {};
    let switched_on: Change = |config| {
        config.audit.codex_home = Some("/tmp/none".into());
        config.audit.reviewers.push("codex".to_string());
    };
    for (change, key) in [
        (home, Some("audit.codex-home is set")),
        (program, Some("audit.codex-program is set")),
        (nothing, None),
        (switched_on, None),
    ] {
        let tmp = tempfile::tempdir().unwrap();
        let log = tmp.path().join("log");
        let writer = std::sync::Mutex::new(std::fs::File::create(&log).unwrap());
        let subscriber = tracing_subscriber::fmt().with_writer(writer).with_ansi(false).finish();
        telemetry::ensure_global_interested_default();
        let guard = tracing::subscriber::set_default(subscriber);
        start_in(tmp.path(), change).await.unwrap();
        drop(guard);
        let log = std::fs::read_to_string(log).unwrap();
        let said = log
            .lines()
            .find(|line| line.contains("WARN") && line.contains("has no effect"));
        assert_eq!(said.is_some(), key.is_some(), "{log}");
        let words = "`codex` is not in audit.reviewers";
        assert!(
            key.is_none_or(|key| said.unwrap().contains(key) && log.contains(words)),
            "{log}"
        );
    }
}

#[tokio::test]
async fn build_context_rejects_a_zero_break_limit() {
    let err = refusal(|config| config.agents.reviewer.breaks_max = 0).await;
    assert!(err.contains("agents.reviewer config: breaks-max"), "{err}");
}

#[tokio::test]
async fn build_context_rejects_a_limit_that_hides_the_failures() {
    let err = refusal(|config| config.agents.director.max_failure_chars = 0).await;
    assert!(err.contains("agents.director config: max-failure-chars"), "{err}");
}

/// The model that writes a change to the plan would check it.
#[tokio::test]
async fn build_context_rejects_changes_to_a_plan_that_nobody_else_checks() {
    let err = refusal(|config| {
        config.audit.max_amendments = Some(1);
        config.agents.director.model = config.audit.replacement.clone();
    })
    .await;
    assert!(err.contains("audit.max-amendments is 1"), "{err}");
}

/// Whoever applies a change reads it there, and not in the config.
#[tokio::test]
async fn the_daemon_has_the_settled_limit_of_changes_to_a_plan() {
    let tmp = tempfile::tempdir().unwrap();
    let repo = tmp.path().join("repo");
    std::fs::create_dir(&repo).unwrap();
    seed_repo(&repo);
    let ctx = build_ctx(&repo).await;
    assert_eq!(crate::config::Config::default().audit.max_amendments, None);
    let settled = Some(agents::auditor::DEFAULT_MAX_AMENDMENTS);
    assert_eq!(ctx.audit_config.max_amendments, settled);
}
