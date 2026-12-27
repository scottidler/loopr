//! Seam test: full `run_implementer` round-trip against a real
//! `store::Store` and a real git repo fixture. Fake LLM returns a
//! two-step script (RunTool then ProposeBundle); dispatch and
//! Bundle persistence run for real.

#![allow(clippy::unwrap_used)]

use std::path::{Path, PathBuf};
use std::process::Command as StdCommand;
use std::sync::Mutex;

use tempfile::TempDir;

use agents::{AttemptFiles, Deps, ImplementerConfig, ToolExecutor, run_implementer};
use context::{InlineContextBuilder, StateSummary};
use domain::Work;
use llm::{CallContext, ScriptedLlm, asks};
use store::Store;
use worktree::Worktree;

struct RecordedTools {
    calls: Mutex<Vec<(String, serde_json::Value)>>,
}

impl ToolExecutor for RecordedTools {
    async fn execute(
        &self,
        tool_name: &str,
        input: &serde_json::Value,
        _working_dir: &Path,
    ) -> Result<String, agents::DispatchError> {
        self.calls.lock().unwrap().push((tool_name.to_string(), input.clone()));
        Ok(format!("fake {tool_name} output"))
    }
}

fn init_repo() -> (TempDir, PathBuf, String) {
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

/// What an attempt does to files is not looked at here.
async fn attempt_files(worktree: &Worktree) -> AttemptFiles {
    AttemptFiles::begin(CallContext::default(), worktree).await
}

#[tokio::test]
async fn full_roundtrip_bundle_persists_in_real_store() {
    let (_dir, repo_path, sha) = init_repo();

    // Real Store at .loopr/taskstore/ under the repo.
    let store = Store::open(&repo_path).await.unwrap();
    let plan = domain::Plan::new("seam test plan".to_string());
    store.plans().create(plan.clone()).await.unwrap();
    let mut work = Work::new(plan.id.clone(), "do the thing".to_string());
    store.works().create(work.clone()).await.unwrap();

    // Real worktree via the worktree crate, using the Work's ID.
    let worktree_root = repo_path.parent().unwrap().join("seam-wts");
    std::fs::create_dir_all(&worktree_root).unwrap();
    let wt = Worktree::create(&repo_path, &worktree_root, work.id.clone(), 1, &sha).unwrap();

    // Finding 1: propose_bundle rejects a propose with no new commits.
    // RecordedTools is a fake (the echo writes nothing), so seed a dirty
    // in-scope change for propose_bundle's staging step to commit.
    std::fs::write(wt.path().join("feature.rs"), "fn main() {}\n").unwrap();

    // Fake LLM with a 2-step script.
    let llm = ScriptedLlm::new();
    llm.queue_turn(Ok(asks([("bash", serde_json::json!({ "command": "echo hi" }))])));
    llm.queue_turn(Ok(asks([(
        "propose_bundle",
        serde_json::json!({ "claims": ["did a thing"] }),
    )])));

    let tools = RecordedTools {
        calls: Mutex::new(Vec::new()),
    };

    let deps = Deps {
        llm,
        tools,
        store,
        context: InlineContextBuilder::new(),
        config: ImplementerConfig::default(),
        tool_schemas: vec![],
        state: StateSummary::default(),
        run_id: None,
        path_deny_patterns: Vec::new(),
        phase: None,
    };

    let bundle = run_implementer(&mut work, &wt, &deps, &mut attempt_files(&wt).await)
        .await
        .unwrap();

    // Bundle correctness.
    assert_eq!(bundle.work_id, work.id, "bundle.work_id must equal work.id");
    assert_eq!(bundle.claims, vec!["did a thing".to_string()]);
    assert!(!bundle.force_proposed);
    assert!(bundle.head_commit.is_some(), "head_commit captured");

    // Tool was invoked.
    {
        let calls = deps.tools.calls.lock().unwrap();
        assert_eq!(calls.len(), 1);
        assert_eq!(calls[0].0, "bash");
        assert_eq!(calls[0].1, serde_json::json!({"command": "echo hi"}));
    }

    // Real store: Bundle is queryable by work_id.
    let stored = deps.store.bundles().list_by_work_id(&work.id).await.unwrap();
    assert_eq!(stored.len(), 1, "exactly one bundle for this work");
    assert_eq!(stored[0].id, bundle.id);
    assert_eq!(stored[0].claims, bundle.claims);
    deps.store.close().await.unwrap();
}
