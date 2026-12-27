//! An attempt that ends without a Bundle leaves its edits on its branch, and
//! a line in the trace that says where they are.

#![allow(clippy::unwrap_used)]

mod common;

use std::collections::VecDeque;
use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::process::Command;
use std::sync::{Arc, Mutex};

use domain::{Plan, Work, WorkStatus};
use llm::{FatalReason, LlmClient, LlmError, Message, ToolCall, ToolSchema, Turn, Usage, asks};
use loopr::config::Config;
use loopr::daemon::build_context;
use serde_json::{Value, json};
use telemetry::digest::process::ProcessSnapshot;
use telemetry::{ProcessId, SessionId};
use tempfile::TempDir;
use tools::SandboxMode;
use worktree::AttemptCleanupPolicy;

use common::{init_git_repo, test_trace, test_trace_path};

/// A tool that the model asks for: its name and input.
type Tool = (&'static str, Value);

/// What the model does when it is called.
enum Does {
    Ask(Vec<Tool>),
    Fail,
    Panic,
}

struct Script(Mutex<VecDeque<Does>>);

impl LlmClient for Script {
    async fn complete_with_tool(
        &self,
        _: &str,
        _: &str,
        _: ToolSchema,
        _: Option<&str>,
    ) -> Result<(ToolCall, Usage), LlmError> {
        unreachable!("only the decomposer makes such a call")
    }

    async fn complete_free(&self, _: &str, _: &[Message], _: Option<&str>) -> Result<(String, Usage), LlmError> {
        unreachable!("no summary is due here")
    }

    async fn converse(
        &self,
        _: &str,
        _: &[Message],
        _: &[ToolSchema],
        _: Option<&str>,
    ) -> Result<(Turn, Usage), LlmError> {
        let turn = self.0.lock().unwrap().pop_front().expect("the script is over");
        match turn {
            Does::Ask(tools) => Ok((asks(tools), Usage::default())),
            Does::Fail => Err(LlmError::Fatal {
                reason: FatalReason::BadRequest("no model for it".to_string()),
            }),
            Does::Panic => panic!("the model fell over"),
        }
    }
}

fn write(path: &str, content: &str) -> Tool {
    ("write", json!({ "path": path, "content": content }))
}

fn git(repo: &Path, args: &[&str]) -> String {
    let out = Command::new("git").arg("-C").arg(repo).args(args).output().unwrap();
    assert!(
        out.status.success(),
        "git {args:?}: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8_lossy(&out.stdout).trim().to_string()
}

struct Failed {
    dir: TempDir,
    branch: String,
    /// The data of the `attempt` line.
    line: Value,
}

impl Failed {
    fn target(&self) -> &Path {
        self.dir.path()
    }

    fn head(&self) -> String {
        git(self.target(), &["rev-parse", &self.branch])
    }

    /// `git show <branch>:<path>`
    fn on_branch(&self, path: &str) -> String {
        git(self.target(), &["show", &format!("{}:{path}", self.branch)])
    }

    fn paths_on_branch(&self) -> String {
        git(self.target(), &["diff", "--name-only", "main", &self.branch])
    }
}

/// Run one attempt of a Work with the scope `src/` through the daemon, until
/// the Work is `Blocked`.
async fn failed_attempt(turns: Vec<Does>, customize: impl FnOnce(&Path, &mut Config)) -> Failed {
    let dir = TempDir::new().unwrap();
    let target = dir.path().to_path_buf();
    init_git_repo(&target);
    let mut config = Config::default();
    config.audit.enabled = false;
    config.tools.sandbox = SandboxMode::Off;
    config.integrator.require_validation = false;
    customize(&target, &mut config);
    let ctx = build_context(
        target.clone(),
        SessionId::parse("20260422-000000").unwrap(),
        "-test-failed-attempt".to_string(),
        ProcessId::parse("pc-failed").unwrap(),
        0,
        Script(Mutex::new(turns.into())),
        config,
        false,
        Arc::new(Mutex::new(ProcessSnapshot::new("test-stub-model"))),
        test_trace(&target),
    )
    .await
    .unwrap();
    let mut plan = Plan::new("fail".to_string());
    plan.branch = Some("main".to_string());
    let mut work = Work::new(plan.id.clone(), "w".to_string());
    (work.status, work.attempt_count) = (WorkStatus::Ready, 1);
    work.files = vec!["src/".to_string()];
    ctx.store.plans().create(plan).await.unwrap();
    ctx.store.works().create(work.clone()).await.unwrap();

    tokio::spawn(Arc::clone(&ctx).spawn_implementer_for_work(work.clone()))
        .await
        .unwrap();

    // The run directory is under the real home folder.
    let run_dir = telemetry::session_run_dir(&ctx.session_id, &ctx.target_slug, &ctx.process_id).unwrap();
    std::fs::remove_dir_all(run_dir.join("work").join(work.id.as_ref())).unwrap();

    let blocked = ctx.store.works().get(&work.id).await.unwrap();
    assert_eq!(blocked.status, WorkStatus::Blocked);
    let lines: Vec<Value> = std::fs::read_to_string(test_trace_path(&target))
        .unwrap()
        .lines()
        .map(|l| serde_json::from_str(l).unwrap())
        .collect();
    let mut attempts: Vec<&Value> = lines.iter().filter(|l| l["kind"] == "attempt").collect();
    assert_eq!(attempts.len(), 1);
    let attempt = attempts.remove(0);
    assert_eq!(attempt["work"], work.id.to_string());
    assert_eq!(attempt["attempt"], 1);
    let branch = format!("loopr/wk-{}-1", work.id);
    assert_eq!(attempt["data"]["branch"], branch);
    Failed {
        dir,
        branch,
        line: attempt["data"].clone(),
    }
}

/// Each way to end, with a policy that removes the worktree and with one that
/// leaves it.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn failed_attempt_leaves_its_edits_on_the_branch_whatever_ended_it() {
    let edit = || Does::Ask(vec![write("src/a.txt", "half done\n")]);
    let same = ("bash", json!({ "command": "true" }));
    let ways = [
        (vec![edit(), Does::Fail], "error", "no model for it"),
        (vec![edit(), Does::Panic], "panic", "the model fell over"),
        (
            vec![edit(), Does::Ask(vec![same.clone(), same.clone(), same])],
            "error",
            "action repeated",
        ),
        (
            vec![
                edit(),
                Does::Ask(vec![("need_help", json!({ "reason": "what is a.txt?" }))]),
            ],
            "error",
            "what is a.txt?",
        ),
    ];
    let policies = [
        AttemptCleanupPolicy::Immediate,
        AttemptCleanupPolicy::OnRunEnd,
        AttemptCleanupPolicy::OnWorkTerminal,
        AttemptCleanupPolicy::Never,
    ];
    for ((turns, outcome, reason), policy) in ways.into_iter().zip(policies) {
        let failed = failed_attempt(turns, |_, config| config.worktree.cleanup_policy = policy).await;
        assert_eq!(failed.on_branch("src/a.txt"), "half done", "{reason}");
        assert_eq!(failed.line["outcome"], outcome);
        let recorded = failed.line["reason"].as_str().unwrap();
        assert!(recorded.contains(reason), "{recorded}");
        assert_eq!(failed.line["head_commit"], failed.head());
        assert_eq!(failed.line["base_commit"], git(failed.target(), &["rev-parse", "main"]));
        assert_eq!(failed.line["created"], json!(["src/a.txt"]));
        assert_eq!(failed.line["not_kept"], Value::Null);
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn failed_attempt_that_committed_by_itself_returns_that_commit() {
    let turns = vec![
        Does::Ask(vec![
            write("src/a.txt", "x\n"),
            ("commit_changes", json!({ "message": "the agent's own" })),
        ]),
        Does::Fail,
    ];
    let failed = failed_attempt(turns, |_, _| {}).await;
    assert_eq!(
        git(failed.target(), &["log", "-1", "--format=%s", &failed.branch]),
        "the agent's own"
    );
    assert_eq!(failed.line["head_commit"], failed.head());
    assert_eq!(failed.line["created"], json!(["src/a.txt"]));
}

/// `--no-verify` would not stop this hook.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn failed_attempt_is_kept_against_a_hook_that_refuses() {
    let turns = vec![Does::Ask(vec![write("src/a.txt", "x\n")]), Does::Fail];
    let failed = failed_attempt(turns, |target, _| {
        let hooks = target.join(".git/test-hooks");
        std::fs::create_dir_all(&hooks).unwrap();
        let hook = hooks.join("prepare-commit-msg");
        std::fs::write(&hook, "#!/bin/sh\necho no >&2\nexit 1\n").unwrap();
        std::fs::set_permissions(&hook, std::fs::Permissions::from_mode(0o755)).unwrap();
        git(target, &["config", "core.hooksPath", hooks.to_str().unwrap()]);
        // It does refuse.
        let commit = Command::new("git")
            .arg("-C")
            .arg(target)
            .args(["commit", "--no-verify", "--allow-empty", "-m", "x"])
            .output()
            .unwrap();
        assert!(!commit.status.success());
    })
    .await;
    assert_eq!(failed.on_branch("src/a.txt"), "x");
    assert_eq!(failed.line["not_kept"], Value::Null);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn failed_attempt_over_a_limit_is_in_the_trace_only() {
    let turns = || {
        vec![
            Does::Ask(vec![
                write("src/a.txt", "small\n"),
                write("src/b.txt", &"long\n".repeat(50)),
            ]),
            Does::Fail,
        ]
    };
    type Limit = fn(&mut Config);
    let limits: [(Limit, &str); 2] = [
        (
            |c| c.agents.implementer.max_force_propose_file_size_bytes = 100,
            "src/b.txt is 250 bytes (max 100)",
        ),
        (
            |c| c.agents.implementer.max_force_propose_files = 1,
            "2 in-scope files exceeds max 1",
        ),
    ];
    for (limit, why) in limits {
        let failed = failed_attempt(turns(), |_, config| limit(config)).await;
        assert_eq!(failed.head(), git(failed.target(), &["rev-parse", "main"]));
        assert_eq!(failed.line["not_kept"], why);
        let patch = failed.line["patch"].as_str().unwrap();
        assert!(patch.contains("+small\n") && patch.contains("+long\n"), "{patch}");
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn failed_attempt_names_what_is_out_of_scope_and_does_not_commit_it() {
    let turns = vec![
        Does::Ask(vec![write("src/a.txt", "x\n"), write("stray.txt", "stray\n")]),
        Does::Fail,
    ];
    let failed = failed_attempt(turns, |_, _| {}).await;
    assert_eq!(failed.paths_on_branch(), "src/a.txt");
    assert_eq!(failed.line["left_out"], json!(["stray.txt"]));
    assert_eq!(failed.line["created"], json!(["src/a.txt", "stray.txt"]));
    assert!(failed.line["patch"].as_str().unwrap().contains("+stray\n"));
}
