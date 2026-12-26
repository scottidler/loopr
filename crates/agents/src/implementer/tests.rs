#![allow(clippy::unwrap_used)]

use std::path::{Path, PathBuf};
use std::process::Command as StdCommand;
use std::sync::{Arc, Mutex};

use tempfile::TempDir;

use context::{InlineContextBuilder, StateSummary, dynamic_fence};
use domain::{BundleId, PlanId, Work, WorkId};
use llm::{CallContext, LlmClient, LlmError, Message, ToolCall, ToolSchema as LlmToolSchema, Usage};
use worktree::Worktree;

use super::{BundleSink, BundleSinkError, Deps, ImplementerError, run_implementer};
use crate::attempt::AttemptFiles;
use crate::config::ImplementerConfig;
use crate::dispatch::{DispatchError, RealTools, ToolExecutor};

// ---------------------------------------------------------------------------
// Test scaffolding
// ---------------------------------------------------------------------------

mod cutoff;

struct FakeLlm {
    responses: Mutex<Vec<String>>,
    /// If true, loop the final response forever once the queue is empty.
    repeat_last: bool,
}

impl FakeLlm {
    fn new(responses: Vec<String>) -> Self {
        Self {
            responses: Mutex::new(responses),
            repeat_last: false,
        }
    }

    fn repeating(response: String) -> Self {
        Self {
            responses: Mutex::new(vec![response]),
            repeat_last: true,
        }
    }
}

impl LlmClient for FakeLlm {
    async fn complete_with_tool(
        &self,
        _system: &str,
        _user: &str,
        _tool: LlmToolSchema,
        _model: Option<&str>,
    ) -> Result<(ToolCall, Usage), LlmError> {
        panic!("FakeLlm: complete_with_tool not used in Implementer tests")
    }

    async fn complete_free(
        &self,
        _system: &str,
        _messages: &[Message],
        _model: Option<&str>,
    ) -> Result<(String, Usage), LlmError> {
        let mut q = self.responses.lock().unwrap();
        let payload = if q.len() > 1 {
            q.remove(0)
        } else if self.repeat_last {
            q[0].clone()
        } else if q.is_empty() {
            panic!("FakeLlm: response queue exhausted (set repeat_last if you wanted looping)");
        } else {
            q.remove(0)
        };
        Ok((payload, Usage::default()))
    }
}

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
struct CollectingSink {
    persisted: Mutex<Vec<domain::Bundle>>,
}

impl BundleSink for CollectingSink {
    async fn persist(&self, bundle: domain::Bundle) -> Result<BundleId, BundleSinkError> {
        let id = bundle.id.clone();
        self.persisted.lock().unwrap().push(bundle);
        Ok(id)
    }
}

fn init_repo() -> (TempDir, PathBuf, String) {
    let dir = TempDir::new().unwrap();
    let path = dir.path().to_path_buf();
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

fn run(path: &Path, args: &[&str]) {
    let out = StdCommand::new("git").arg("-C").arg(path).args(args).output().unwrap();
    assert!(
        out.status.success(),
        "git {:?} failed: {}",
        args,
        String::from_utf8_lossy(&out.stderr)
    );
}

fn run_capture(path: &Path, args: &[&str]) -> String {
    let out = StdCommand::new("git").arg("-C").arg(path).args(args).output().unwrap();
    assert!(out.status.success(), "git {:?} failed", args);
    String::from_utf8_lossy(&out.stdout).trim().to_string()
}

fn fake_worktree(repo_path: &Path, sha: &str, work_id: WorkId) -> Worktree {
    let worktree_root = repo_path.parent().unwrap().join("wts");
    std::fs::create_dir_all(&worktree_root).unwrap();
    Worktree::create(repo_path, &worktree_root, work_id, sha).unwrap()
}

fn make_work() -> Work {
    Work::new(PlanId::new(), "ship a feature".to_string())
}

fn make_deps<L: LlmClient>(
    llm: L,
    config: ImplementerConfig,
) -> Deps<L, FakeTools, CollectingSink, InlineContextBuilder> {
    Deps {
        llm,
        tools: FakeTools,
        bundles: CollectingSink::default(),
        context: InlineContextBuilder::new(),
        config,
        tool_schemas: vec![],
        state: StateSummary::default(),
        run_id: None,
    }
}

/// Replays a script and keeps every message it was sent.
struct RecordingLlm {
    inner: FakeLlm,
    seen: Mutex<Vec<String>>,
}

impl LlmClient for RecordingLlm {
    async fn complete_with_tool(
        &self,
        system: &str,
        user: &str,
        tool: LlmToolSchema,
        model: Option<&str>,
    ) -> Result<(ToolCall, Usage), LlmError> {
        self.inner.complete_with_tool(system, user, tool, model).await
    }

    async fn complete_free(
        &self,
        system: &str,
        messages: &[Message],
        model: Option<&str>,
    ) -> Result<(String, Usage), LlmError> {
        self.seen.lock().unwrap().push(format!("{messages:?}"));
        self.inner.complete_free(system, messages, model).await
    }
}

struct VerboseTools;

impl ToolExecutor for VerboseTools {
    async fn execute(
        &self,
        _tool_name: &str,
        _input: &serde_json::Value,
        _working_dir: &Path,
    ) -> Result<String, DispatchError> {
        Ok("x".repeat(8_000))
    }
}

/// What an attempt does to files is not looked at here.
async fn attempt_files(worktree: &Worktree) -> AttemptFiles {
    AttemptFiles::begin(CallContext::default(), worktree).await
}

#[tokio::test]
async fn drop_note_is_shown_when_a_result_is_cut() {
    let (_dir, repo, base) = init_repo();
    let work = make_work();
    let wt = fake_worktree(&repo, &base, work.id.clone());

    let llm = RecordingLlm {
        inner: FakeLlm::new(vec![
            concat!(
                r#"[{"type":"run_tool","tool":"bash","input":{"command":"ls"}}]"#,
                "\n",
                r#"[{"type":"commit_changes","message":"wip"}]"#,
            )
            .to_string(),
            r#"[{"type":"done","message":"ok"}]"#.to_string(),
        ]),
        seen: Mutex::new(Vec::new()),
    };
    let deps = Deps {
        llm,
        tools: VerboseTools,
        bundles: CollectingSink::default(),
        context: InlineContextBuilder::new(),
        config: ImplementerConfig {
            latest_turn_chars: 4_000,
            ..ImplementerConfig::default()
        },
        tool_schemas: vec![],
        state: StateSummary::default(),
        run_id: None,
    };

    run_implementer(&work, &wt, &deps, &mut attempt_files(&wt).await)
        .await
        .unwrap();

    let seen = deps.llm.seen.lock().unwrap();
    assert_eq!(seen.len(), 2);
    assert!(
        seen[1].contains("4000 of 8000 characters are missing"),
        "the result was not cut"
    );
    assert!(
        seen[1].contains("2 action arrays") && seen[1].contains("NOT executed: commit_changes"),
        "drop note missing from the next prompt"
    );
}

// ---------------------------------------------------------------------------
// Integration scenarios from the design doc, Phase 4.
// ---------------------------------------------------------------------------

#[tokio::test]
async fn happy_path_propose_bundle_on_first_call() {
    let (_dir, repo, base) = init_repo();
    let work = make_work();
    let wt = fake_worktree(&repo, &base, work.id.clone());

    // Finding 1: propose_bundle now rejects a propose with no new
    // commits. Make a dirty in-scope change so propose_bundle's staging
    // step commits it and HEAD advances past base.
    std::fs::write(wt.path().join("feature.rs"), "fn main() {}\n").unwrap();

    let llm = FakeLlm::new(vec![
        r#"[{"type":"propose_bundle","claims":["it compiles"]}]"#.to_string(),
    ]);
    let deps = make_deps(llm, ImplementerConfig::default());

    let bundle = run_implementer(&work, &wt, &deps, &mut attempt_files(&wt).await)
        .await
        .unwrap();
    assert_eq!(bundle.work_id, work.id);
    assert_eq!(bundle.claims, vec!["it compiles".to_string()]);
    assert!(!bundle.force_proposed);
    // Finding 4: base sha persisted so the reviewer can diff base..head.
    assert_eq!(bundle.base_commit.as_deref(), Some(base.as_str()));
    assert!(bundle.head_commit.is_some());
    assert_eq!(deps.bundles.persisted.lock().unwrap().len(), 1);
}

#[tokio::test]
async fn force_propose_fires_at_iteration_cap() {
    // LLM emits a parseable run_tool forever but never proposes.
    // Need a bigger max_repeat_action so we don't escalate via the
    // repeat-action path before hitting the iteration cap.
    let (_dir, repo, base) = init_repo();
    let work = make_work();
    let wt = fake_worktree(&repo, &base, work.id.clone());

    // Make a tracked modification so force-propose has something to commit.
    std::fs::write(wt.path().join("README.md"), "modified\n").unwrap();

    let llm = FakeLlm::repeating(r#"[{"type":"run_tool","tool":"echo","input":{"arg":"a"}}]"#.to_string());
    let config = ImplementerConfig {
        max_iterations: 3,
        max_repeat_action: 100,
        ..ImplementerConfig::default()
    };
    let deps = make_deps(llm, config);

    let bundle = run_implementer(&work, &wt, &deps, &mut attempt_files(&wt).await)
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
    assert_eq!(deps.bundles.persisted.lock().unwrap().len(), 1);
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
        let llm = FakeLlm::repeating(r#"[{"type":"run_tool","tool":"echo","input":{}}]"#.to_string());
        let deps = make_deps(llm, config);

        match run_implementer(&work, &wt, &deps, &mut attempt_files(&wt).await)
            .await
            .unwrap_err()
        {
            ImplementerError::EscalationNeeded(reason) => assert!(
                reason.contains("no in-scope change against the base") && reason.contains("stray.txt"),
                "revert={revert}: {reason}"
            ),
            other => panic!("expected EscalationNeeded, got {other:?}"),
        }
        assert!(deps.bundles.persisted.lock().unwrap().is_empty(), "revert={revert}");
    }
}

#[tokio::test]
async fn garbage_output_escalates_via_lifeguard() {
    // LLM returns unparseable junk forever. Each iteration burns its
    // requery budget and records a parse failure. Escalation fires
    // after max_parse_failures consecutive iterations.
    let (_dir, repo, base) = init_repo();
    let work = make_work();
    let wt = fake_worktree(&repo, &base, work.id.clone());

    let llm = FakeLlm::repeating("this is not JSON at all".to_string());
    let config = ImplementerConfig {
        max_iterations: 50,
        max_parse_failures: 3,
        max_requeries: 1,
        ..ImplementerConfig::default()
    };
    let deps = make_deps(llm, config);

    let err = run_implementer(&work, &wt, &deps, &mut attempt_files(&wt).await)
        .await
        .unwrap_err();
    match err {
        ImplementerError::EscalationNeeded(reason) => {
            assert!(
                reason.contains("unparseable") || reason.contains("consecutive"),
                "unexpected escalation reason: {reason}"
            );
        }
        other => panic!("expected EscalationNeeded, got {other:?}"),
    }
}

#[tokio::test]
async fn need_help_escalates_and_leaves_the_edits_to_its_caller() {
    let (_dir, repo, base) = init_repo();
    let work = make_work();
    let wt = fake_worktree(&repo, &base, work.id.clone());
    std::fs::write(wt.path().join("README.md"), "partial\n").unwrap();

    let llm = FakeLlm::new(vec![
        r#"[{"type":"need_help","reason":"blocked on specs"}]"#.to_string(),
    ]);
    let deps = make_deps(llm, ImplementerConfig::default());

    let err = run_implementer(&work, &wt, &deps, &mut attempt_files(&wt).await)
        .await
        .unwrap_err();
    match err {
        ImplementerError::EscalationNeeded(reason) => assert_eq!(reason, "blocked on specs"),
        other => panic!("expected EscalationNeeded, got {other:?}"),
    }
    assert_eq!(run_capture(wt.path(), &["rev-parse", "HEAD"]), base);
}

#[tokio::test]
async fn force_propose_guard_escalates_when_too_many_files() {
    let (_dir, repo, base) = init_repo();
    let work = make_work();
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

    let llm = FakeLlm::repeating(r#"[{"type":"run_tool","tool":"echo","input":{"arg":"a"}}]"#.to_string());
    let config = ImplementerConfig {
        max_iterations: 2,
        max_repeat_action: 100,
        max_force_propose_files: 2, // 5 modified > 2 → guard trips
        ..ImplementerConfig::default()
    };
    let deps = make_deps(llm, config);

    let err = run_implementer(&work, &wt, &deps, &mut attempt_files(&wt).await)
        .await
        .unwrap_err();
    match err {
        ImplementerError::EscalationNeeded(reason) => {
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
        deps.bundles.persisted.lock().unwrap().is_empty(),
        "guard trip must not persist any bundle"
    );
}

#[tokio::test]
async fn done_action_persists_noop_bundle() {
    let (_dir, repo, base) = init_repo();
    let work = make_work();
    let wt = fake_worktree(&repo, &base, work.id.clone());

    let llm = FakeLlm::new(vec![r#"[{"type":"done","message":"nothing to do"}]"#.to_string()]);
    let deps = make_deps(llm, ImplementerConfig::default());

    let bundle = run_implementer(&work, &wt, &deps, &mut attempt_files(&wt).await)
        .await
        .unwrap();
    assert_eq!(bundle.noop_reason, Some("nothing to do".to_string()));
    assert!(!bundle.force_proposed);
    assert_eq!(deps.bundles.persisted.lock().unwrap().len(), 1);
}

#[tokio::test]
async fn parse_failure_then_recovery_resets_counter() {
    // Sequence: fail, parseable-but-not-bundle, fail, bundle.
    // max_parse_failures=2. Without reset the counter would reach 2
    // at iteration 3 and escalate. With reset, iteration 2's success
    // zeroes the counter so iteration 3's failure only brings it to
    // 1, and iteration 4's bundle wins. This PROVES the reset is
    // load-bearing.
    let (_dir, repo, base) = init_repo();
    let work = make_work();
    let wt = fake_worktree(&repo, &base, work.id.clone());

    // Finding 1: give propose_bundle a real change to commit.
    std::fs::write(wt.path().join("feature.rs"), "fn main() {}\n").unwrap();

    let llm = FakeLlm::new(vec![
        "garbage".to_string(),
        r#"[{"type":"run_tool","tool":"t","input":{}}]"#.to_string(),
        "more garbage".to_string(),
        r#"[{"type":"propose_bundle","claims":["done"]}]"#.to_string(),
    ]);
    let config = ImplementerConfig {
        max_iterations: 5,
        max_requeries: 1,
        max_parse_failures: 2,
        ..ImplementerConfig::default()
    };
    let deps = make_deps(llm, config);

    let bundle = run_implementer(&work, &wt, &deps, &mut attempt_files(&wt).await)
        .await
        .unwrap();
    assert_eq!(bundle.claims, vec!["done".to_string()]);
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

const WRITE: &str = r#"{"type":"run_tool","tool":"write","input":{"path":"feature.txt","content":"new\n"}}"#;
const PROPOSE: &str = r#"{"type":"propose_bundle","claims":["it works"]}"#;

fn bash(command: &str) -> String {
    serde_json::json!({"type": "run_tool", "tool": "bash", "input": {"command": command}}).to_string()
}

fn real_tools() -> RealTools {
    RealTools::new(
        Arc::new(tools::LaneRouter::new(tools::SandboxMode::Off).unwrap()),
        tools::SandboxMode::Off,
        Arc::new(tools::BashDenylist::with_base()),
        Vec::new(),
        None,
    )
}

/// Run one attempt over scripted replies (each a list of actions) and
/// return the Bundle as persisted.
async fn persisted_bundle(replies: Vec<Vec<String>>, config: ImplementerConfig) -> domain::Bundle {
    scoped_bundle(&[], replies, config).await
}

/// `persisted_bundle` for a Work with the given Allowed Files, on a repo that
/// ignores `*.log`.
async fn scoped_bundle(scope: &[&str], replies: Vec<Vec<String>>, config: ImplementerConfig) -> domain::Bundle {
    let (_dir, repo, _) = init_repo();
    std::fs::write(repo.join(".gitignore"), "*.log\n").unwrap();
    run(&repo, &["add", "-A"]);
    run(&repo, &["commit", "-q", "-m", "ignore logs", "--no-gpg-sign"]);
    let base = run_capture(&repo, &["rev-parse", "HEAD"]);
    let mut work = make_work();
    work.files = scope.iter().map(|s| s.to_string()).collect();
    let wt = fake_worktree(&repo, &base, work.id.clone());
    let deps = Deps {
        llm: FakeLlm::new(replies.iter().map(|r| format!("[{}]", r.join(","))).collect()),
        tools: real_tools(),
        bundles: CollectingSink::default(),
        context: InlineContextBuilder::new(),
        config,
        tool_schemas: vec![],
        state: StateSummary::default(),
        run_id: None,
    };
    run_implementer(&work, &wt, &deps, &mut attempt_files(&wt).await)
        .await
        .unwrap();
    deps.bundles.persisted.lock().unwrap().remove(0)
}

#[tokio::test]
async fn run_after_last_write_is_recorded() {
    let command = "test -f feature.txt && echo checked";
    let bundle = persisted_bundle(
        vec![vec![WRITE.into(), bash(command)], vec![PROPOSE.into()]],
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
        vec![vec![bash("echo early")], vec![WRITE.into(), PROPOSE.into()]],
        ImplementerConfig::default(),
    )
    .await;
    assert_eq!(bundle.recorded_runs, domain::RecordedRuns::default());
}

#[tokio::test]
async fn corrected_write_also_clears_recorded_runs() {
    let bad_edit =
        r#"{"type":"run_tool","tool":"edit","input":{"path":"README.md","old_string":"absent","new_string":"x"}}"#;
    let mut replies = vec![vec![bash("echo early"), bad_edit.to_string()]];
    replies.push(vec![WRITE.into()]);
    replies.push(vec![PROPOSE.into()]);
    let bundle = persisted_bundle(replies, ImplementerConfig::default()).await;
    assert_eq!(bundle.recorded_runs, domain::RecordedRuns::default());
}

#[tokio::test]
async fn recorded_runs_keep_the_last_ten_and_count_the_rest() {
    let mut actions = vec![WRITE.to_string()];
    actions.extend((1..=12).map(|i| bash(&format!("echo {i}"))));
    let bundle = persisted_bundle(vec![actions, vec![PROPOSE.into()]], ImplementerConfig::default()).await;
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
    let forced = persisted_bundle(vec![vec![WRITE.into(), bash("false")]], one_iteration).await;
    assert!(forced.force_proposed);
    assert_eq!(forced.recorded_runs.runs[0].exit_code, 1);

    let done = persisted_bundle(
        vec![vec![
            bash("true"),
            r#"{"type":"done","message":"already there"}"#.to_string(),
        ]],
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
    let llm = FakeLlm::repeating(r#"[{"type":"run_tool","tool":"echo","input":{}}]"#.to_string());
    let deps = make_deps(llm, config);

    let bundle = run_implementer(&work, &wt, &deps, &mut attempt_files(&wt).await)
        .await
        .unwrap();
    assert!(bundle.force_proposed);
    assert_eq!(bundle.dropped_paths, vec!["stray.txt"]);
}

// ---------------------------------------------------------------------------
// A `bash` call that changes an in-scope file makes earlier runs stale.
// ---------------------------------------------------------------------------

const SRC_WRITE: &str = r#"{"type":"run_tool","tool":"write","input":{"path":"src/a.txt","content":"new\n"}}"#;

fn commands(bundle: &domain::Bundle) -> Vec<&str> {
    bundle.recorded_runs.runs.iter().map(|r| r.command.as_str()).collect()
}

/// Write `src/a.txt`, run `echo early`, then `command`, then propose.
async fn runs_after(scope: &[&str], command: &str) -> Vec<String> {
    let replies = vec![
        vec![SRC_WRITE.into(), bash("echo early"), bash(command)],
        vec![PROPOSE.into()],
    ];
    let bundle = scoped_bundle(scope, replies, ImplementerConfig::default()).await;
    commands(&bundle).iter().map(|c| c.to_string()).collect()
}

#[tokio::test]
async fn bash_edit_clears_earlier_runs() {
    let sed = "sed -i s/initial/changed/ README.md";
    let replies = vec![vec![bash("echo early"), bash(sed)], vec![PROPOSE.into()]];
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
async fn corrected_bash_edit_also_clears_earlier_runs() {
    let bad_edit =
        r#"{"type":"run_tool","tool":"edit","input":{"path":"README.md","old_string":"absent","new_string":"x"}}"#;
    let sed = "sed -i s/initial/changed/ README.md";
    let replies = vec![
        vec![bash("echo early"), bad_edit.to_string()],
        vec![bash(sed)],
        vec![PROPOSE.into()],
    ];
    let bundle = scoped_bundle(&["README.md"], replies, ImplementerConfig::default()).await;
    assert_eq!(commands(&bundle), vec![sed]);
}

// ---------------------------------------------------------------------------
// What the next prompt shows of the files that the agent read.
// ---------------------------------------------------------------------------

/// Answers each call from the text of its messages, and keeps that text.
struct PromptLlm<F> {
    reply: F,
    prompts: Mutex<Vec<String>>,
}

impl<F: Fn(usize, &str) -> String + Send + Sync> LlmClient for PromptLlm<F> {
    async fn complete_with_tool(
        &self,
        _system: &str,
        _user: &str,
        _tool: LlmToolSchema,
        _model: Option<&str>,
    ) -> Result<(ToolCall, Usage), LlmError> {
        panic!("PromptLlm: complete_with_tool not used in Implementer tests")
    }

    async fn complete_free(
        &self,
        _system: &str,
        messages: &[Message],
        _model: Option<&str>,
    ) -> Result<(String, Usage), LlmError> {
        let texts = messages.iter().flat_map(|m| &m.content).map(|content| match content {
            llm::MessageContent::Text { text } => text.as_str(),
            other => panic!("not text: {other:?}"),
        });
        let text = texts.collect::<Vec<_>>().join("\n");
        let mut prompts = self.prompts.lock().unwrap();
        prompts.push(text.clone());
        Ok(((self.reply)(prompts.len(), &text), Usage::default()))
    }
}

/// Four files whose `read` results have the sizes of the failed run
/// (`docs/plan/2026-12-25-whitespace-comparison-run.md`).
const FAILED_RUN: [(&str, usize); 4] = [
    ("src/walker.rs", 14_597),
    ("src/config.rs", 21_009),
    ("src/lib.rs", 10_950),
    ("Cargo.toml", 1_002),
];

/// A repo that holds `files`, each with its own first, middle and last line.
struct LargeFiles {
    _dir: TempDir,
    worktree: Worktree,
    work: Work,
    /// `label`, then the fenced output of the `read`, per file.
    shown: Vec<String>,
}

fn middle_line(path: &str) -> String {
    format!("// middle of {path}")
}

async fn large_files(files: &[(&str, usize)]) -> LargeFiles {
    let (dir, repo, _) = init_repo();
    std::fs::create_dir(repo.join("src")).unwrap();
    for (path, result_chars) in files {
        // The `read` tool adds 6 columns of line number, and JSON spends two
        // characters on each of the tab and the line break.
        let count = result_chars / 110;
        let lines: Vec<String> = (0..count)
            .map(|i| {
                let text = match i {
                    0 => format!("// start of {path}"),
                    _ if i == count / 2 => middle_line(path),
                    _ if i == count - 1 => format!("// end of {path}"),
                    _ => format!("// line {i} of {path}"),
                };
                format!("{text:<100}")
            })
            .collect();
        std::fs::write(repo.join(path), lines.join("\n") + "\n").unwrap();
    }
    run(&repo, &["add", "-A"]);
    run(&repo, &["commit", "-q", "-m", "files", "--no-gpg-sign"]);
    let base = run_capture(&repo, &["rev-parse", "HEAD"]);
    let mut work = make_work();
    work.files = vec!["src/".to_string()];
    let worktree = fake_worktree(&repo, &base, work.id.clone());
    let mut shown = Vec::new();
    for (path, result_chars) in files {
        let output = real_tools()
            .execute("read", &serde_json::json!({ "path": path }), worktree.path())
            .await
            .unwrap();
        assert!(output.len().abs_diff(*result_chars) < 200, "{path}: {}", output.len());
        shown.push(format!("\nread {path}\n{}", dynamic_fence(&output)));
    }
    LargeFiles {
        _dir: dir,
        worktree,
        work,
        shown,
    }
}

fn read_all(files: &[(&str, usize)]) -> String {
    let reads: Vec<serde_json::Value> = files
        .iter()
        .map(|(path, _)| serde_json::json!({"type": "run_tool", "tool": "read", "input": {"path": path}}))
        .collect();
    serde_json::to_string(&reads).unwrap()
}

const DONE: &str = r#"[{"type":"done","message":"ok"}]"#;

async fn attempt<F: Fn(usize, &str) -> String + Send + Sync>(
    work: &Work,
    worktree: &Worktree,
    config: ImplementerConfig,
    reply: F,
) -> (Result<domain::Bundle, ImplementerError>, Vec<String>) {
    let deps = Deps {
        llm: PromptLlm {
            reply,
            prompts: Mutex::default(),
        },
        tools: real_tools(),
        bundles: CollectingSink::default(),
        context: InlineContextBuilder::new(),
        config,
        tool_schemas: vec![],
        state: StateSummary::default(),
        run_id: None,
    };
    let result = run_implementer(work, worktree, &deps, &mut attempt_files(worktree).await).await;
    (result, deps.llm.prompts.into_inner().unwrap())
}

/// The prompt of the last turn of an attempt that plays `replies`.
async fn last_prompt(work: &Work, worktree: &Worktree, config: ImplementerConfig, replies: &[&str]) -> String {
    let (result, mut prompts) = attempt(work, worktree, config, |n, _| replies[n - 1].to_string()).await;
    result.unwrap();
    assert_eq!(prompts.len(), replies.len());
    prompts.pop().unwrap()
}

fn assert_shows_all(prompt: &str, files: &LargeFiles) {
    for shown in &files.shown {
        let label = shown.trim_start().lines().next().unwrap();
        assert!(prompt.contains(shown.as_str()), "not whole under its label: {label}");
    }
}

#[tokio::test]
async fn large_reads_reach_the_next_turn() {
    let files = large_files(&FAILED_RUN).await;
    let reads = read_all(&FAILED_RUN);
    let config = ImplementerConfig::default();
    let prompt = last_prompt(&files.work, &files.worktree, config, &[&reads, DONE]).await;
    assert_shows_all(&prompt, &files);
}

#[tokio::test]
async fn large_reads_over_the_old_turn_size() {
    let sizes = [
        ("src/walker.rs", 27_000),
        ("src/config.rs", 40_000),
        ("src/lib.rs", 21_000),
        ("Cargo.toml", 2_000),
    ];
    let files = large_files(&sizes).await;
    let reads = read_all(&sizes);
    let config = ImplementerConfig::default();
    let prompt = last_prompt(&files.work, &files.worktree, config, &[&reads, DONE]).await;
    assert_shows_all(&prompt, &files);
}

#[tokio::test]
async fn large_reads_lead_to_an_edit() {
    let files = large_files(&FAILED_RUN).await;
    let target = FAILED_RUN[1].0;
    let config = ImplementerConfig {
        max_iterations: 5,
        ..ImplementerConfig::default()
    };
    let (result, prompts) = attempt(&files.work, &files.worktree, config, |_, prompt| {
        if prompt.contains(&format!("\nedit {target}\n")) {
            return format!("[{PROPOSE}]");
        }
        let seen = middle_line(target);
        if !prompt.contains(&seen) {
            return read_all(&FAILED_RUN);
        }
        let edit = serde_json::json!([{"type": "run_tool", "tool": "edit",
            "input": {"path": target, "old_string": seen, "new_string": "// changed"}}]);
        edit.to_string()
    })
    .await;
    result.expect("the agent never saw the text that it had to change");
    assert_eq!(prompts.len(), 3);
    let text = std::fs::read_to_string(files.worktree.path().join(target)).unwrap();
    assert!(text.contains("// changed") && !text.contains(&middle_line(target)));
}

#[tokio::test]
async fn large_reads_survive_a_small_turn() {
    let files = large_files(&FAILED_RUN).await;
    let reads = read_all(&FAILED_RUN);
    let small = format!("[{}]", bash("echo small"));
    let config = ImplementerConfig::default();
    let prompt = last_prompt(&files.work, &files.worktree, config, &[&reads, &small, DONE]).await;
    assert_shows_all(&prompt, &files);
    assert!(prompt.contains("\nbash echo small\n"));
}

const READ_README: &str = r#"{"type":"run_tool","tool":"read","input":{"path":"README.md"}}"#;
const BAD_READ: &str = r#"{"type":"run_tool","tool":"read","input":{"path":"absent.md"}}"#;
const README_SHOWN: &str = "\nread README.md\n```\n";

#[tokio::test]
async fn a_corrected_read_is_recorded_once_as_a_success() {
    let (_dir, repo, base) = init_repo();
    let work = make_work();
    let wt = fake_worktree(&repo, &base, work.id.clone());
    let first = format!("[{BAD_READ}]");
    let config = ImplementerConfig::default();
    let prompt = last_prompt(&work, &wt, config, &[&first, READ_README, DONE]).await;
    assert_eq!(prompt.matches(README_SHOWN).count(), 1, "{prompt}");
    assert!(
        !prompt.contains("absent.md") && !prompt.contains("(failed)"),
        "{prompt}"
    );
}

#[tokio::test]
async fn a_correction_that_fails_too_is_shown_as_failed() {
    let (_dir, repo, base) = init_repo();
    let work = make_work();
    let first = format!("[{BAD_READ}]");
    for (second, error) in [
        (BAD_READ, "corrected action also errored"),
        ("junk", "corrected action unparseable"),
    ] {
        let wt = fake_worktree(&repo, &base, domain::WorkId::new());
        let config = ImplementerConfig::default();
        let prompt = last_prompt(&work, &wt, config, &[&first, second, DONE]).await;
        assert!(
            prompt.contains(&format!("\nread absent.md (failed)\n```\n{error}")),
            "{prompt}"
        );
    }
}

#[tokio::test]
async fn a_corrected_command_that_changes_a_file_drops_the_old_read() {
    let sed = bash("sed -i s/initial/changed/ README.md");
    let look = bash("cat README.md");
    for (command, dropped) in [(sed, true), (look, false)] {
        let (_dir, repo, base) = init_repo();
        let mut work = make_work();
        work.files = vec!["README.md".to_string()];
        let wt = fake_worktree(&repo, &base, work.id.clone());
        let config = ImplementerConfig {
            max_iterations: 3,
            ..ImplementerConfig::default()
        };
        let replies = [
            format!("[{READ_README}]"),
            format!("[{BAD_READ}]"),
            command.clone(),
            r#"[{"type":"need_help","reason":"stop"}]"#.to_string(),
        ];
        let (_, prompts) = attempt(&work, &wt, config, |n, _| replies[n - 1].clone()).await;
        let prompt = &prompts[3];
        assert_eq!(!prompt.contains(README_SHOWN), dropped, "{command}: {prompt}");
        assert_eq!(
            prompt.contains("- read README.md (iteration 1: changed after this read, read it again if you need it)"),
            dropped,
            "{command}: {prompt}"
        );
    }
}

#[tokio::test]
async fn the_configured_limit_changes_the_next_prompt() {
    let files = large_files(&FAILED_RUN[..1]).await;
    let reads = read_all(&FAILED_RUN[..1]);
    let config = ImplementerConfig {
        latest_turn_chars: 5_000,
        ..ImplementerConfig::default()
    };
    let prompt = last_prompt(&files.work, &files.worktree, config, &[&reads, DONE]).await;
    assert!(!prompt.contains(files.shown[0].as_str()));
    assert!(
        prompt.contains("characters are missing here. The line numbers"),
        "{prompt}"
    );
    assert!(prompt.contains("// start of src/walker.rs") && prompt.contains("// end of src/walker.rs"));
    assert!(!prompt.contains(&middle_line("src/walker.rs")));
}

const OLD_README: &str = "- read README.md (iteration 1: changed after this read, read it again if you need it)";

/// The prompt after a turn that reads `path` and a turn that does `actions`.
async fn prompt_after(repo: &Path, scope: &[&str], path: &str, actions: &[String]) -> String {
    let base = run_capture(repo, &["rev-parse", "HEAD"]);
    let mut work = make_work();
    work.files = scope.iter().map(|s| s.to_string()).collect();
    let wt = fake_worktree(repo, &base, work.id.clone());
    let read = serde_json::json!([{"type": "run_tool", "tool": "read", "input": {"path": path}}]).to_string();
    let replies = [
        read,
        format!("[{}]", actions.join(",")),
        r#"[{"type":"need_help","reason":"stop"}]"#.to_string(),
    ];
    let config = ImplementerConfig::default();
    let (_, mut prompts) = attempt(&work, &wt, config, |n, _| replies[n - 1].clone()).await;
    assert_eq!(prompts.len(), 3);
    prompts.pop().unwrap()
}

#[tokio::test]
async fn a_changed_file_is_noticed_whatever_changed_it() {
    let sed = "sed -i s/initial/changed/ README.md";
    let edit =
        r#"{"type":"run_tool","tool":"edit","input":{"path":"alias.md","old_string":"initial","new_string":"x"}}"#;
    let back = format!("{sed}; sed -i s/changed/initial/ README.md");
    for (case, scope, action, old) in [
        ("out of scope", vec!["src/"], bash(sed), true),
        ("no scope", vec![], bash(sed), true),
        (
            "ignored by git",
            vec!["README.md"],
            bash(&format!(
                "echo README.md > .gitignore; git rm -q --cached README.md; {sed}"
            )),
            true,
        ),
        ("through a symlink", vec![], edit.to_string(), true),
        ("deleted", vec![], bash("rm README.md"), true),
        ("changed and put back", vec!["README.md"], bash(&back), false),
        ("another file", vec![], bash("echo x > other.md"), false),
    ] {
        let (_dir, repo, _) = init_repo();
        std::os::unix::fs::symlink("README.md", repo.join("alias.md")).unwrap();
        run(&repo, &["add", "-A"]);
        run(&repo, &["commit", "-q", "-m", "alias", "--no-gpg-sign"]);
        let prompt = prompt_after(&repo, &scope, "README.md", &[action]).await;
        assert_eq!(prompt.contains(OLD_README), old, "{case}: {prompt}");
        assert_eq!(!prompt.contains(README_SHOWN), old, "{case}: {prompt}");
    }
}

#[tokio::test]
async fn a_commit_hook_that_changes_a_file_makes_its_read_old() {
    use std::os::unix::fs::PermissionsExt;
    let (_dir, repo, _) = init_repo();
    let hook = repo.join(".git/hooks/pre-commit");
    std::fs::create_dir_all(hook.parent().unwrap()).unwrap();
    std::fs::write(&hook, "#!/bin/sh\nsed -i s/initial/changed/ README.md\n").unwrap();
    std::fs::set_permissions(&hook, std::fs::Permissions::from_mode(0o755)).unwrap();
    let commit = r#"{"type":"commit_changes","message":"wip"}"#;
    let actions = [WRITE.to_string(), commit.to_string()];
    let prompt = prompt_after(&repo, &["feature.txt"], "README.md", &actions).await;
    assert!(prompt.contains("committed "), "{prompt}");
    assert!(
        prompt.contains(OLD_README) && !prompt.contains(README_SHOWN),
        "{prompt}"
    );
}

#[tokio::test]
async fn a_correction_request_says_which_text_in_it_is_old() {
    let edit = |old: &str| {
        serde_json::json!({"type": "run_tool", "tool": "edit",
            "input": {"path": "README.md", "old_string": old, "new_string": "changed"}})
        .to_string()
    };
    let read_other = READ_README.replace("README.md", "other.md");
    for (second_turn, old) in [
        (format!("[{},{}]", edit("initial"), edit("absent")), true),
        (format!("[{}]", edit("absent")), false),
    ] {
        let (_dir, repo, _) = init_repo();
        std::fs::write(repo.join("other.md"), "other\n").unwrap();
        run(&repo, &["add", "-A"]);
        run(&repo, &["commit", "-q", "-m", "other", "--no-gpg-sign"]);
        let base = run_capture(&repo, &["rev-parse", "HEAD"]);
        let work = make_work();
        let wt = fake_worktree(&repo, &base, work.id.clone());
        let replies = [
            format!("[{READ_README},{read_other}]"),
            second_turn,
            READ_README.to_string(),
            r#"[{"type":"need_help","reason":"stop"}]"#.to_string(),
        ];
        let config = ImplementerConfig::default();
        let (_, prompts) = attempt(&work, &wt, config, |n, _| replies[n - 1].clone()).await;
        let request = &prompts[2];
        assert!(
            request.contains(README_SHOWN) && request.contains("action failed: "),
            "{request}"
        );
        let note =
            r#"so their text above is old: ["README.md"]. If you need the text of one now, return a `read` of it."#;
        assert_eq!(request.contains(note), old, "{request}");
        assert_eq!(request.contains("text above is old"), old, "{request}");
    }
}

#[tokio::test]
async fn two_pages_of_a_file_are_two_results_and_the_same_page_is_one() {
    let (_dir, repo, base) = init_repo();
    let stop = r#"[{"type":"need_help","reason":"stop"}]"#;
    let page = |input: serde_json::Value| {
        serde_json::json!([{"type": "run_tool", "tool": "read", "input": input}]).to_string()
    };
    let first = page(serde_json::json!({"path": "README.md"}));
    for (second, both) in [
        (serde_json::json!({"path": "README.md", "offset": 1}), true),
        (
            serde_json::json!({"path": "./README.md", "offset": 0, "limit": 500}),
            false,
        ),
    ] {
        let work = make_work();
        let wt = fake_worktree(&repo, &base, work.id.clone());
        let replies = [first.clone(), page(second), stop.to_string()];
        let config = ImplementerConfig::default();
        let (_, prompts) = attempt(&work, &wt, config, |n, _| replies[n - 1].clone()).await;
        let prompt = &prompts[2];
        assert_eq!(
            prompt.matches("\nread README.md").count(),
            if both { 2 } else { 1 },
            "{prompt}"
        );
        assert_eq!(
            !prompt.contains("- read README.md (iteration 1: a later run of it is shown above)"),
            both,
            "{prompt}"
        );
    }
}

#[tokio::test]
async fn two_files_with_the_same_spelling_as_text_are_two_reads() {
    let (_dir, repo, _) = init_repo();
    std::fs::create_dir_all(repo.join("sub/dir")).unwrap();
    std::fs::write(repo.join("sub/README.md"), "THE OTHER FILE\n").unwrap();
    std::fs::write(repo.join("sub/dir/keep"), "").unwrap();
    std::os::unix::fs::symlink("sub/dir", repo.join("link")).unwrap();
    run(&repo, &["add", "-A"]);
    run(&repo, &["commit", "-q", "-m", "link", "--no-gpg-sign"]);
    let prompt = prompt_after(&repo, &[], "link/../README.md", &[READ_README.to_string()]).await;
    assert!(
        prompt.contains("\nread sub/README.md\n```\n") && prompt.contains("THE OTHER FILE"),
        "{prompt}"
    );
    assert!(prompt.contains(README_SHOWN), "{prompt}");
}

#[tokio::test]
async fn a_run_that_timed_out_does_not_replace_a_finished_one() {
    let command = "if [ -f ran ]; then sleep 30; fi; touch ran; echo FINISHED";
    let slow = serde_json::json!([{"type": "run_tool", "tool": "bash",
        "input": {"command": command, "timeout_secs": 1}}])
    .to_string();
    let (_dir, repo, base) = init_repo();
    let work = make_work();
    let wt = fake_worktree(&repo, &base, work.id.clone());
    let stop = r#"[{"type":"need_help","reason":"stop"}]"#;
    let replies = [slow.as_str(), slow.as_str(), stop];
    let config = ImplementerConfig::default();
    let (_, prompts) = attempt(&work, &wt, config, |n, _| replies[n - 1].to_string()).await;
    let prompt = &prompts[2];
    assert!(prompt.contains("\"stdout\": \"FINISHED\\n\""), "{prompt}");
    assert!(prompt.contains("\"timed_out\": true"), "{prompt}");
}

#[tokio::test]
async fn the_note_about_dropped_paths_lists_twenty_and_counts_the_rest() {
    let (_dir, repo, _) = init_repo();
    let make = bash("for i in $(seq 100 134); do echo x > build-$i.o; done");
    let commit = r#"{"type":"commit_changes","message":"wip"}"#.to_string();
    let prompt = prompt_after(&repo, &["src/"], "README.md", &[make, commit]).await;
    assert!(
        prompt.contains("note: 35 out-of-scope path(s) were dropped"),
        "{prompt}"
    );
    assert_eq!(prompt.matches(".o\"").count(), 20, "{prompt}");
    assert!(prompt.contains("\"] and 15 more\n"), "{prompt}");
}

#[test]
fn a_short_path_list_is_not_counted() {
    let paths: Vec<String> = (0..20).map(|i| format!("f{i}")).collect();
    assert_eq!(super::list_paths(&paths), format!("{paths:?}"));
    assert_eq!(super::list_paths(&paths[..1]), r#"["f0"]"#);
}
