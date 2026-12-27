#![allow(clippy::unwrap_used)]

use std::path::{Path, PathBuf};
use std::process::Command as StdCommand;
use std::sync::{Arc, Mutex};

use serde_json::{Value, json};
use tempfile::TempDir;

use context::{InlineContextBuilder, StateSummary};
use domain::{BundleId, PlanId, Work, WorkId};
use llm::{CallContext, LlmClient, asks};
use worktree::Worktree;

use self::model::Model;
use super::{AttemptStore, AttemptStoreError, Deps, ImplementerError, run_implementer};
use crate::attempt::AttemptFiles;
use crate::config::ImplementerConfig;
use crate::dispatch::{DispatchError, RealTools, ToolExecutor};

// ---------------------------------------------------------------------------
// Test scaffolding
// ---------------------------------------------------------------------------

pub(crate) mod model;

struct FakeTools;

impl ToolExecutor for FakeTools {
    async fn execute(
        &self,
        _tool_name: &str,
        _input: &serde_json::Value,
        _working_dir: &Path,
    ) -> Result<String, DispatchError> {
        Ok("ok".to_string())
    }
}

#[derive(Default)]
pub(crate) struct CollectingSink {
    pub(crate) persisted: Mutex<Vec<domain::Bundle>>,
}

impl AttemptStore for CollectingSink {
    async fn persist(&self, bundle: domain::Bundle) -> Result<BundleId, AttemptStoreError> {
        let id = bundle.id.clone();
        self.persisted.lock().unwrap().push(bundle);
        Ok(id)
    }

    async fn current_work(&self, _: &WorkId) -> Result<Work, AttemptStoreError> {
        unreachable!("no attempt here asks for a file")
    }

    async fn save_work(&self, _: Work, _: i64) -> Result<i64, store::WorkUpdateError> {
        unreachable!("no attempt here asks for a file")
    }
}

pub(crate) fn init_repo() -> (TempDir, PathBuf, String) {
    let dir = TempDir::new().unwrap();
    // The worktrees go beside it, and away with it.
    let path = dir.path().join("repo");
    std::fs::create_dir(&path).unwrap();
    run(&path, &["init", "-q", "-b", "main"]);
    run(&path, &["config", "user.email", "test@example.com"]);
    run(&path, &["config", "user.name", "Test"]);
    run(&path, &["config", "commit.gpgsign", "false"]);
    std::fs::write(path.join("README.md"), "initial\n").unwrap();
    run(&path, &["add", "-A"]);
    run(&path, &["commit", "-q", "-m", "initial", "--no-gpg-sign"]);
    let sha = run_capture(&path, &["rev-parse", "HEAD"]);
    (dir, path, sha)
}

pub(crate) fn run(path: &Path, args: &[&str]) {
    let out = StdCommand::new("git").arg("-C").arg(path).args(args).output().unwrap();
    assert!(
        out.status.success(),
        "git {:?} failed: {}",
        args,
        String::from_utf8_lossy(&out.stderr)
    );
}

pub(crate) fn run_capture(path: &Path, args: &[&str]) -> String {
    let out = StdCommand::new("git").arg("-C").arg(path).args(args).output().unwrap();
    assert!(out.status.success(), "git {:?} failed", args);
    String::from_utf8_lossy(&out.stdout).trim().to_string()
}

pub(crate) fn fake_worktree(repo_path: &Path, sha: &str, work_id: WorkId) -> Worktree {
    let worktree_root = repo_path.parent().unwrap().join("wts");
    std::fs::create_dir_all(&worktree_root).unwrap();
    Worktree::create(repo_path, &worktree_root, work_id, 1, sha).unwrap()
}

pub(crate) fn make_work() -> Work {
    Work::new(PlanId::new(), "ship a feature".to_string())
}

fn make_deps<L: LlmClient>(
    llm: L,
    config: ImplementerConfig,
) -> Deps<L, FakeTools, CollectingSink, InlineContextBuilder> {
    Deps {
        llm,
        tools: FakeTools,
        store: CollectingSink::default(),
        context: InlineContextBuilder::new(),
        config,
        tool_schemas: vec![],
        state: StateSummary::default(),
        run_id: None,
        path_deny_patterns: Vec::new(),
        phase: None,
    }
}

/// What an attempt does to files is not looked at here.
async fn attempt_files(worktree: &Worktree) -> AttemptFiles {
    AttemptFiles::begin(CallContext::default(), worktree).await
}

// ---------------------------------------------------------------------------
// Integration scenarios from the design doc, Phase 4.
// ---------------------------------------------------------------------------

#[tokio::test]
async fn happy_path_propose_bundle_on_first_call() {
    let (_dir, repo, base) = init_repo();
    let mut work = make_work();
    let wt = fake_worktree(&repo, &base, work.id.clone());

    // Finding 1: propose_bundle now rejects a propose with no new
    // commits. Make a dirty in-scope change so propose_bundle's staging
    // step commits it and HEAD advances past base.
    std::fs::write(wt.path().join("feature.rs"), "fn main() {}\n").unwrap();

    let llm = Model::of([asks([("propose_bundle", json!({"claims":["it compiles"]}))])]);
    let deps = make_deps(llm, ImplementerConfig::default());

    let bundle = run_implementer(&mut work, &wt, &deps, &mut attempt_files(&wt).await)
        .await
        .unwrap();
    assert_eq!(bundle.work_id, work.id);
    assert_eq!(bundle.claims, vec!["it compiles".to_string()]);
    assert!(!bundle.force_proposed);
    // Finding 4: base sha persisted so the reviewer can diff base..head.
    assert_eq!(bundle.base_commit.as_deref(), Some(base.as_str()));
    assert!(bundle.head_commit.is_some());
    assert_eq!(deps.store.persisted.lock().unwrap().len(), 1);
}

/// More than any of these attempts takes.
const ROUNDS: usize = 5;

#[tokio::test]
async fn force_propose_fires_at_iteration_cap() {
    // The model runs a tool forever but never proposes.
    // Need a bigger max_repeat_action so we don't escalate via the
    // repeat-action path before hitting the iteration cap.
    let (_dir, repo, base) = init_repo();
    let mut work = make_work();
    let wt = fake_worktree(&repo, &base, work.id.clone());

    // Make a tracked modification so force-propose has something to commit.
    std::fs::write(wt.path().join("README.md"), "modified\n").unwrap();

    let llm = Model::of((0..ROUNDS).map(|_| asks([("echo", json!({"arg":"a"}))])));
    let config = ImplementerConfig {
        max_iterations: 3,
        max_repeat_action: 100,
        ..ImplementerConfig::default()
    };
    let deps = make_deps(llm, config);

    let bundle = run_implementer(&mut work, &wt, &deps, &mut attempt_files(&wt).await)
        .await
        .unwrap();
    assert!(bundle.force_proposed, "force_proposed must be true on iteration-cap");
    assert_eq!(bundle.work_id, work.id);
    // A commit should have been made since we had a tracked modification.
    assert!(bundle.head_commit.is_some());
    // Finding 3: a force-proposed bundle must populate paths (the bundle
    // class most deserving scrutiny) so the reviewer's diff filter and
    // the integrator's collision detector see the change.
    assert_eq!(
        bundle.paths,
        vec!["README.md".to_string()],
        "force-propose paths from branch diff"
    );
    // Finding 4: base sha persisted for the reviewer's range diff.
    assert_eq!(bundle.base_commit.as_deref(), Some(base.as_str()));
    assert_eq!(deps.store.persisted.lock().unwrap().len(), 1);
    let reason = "iteration cap reached";
    assert_eq!(
        bundle.claims,
        [format!("force_proposed: {reason}, without propose_bundle")]
    );
    let commit = run_capture(wt.path(), &["log", "-1", "--format=%s"]);
    assert_eq!(commit, format!("force-propose: {reason}"));
}

#[tokio::test]
async fn force_propose_with_an_empty_net_diff_escalates_and_persists_nothing() {
    for revert in [false, true] {
        let (_dir, repo, base) = init_repo();
        let mut work = make_work();
        work.files = vec!["README.md".to_string()];
        let wt = fake_worktree(&repo, &base, work.id.clone());
        std::fs::write(wt.path().join("stray.txt"), "out of scope\n").unwrap();
        if revert {
            std::fs::write(wt.path().join("README.md"), "changed\n").unwrap();
            run(wt.path(), &["commit", "-q", "-am", "work", "--no-gpg-sign"]);
            run(wt.path(), &["revert", "--no-edit", "HEAD"]);
        }
        let config = ImplementerConfig {
            max_iterations: 1,
            ..ImplementerConfig::default()
        };
        let llm = Model::of((0..ROUNDS).map(|_| asks([("echo", json!({}))])));
        let deps = make_deps(llm, config);

        match run_implementer(&mut work, &wt, &deps, &mut attempt_files(&wt).await)
            .await
            .unwrap_err()
        {
            ImplementerError::EscalationNeeded { reason, .. } => assert!(
                reason.contains("no in-scope change against the base") && reason.contains("stray.txt"),
                "revert={revert}: {reason}"
            ),
            other => panic!("expected EscalationNeeded, got {other:?}"),
        }
        assert!(deps.store.persisted.lock().unwrap().is_empty(), "revert={revert}");
    }
}

#[tokio::test]
async fn need_help_escalates_and_leaves_the_edits_to_its_caller() {
    let (_dir, repo, base) = init_repo();
    let mut work = make_work();
    let wt = fake_worktree(&repo, &base, work.id.clone());
    std::fs::write(wt.path().join("README.md"), "partial\n").unwrap();

    let llm = Model::of([asks([("need_help", json!({"reason":"blocked on specs"}))])]);
    let deps = make_deps(llm, ImplementerConfig::default());

    let err = run_implementer(&mut work, &wt, &deps, &mut attempt_files(&wt).await)
        .await
        .unwrap_err();
    match err {
        ImplementerError::EscalationNeeded { reason, .. } => assert_eq!(reason, "blocked on specs"),
        other => panic!("expected EscalationNeeded, got {other:?}"),
    }
    assert_eq!(run_capture(wt.path(), &["rev-parse", "HEAD"]), base);
}

#[tokio::test]
async fn force_propose_guard_escalates_when_too_many_files() {
    let (_dir, repo, base) = init_repo();
    let mut work = make_work();
    let wt = fake_worktree(&repo, &base, work.id.clone());

    // First, seed the repo with 5 tracked files so we can modify
    // them later and hit the guard.
    for i in 0..5 {
        std::fs::write(wt.path().join(format!("f{i}.txt")), "v1\n").unwrap();
    }
    run(wt.path(), &["add", "-A"]);
    run(wt.path(), &["commit", "-q", "-m", "seed", "--no-gpg-sign"]);

    // Modify all 5.
    for i in 0..5 {
        std::fs::write(wt.path().join(format!("f{i}.txt")), "v2\n").unwrap();
    }

    let llm = Model::of((0..ROUNDS).map(|_| asks([("echo", json!({"arg":"a"}))])));
    let config = ImplementerConfig {
        max_iterations: 2,
        max_repeat_action: 100,
        max_force_propose_files: 2, // 5 modified > 2 → guard trips
        ..ImplementerConfig::default()
    };
    let deps = make_deps(llm, config);

    let err = run_implementer(&mut work, &wt, &deps, &mut attempt_files(&wt).await)
        .await
        .unwrap_err();
    match err {
        ImplementerError::EscalationNeeded { reason, .. } => {
            assert!(
                reason.contains("force-propose guard"),
                "unexpected escalation reason: {reason}"
            );
            assert!(reason.contains("5"), "should mention file count: {reason}");
        }
        other => panic!("expected EscalationNeeded, got {other:?}"),
    }
    // No Bundle persisted - guard trip MUST NOT write zombie records.
    assert!(
        deps.store.persisted.lock().unwrap().is_empty(),
        "guard trip must not persist any bundle"
    );
}

#[tokio::test]
async fn done_action_persists_noop_bundle() {
    let (_dir, repo, base) = init_repo();
    let mut work = make_work();
    let wt = fake_worktree(&repo, &base, work.id.clone());

    let llm = Model::of([asks([("done", json!({"message":"nothing to do"}))])]);
    let deps = make_deps(llm, ImplementerConfig::default());

    let bundle = run_implementer(&mut work, &wt, &deps, &mut attempt_files(&wt).await)
        .await
        .unwrap();
    assert_eq!(bundle.noop_reason, Some("nothing to do".to_string()));
    assert!(!bundle.force_proposed);
    assert_eq!(deps.store.persisted.lock().unwrap().len(), 1);
}

#[test]
fn over_work_budget_none_cap_never_trips() {
    assert_eq!(super::over_work_budget(None, u64::MAX), None);
}

#[test]
fn over_work_budget_under_cap_returns_none() {
    // cap $1.00 = 1_000_000 micros; spent half.
    assert_eq!(super::over_work_budget(Some(1.0), 500_000), None);
}

#[test]
fn over_work_budget_at_or_over_cap_returns_reason() {
    let reason = super::over_work_budget(Some(1.0), 1_000_000).expect("at cap trips");
    assert!(reason.contains("per-Work cost cap"), "got: {reason}");
    assert!(super::over_work_budget(Some(0.50), 600_000).is_some(), "over cap trips");
}

#[test]
fn over_work_budget_negative_cap_does_not_instantly_trip() {
    // Break-to-prove the cast fix: the old `(cap * 1e6) as u64` saturated a
    // negative cap to 0 micros, so `spent >= 0` was ALWAYS true and every
    // Work escalated on its first call. The guarded cast must not false-trip.
    assert_eq!(super::over_work_budget(Some(-1.0), 0), None);
    assert_eq!(super::over_work_budget(Some(-1.0), u64::MAX), None);
}

#[test]
fn over_work_budget_nan_cap_does_not_trip() {
    // NaN * 1e6 as u64 also saturates to 0 under the old code; guard it too.
    assert_eq!(super::over_work_budget(Some(f64::NAN), u64::MAX), None);
}

// ---------------------------------------------------------------------------
// Recorded runs. RealTools, so the bash result JSON is the production shape.
// ---------------------------------------------------------------------------

/// A tool that the model asks for: its name and input.
pub(crate) type Tool = (&'static str, Value);

pub(crate) fn write(path: &str) -> Tool {
    ("write", json!({ "path": path, "content": "new\n" }))
}

pub(crate) fn propose() -> Tool {
    ("propose_bundle", json!({ "claims": ["it works"] }))
}

pub(crate) fn bash(command: &str) -> Tool {
    ("bash", json!({ "command": command }))
}

pub(crate) fn real_tools() -> RealTools {
    RealTools::new(
        Arc::new(tools::LaneRouter::new(tools::SandboxMode::Off).unwrap()),
        tools::SandboxMode::Off,
        Arc::new(tools::BashDenylist::with_base()),
        Vec::new(),
        None,
    )
}

/// Run one attempt over scripted replies (each a list of tools) and
/// return the Bundle as persisted.
async fn persisted_bundle(replies: Vec<Vec<Tool>>, config: ImplementerConfig) -> domain::Bundle {
    scoped_bundle(&[], replies, config).await
}

/// `persisted_bundle` for a Work with the given Allowed Files, on a repo that
/// ignores `*.log`.
async fn scoped_bundle(scope: &[&str], replies: Vec<Vec<Tool>>, config: ImplementerConfig) -> domain::Bundle {
    let (_dir, repo, _) = init_repo();
    std::fs::write(repo.join(".gitignore"), "*.log\n").unwrap();
    run(&repo, &["add", "-A"]);
    run(&repo, &["commit", "-q", "-m", "ignore logs", "--no-gpg-sign"]);
    let base = run_capture(&repo, &["rev-parse", "HEAD"]);
    let mut work = make_work();
    work.files = scope.iter().map(|s| s.to_string()).collect();
    let wt = fake_worktree(&repo, &base, work.id.clone());
    let deps = Deps {
        llm: Model::of(replies.into_iter().map(asks)),
        tools: real_tools(),
        store: CollectingSink::default(),
        context: InlineContextBuilder::new(),
        config,
        tool_schemas: vec![],
        state: StateSummary::default(),
        run_id: None,
        path_deny_patterns: Vec::new(),
        phase: None,
    };
    run_implementer(&mut work, &wt, &deps, &mut attempt_files(&wt).await)
        .await
        .unwrap();
    deps.store.persisted.lock().unwrap().remove(0)
}

#[tokio::test]
async fn run_after_last_write_is_recorded() {
    let command = "test -f feature.txt && echo checked";
    let bundle = persisted_bundle(
        vec![vec![write("feature.txt"), bash(command)], vec![propose()]],
        ImplementerConfig::default(),
    )
    .await;
    assert_eq!(bundle.recorded_runs.dropped, 0);
    assert_eq!(bundle.recorded_runs.runs.len(), 1);
    let run = &bundle.recorded_runs.runs[0];
    assert_eq!(run.command, command);
    assert_eq!(run.exit_code, 0);
    assert!(!run.timed_out);
    assert_eq!(run.output_tail, "checked\n");
}

#[tokio::test]
async fn run_before_last_write_is_not_recorded() {
    let bundle = persisted_bundle(
        vec![vec![bash("echo early")], vec![write("feature.txt"), propose()]],
        ImplementerConfig::default(),
    )
    .await;
    assert_eq!(bundle.recorded_runs, domain::RecordedRuns::default());
}

#[tokio::test]
async fn write_after_a_failed_edit_clears_recorded_runs() {
    let bad_edit = (
        "edit",
        json!({ "path": "README.md", "old_string": "absent", "new_string": "x" }),
    );
    let mut replies = vec![vec![bash("echo early"), bad_edit]];
    replies.push(vec![write("feature.txt")]);
    replies.push(vec![propose()]);
    let bundle = persisted_bundle(replies, ImplementerConfig::default()).await;
    assert_eq!(bundle.recorded_runs, domain::RecordedRuns::default());
}

#[tokio::test]
async fn recorded_runs_keep_the_last_ten_and_count_the_rest() {
    let mut actions = vec![write("feature.txt")];
    actions.extend((1..=12).map(|i| bash(&format!("echo {i}"))));
    let bundle = persisted_bundle(vec![actions, vec![propose()]], ImplementerConfig::default()).await;
    assert_eq!(bundle.recorded_runs.dropped, 2);
    let commands: Vec<&str> = bundle.recorded_runs.runs.iter().map(|r| r.command.as_str()).collect();
    let expected: Vec<String> = (3..=12).map(|i| format!("echo {i}")).collect();
    assert_eq!(commands, expected);
}

#[tokio::test]
async fn force_proposed_and_done_bundles_carry_recorded_runs() {
    let one_iteration = ImplementerConfig {
        max_iterations: 1,
        ..ImplementerConfig::default()
    };
    let forced = persisted_bundle(vec![vec![write("feature.txt"), bash("false")]], one_iteration).await;
    assert!(forced.force_proposed);
    assert_eq!(forced.recorded_runs.runs[0].exit_code, 1);

    let done = persisted_bundle(
        vec![vec![bash("true"), ("done", json!({ "message": "already there" }))]],
        ImplementerConfig::default(),
    )
    .await;
    assert_eq!(done.recorded_runs.runs[0].command, "true");
}

#[tokio::test]
async fn force_proposed_bundle_records_the_dropped_paths() {
    let (_dir, repo, base) = init_repo();
    let mut work = make_work();
    work.files = vec!["README.md".to_string()];
    let wt = fake_worktree(&repo, &base, work.id.clone());
    std::fs::write(wt.path().join("README.md"), "modified\n").unwrap();
    std::fs::write(wt.path().join("stray.txt"), "out of scope\n").unwrap();
    let config = ImplementerConfig {
        max_iterations: 1,
        ..ImplementerConfig::default()
    };
    let llm = Model::of((0..ROUNDS).map(|_| asks([("echo", json!({}))])));
    let deps = make_deps(llm, config);

    let bundle = run_implementer(&mut work, &wt, &deps, &mut attempt_files(&wt).await)
        .await
        .unwrap();
    assert!(bundle.force_proposed);
    assert_eq!(bundle.dropped_paths, vec!["stray.txt"]);
}

// ---------------------------------------------------------------------------
// A `bash` call that changes an in-scope file makes earlier runs stale.
// ---------------------------------------------------------------------------

fn commands(bundle: &domain::Bundle) -> Vec<&str> {
    bundle.recorded_runs.runs.iter().map(|r| r.command.as_str()).collect()
}

/// Write `src/a.txt`, run `echo early`, then `command`, then propose.
async fn runs_after(scope: &[&str], command: &str) -> Vec<String> {
    let replies = vec![
        vec![write("src/a.txt"), bash("echo early"), bash(command)],
        vec![propose()],
    ];
    let bundle = scoped_bundle(scope, replies, ImplementerConfig::default()).await;
    commands(&bundle).iter().map(|c| c.to_string()).collect()
}

#[tokio::test]
async fn bash_edit_clears_earlier_runs() {
    let sed = "sed -i s/initial/changed/ README.md";
    let replies = vec![vec![bash("echo early"), bash(sed)], vec![propose()]];
    let bundle = scoped_bundle(&["README.md"], replies, ImplementerConfig::default()).await;
    assert_eq!(commands(&bundle), vec![sed]);
    assert_eq!(bundle.recorded_runs.dropped, 0);
}

#[tokio::test]
async fn read_only_bash_keeps_earlier_runs() {
    let kept = runs_after(&["src/"], "cat src/a.txt").await;
    assert_eq!(kept, vec!["echo early", "cat src/a.txt"]);
}

#[tokio::test]
async fn bash_change_to_an_ignored_file_keeps_earlier_runs() {
    let kept = runs_after(&["src/"], "echo noise > src/out.log").await;
    assert_eq!(kept, vec!["echo early", "echo noise > src/out.log"]);
}

#[tokio::test]
async fn bash_change_outside_the_scope_keeps_earlier_runs() {
    let kept = runs_after(&["src/"], "echo x >> README.md").await;
    assert_eq!(kept, vec!["echo early", "echo x >> README.md"]);
}

#[tokio::test]
async fn file_created_in_a_scoped_directory_clears_earlier_runs() {
    let kept = runs_after(&["src/"], "touch src/b.txt").await;
    assert_eq!(kept, vec!["touch src/b.txt"]);
}

#[tokio::test]
async fn work_without_a_scope_keeps_runs_across_a_bash_edit() {
    let kept = runs_after(&[], "echo x >> README.md").await;
    assert_eq!(kept, vec!["echo early", "echo x >> README.md"]);
}

#[tokio::test]
async fn bash_edit_after_a_failed_edit_clears_earlier_runs() {
    let bad_edit = (
        "edit",
        json!({ "path": "README.md", "old_string": "absent", "new_string": "x" }),
    );
    let sed = "sed -i s/initial/changed/ README.md";
    let replies = vec![vec![bash("echo early"), bad_edit], vec![bash(sed)], vec![propose()]];
    let bundle = scoped_bundle(&["README.md"], replies, ImplementerConfig::default()).await;
    assert_eq!(commands(&bundle), vec![sed]);
}

#[test]
fn a_short_path_list_is_not_counted() {
    let paths: Vec<String> = (0..20).map(|i| format!("f{i}")).collect();
    assert_eq!(super::list_paths(&paths), format!("{paths:?}"));
    assert_eq!(super::list_paths(&paths[..1]), r#"["f0"]"#);
}

#[test]
fn the_note_about_dropped_paths_lists_twenty_and_counts_the_rest() {
    let dropped: Vec<String> = (100..135).map(|i| format!("build-{i}.o")).collect();
    let note = super::format_dropped_note("this commit", &dropped, &["src/".to_string()], false);
    assert!(
        note.starts_with("note: 35 out-of-scope path(s) were dropped from this commit"),
        "{note}"
    );
    assert_eq!(note.matches(".o\"").count(), 20, "{note}");
    assert!(note.contains("\"] and 15 more\n"), "{note}");
    assert!(note.contains(r#"The Work's scope is: ["src/"]"#), "{note}");
    assert_eq!(super::format_dropped_note("this commit", &[], &[], true), "");
    assert!(!note.contains("`write`"), "only a phase adds new files: {note}");
    let of_a_phase = super::format_dropped_note("this commit", &dropped, &["src/".to_string()], true);
    let how = of_a_phase.strip_prefix(&note).unwrap();
    assert!(how.contains("remove it, and create it with `write`"), "{how}");
}
