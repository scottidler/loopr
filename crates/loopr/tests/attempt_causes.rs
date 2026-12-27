//! Every way in which an attempt fails puts its cause and its reason on the
//! Work, through the real Implementer, Reviewer and integrator with a scripted
//! model.

#![allow(clippy::unwrap_used)]

mod common;

use std::collections::VecDeque;
use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use agents::{WorkSpawner, build_director_state};
use context::{ContextBuilder, InlineContextBuilder};
use domain::{BundleStatus, ChangedFiles, FailedAttempt, FailureCause, Plan, Work, WorkStatus};
use llm::{
    CallContext, FatalReason, LlmClient, LlmError, Message, StopReason, ToolCall, ToolSchema, Turn, Usage, asks,
};
use loopr::config::Config;
use loopr::daemon::context::DaemonSpawner;
use loopr::daemon::{DaemonContext, build_context};
use serde_json::{Value, json};
use telemetry::digest::process::ProcessSnapshot;
use telemetry::{ProcessId, SessionId};
use tempfile::TempDir;
use tools::SandboxMode;

use common::{init_git_repo, test_trace};

const ACCEPT: &str = r#"{"kind":"accept","summary":"fine","evidence":[]}"#;
const CHANGES: &str = r#"{"kind":"change_requested","summary":"nearly right","reasons":[
  {"severity":"error","file":"a.txt","message":"a line is missing"}]}"#;
const REJECT: &str = r#"{"kind":"reject","reason":"wrong approach"}"#;

type Tool = (&'static str, Value);

enum Does {
    Ask(Vec<Tool>),
    /// Stop without a tool, for this reason.
    Stop(StopReason),
    /// This reply is cut off inside its last request.
    CutOff(Vec<Tool>),
    Fail,
    Panic,
}

#[derive(Clone, Default)]
struct Script {
    implementer: Arc<Mutex<VecDeque<Does>>>,
    /// The last one is repeated.
    reviewer: Arc<Mutex<VecDeque<&'static str>>>,
    /// How much `llm.max-tokens` was raised. A reply that is cut off has exactly
    /// that many tokens.
    raised_by: Arc<AtomicU64>,
}

impl LlmClient for Script {
    async fn complete_with_tool(
        &self,
        _: &str,
        _: &str,
        _: ToolSchema,
        _: Option<&str>,
    ) -> Result<(ToolCall, Usage), LlmError> {
        unreachable!("no role here makes such a call")
    }

    async fn complete_free(&self, _: &str, _: &[Message], _: Option<&str>) -> Result<(String, Usage), LlmError> {
        assert_eq!(CallContext::current().role.as_deref(), Some("reviewer"));
        let mut verdicts = self.reviewer.lock().unwrap();
        let verdict = if verdicts.len() > 1 {
            verdicts.pop_front()
        } else {
            verdicts.front().copied()
        };
        Ok((verdict.expect("no verdict is left").to_string(), Usage::default()))
    }

    async fn converse(
        &self,
        _: &str,
        _: &[Message],
        _: &[ToolSchema],
        _: Option<&str>,
    ) -> Result<(Turn, Usage), LlmError> {
        let does = self
            .implementer
            .lock()
            .unwrap()
            .pop_front()
            .expect("the script is over");
        let turn = match does {
            Does::Ask(tools) => asks(tools),
            Does::Stop(stop_reason) => Turn {
                content: Vec::new(),
                stop_reason,
            },
            Does::CutOff(tools) => Turn {
                stop_reason: StopReason::MaxTokens,
                ..asks(tools)
            },
            Does::Fail => {
                return Err(LlmError::Fatal {
                    reason: FatalReason::BadRequest("no model for it".to_string()),
                });
            }
            Does::Panic => panic!("the model fell over"),
        };
        let usage = Usage {
            model: Some("claude-sonnet-4-6".to_string()),
            output_tokens: 1_000 + self.raised_by.load(Ordering::Relaxed),
            ..Usage::default()
        };
        Ok((turn, usage))
    }

    fn model(&self) -> &str {
        "scripted"
    }
}

fn write(content: &str) -> Tool {
    ("write", json!({ "path": "a.txt", "content": content }))
}

fn bash(command: &str) -> Tool {
    ("bash", json!({ "command": command }))
}

fn commit(message: &str) -> Tool {
    ("commit_changes", json!({ "message": message }))
}

fn propose() -> Tool {
    ("propose_bundle", json!({ "claims": ["it is there"] }))
}

fn help(reason: &str) -> Does {
    Does::Ask(vec![("need_help", json!({ "reason": reason }))])
}

fn proposes() -> Vec<Does> {
    vec![Does::Ask(vec![write("new\n"), propose()])]
}

fn git(repo: &Path, args: &[&str]) {
    let out = Command::new("git").arg("-C").arg(repo).args(args).output().unwrap();
    assert!(
        out.status.success(),
        "git {args:?}: {}",
        String::from_utf8_lossy(&out.stderr)
    );
}

struct Rig {
    dir: TempDir,
    ctx: Arc<DaemonContext<Script>>,
    script: Script,
    work: Work,
}

impl Rig {
    /// A daemon on a repo with the file `a.txt`, and a saved Work that owns it.
    async fn new(customize: impl FnOnce(&mut Config)) -> Self {
        let dir = TempDir::new().unwrap();
        init_git_repo(dir.path());
        std::fs::write(dir.path().join(".git/info/exclude"), ".loopr/\n.taskstore/\n").unwrap();
        std::fs::write(dir.path().join("a.txt"), "old\n").unwrap();
        git(dir.path(), &["add", "a.txt"]);
        git(dir.path(), &["commit", "-q", "-m", "a file"]);
        let mut config = Config::default();
        config.audit.enabled = false;
        config.tools.sandbox = SandboxMode::Off;
        config.integrator.require_validation = false;
        customize(&mut config);
        let script = Script::default();
        let ctx = build_context(
            dir.path().to_path_buf(),
            SessionId::parse("20260422-000000").unwrap(),
            "-test-attempt-causes".to_string(),
            ProcessId::parse("pc-causes").unwrap(),
            0,
            script.clone(),
            config,
            false,
            Arc::new(Mutex::new(ProcessSnapshot::new("test-stub-model"))),
            test_trace(dir.path()),
        )
        .await
        .unwrap();
        let mut plan = Plan::new("fail".to_string());
        plan.branch = Some("main".to_string());
        let mut work = Work::new(plan.id.clone(), "w".to_string());
        work.status = WorkStatus::Blocked;
        work.files = vec!["a.txt".to_string()];
        ctx.store.plans().create(plan).await.unwrap();
        ctx.store.works().create(work.clone()).await.unwrap();
        Self { dir, ctx, script, work }
    }

    fn spawner(&self) -> DaemonSpawner<Script> {
        DaemonSpawner(Arc::clone(&self.ctx))
    }

    /// The message with the state that the Director would get now.
    async fn told_to_the_director(&self) -> String {
        let state = build_director_state(&self.work.parent_id, &*self.ctx.store)
            .await
            .unwrap();
        let context = InlineContextBuilder::new().build_for_director(&state, &[], 100_000);
        context.unwrap().first_user_text().unwrap().to_string()
    }

    async fn saved(&self) -> Work {
        self.ctx.store.works().get(&self.work.id).await.unwrap()
    }

    /// Run attempt `number` until the Work is blocked. What the Reviewer accepts
    /// is integrated.
    async fn attempt(&self, number: u32, implementer: Vec<Does>, reviewer: &[&'static str]) -> Work {
        self.script.implementer.lock().unwrap().extend(implementer);
        *self.script.reviewer.lock().unwrap() = reviewer.iter().copied().collect();
        self.spawner()
            .override_work(self.work.id.clone(), WorkStatus::Ready, "again".to_string());
        let start = Instant::now();
        let mut accepted = false;
        loop {
            let work = self.saved().await;
            if work.attempt_count == number && work.status == WorkStatus::Blocked {
                return work;
            }
            let bundles = self.ctx.store.bundles().list_by_work_id(&self.work.id).await.unwrap();
            let reviewed = bundles.iter().find(|b| b.status == BundleStatus::Reviewed);
            if let (Some(bundle), false) = (reviewed, accepted) {
                accepted = true;
                self.spawner().accept_bundle(bundle.id.clone());
            }
            assert!(
                start.elapsed() < Duration::from_secs(20),
                "attempt {number} never ended: {work:?}"
            );
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    }
}

impl Drop for Rig {
    /// The run directory is under the real home folder.
    fn drop(&mut self) {
        let run = telemetry::session_run_dir(&self.ctx.session_id, &self.ctx.target_slug, &self.ctx.process_id);
        let _ = std::fs::remove_dir_all(run.unwrap().join("work").join(self.work.id.as_ref()));
    }
}

struct Case {
    cause: FailureCause,
    reason: &'static str,
    implementer: Vec<Does>,
    reviewer: Vec<&'static str>,
    config: fn(&mut Config),
    prepare: fn(&Path),
    own_edit: bool,
}

impl Case {
    fn new(cause: FailureCause, reason: &'static str, implementer: Vec<Does>) -> Self {
        Self {
            cause,
            reason,
            implementer,
            reviewer: Vec::new(),
            config: |_| {},
            prepare: |_| {},
            own_edit: false,
        }
    }

    /// The attempt proposes a Bundle, and this is what the Reviewer says.
    fn reviewed(cause: FailureCause, reason: &'static str, verdict: &'static str) -> Self {
        Self {
            reviewer: vec![verdict],
            own_edit: true,
            ..Self::new(cause, reason, proposes())
        }
    }

    fn with_config(self, config: fn(&mut Config)) -> Self {
        Self { config, ..self }
    }

    fn with_target(self, prepare: fn(&Path)) -> Self {
        Self { prepare, ..self }
    }

    fn with_edit(self) -> Self {
        Self { own_edit: true, ..self }
    }

    async fn check(self) {
        let name = self.cause.to_string();
        let rig = Rig::new(self.config).await;
        (self.prepare)(rig.dir.path());
        let work = rig.attempt(1, self.implementer, &self.reviewer).await;
        assert_eq!(work.blocked_cause, Some(self.cause.clone()));
        let blocked = work.blocked_reason.unwrap();
        assert!(blocked.contains(self.reason), "{name}: {blocked}");
        let [entry] = work.failed_attempts.as_slice() else {
            panic!("{name}: {:?}", work.failed_attempts);
        };
        assert_eq!((entry.attempt, &entry.cause), (1, &self.cause));
        assert!(entry.reason.contains(self.reason), "{name}: {}", entry.reason);
        assert_eq!(entry.implementer_run.as_deref(), Some("pc-causes"), "{name}");
        assert_eq!(entry.changed_files.own_edit(), Some(self.own_edit), "{name}");
        let bundles = rig.ctx.store.bundles().list_by_work_id(&rig.work.id).await.unwrap();
        assert_eq!(entry.bundle_id.as_ref(), bundles.first().map(|b| &b.id), "{name}");
        assert_eq!(bundles.is_empty(), self.reviewer.is_empty(), "{name}");
    }
}

fn integration(kind: &str, validated: bool) -> FailureCause {
    FailureCause::IntegrationFailed {
        kind: Some(kind.to_string()),
        validated: Some(validated),
    }
}

fn one_round(config: &mut Config) {
    config.agents.implementer.max_iterations = 1;
}

/// A hook that puts a file out of scope into every commit.
fn hook_adds_a_file(target: &Path) {
    let hook = target.join(".git/hooks/pre-commit");
    std::fs::create_dir_all(hook.parent().unwrap()).unwrap();
    std::fs::write(&hook, "#!/bin/sh\necho x > stray.txt\ngit add stray.txt\n").unwrap();
    std::fs::set_permissions(&hook, std::fs::Permissions::from_mode(0o755)).unwrap();
}

async fn check(cases: Vec<Case>) {
    for case in cases {
        case.check().await;
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn every_end_of_a_review_or_an_integration_is_on_the_work() {
    check(vec![
        Case::reviewed(FailureCause::ChangesRequested, "nearly right", CHANGES),
        Case::reviewed(FailureCause::Rejected, "wrong approach", REJECT),
        Case::reviewed(FailureCause::ReviewerGaveUp, "parse-retry exhausted", "I like it"),
        Case::reviewed(
            FailureCause::environment("no-such-command"),
            "no-such-command",
            "unused",
        )
        .with_config(|config| config.agents.reviewer.check_commands = vec!["no-such-command".to_string()]),
        Case::reviewed(
            integration("dirty-working-tree", false),
            "working tree is dirty",
            ACCEPT,
        )
        .with_target(|target| std::fs::write(target.join("a.txt"), "the operator is editing").unwrap()),
        Case::reviewed(integration("validation-failed", true), "`false` exited", ACCEPT)
            .with_config(|config| config.integrator.validation_commands = vec!["false".to_string()]),
    ])
    .await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn every_limit_of_an_attempt_is_on_the_work() {
    let tool = |name: &str| name.to_string();
    let same = || bash("true");
    let absent = |n: u32| Does::Ask(vec![("read", json!({ "path": format!("absent-{n}") }))]);
    let quiet = || Does::Stop(StopReason::EndTurn);
    check(vec![
        Case::new(
            FailureCause::RoundsUsedUp { limit: 1 },
            "iteration cap reached",
            vec![Does::Ask(vec![same()])],
        )
        .with_config(one_round),
        Case::new(FailureCause::NoToolUsed, "stopped twice", vec![quiet(), quiet()]),
        Case::new(
            FailureCause::ActionRepeated { tool: tool("bash") },
            "same action repeated 3 times",
            vec![Does::Ask(vec![same(), same(), same()])],
        ),
        Case::new(
            FailureCause::RepliesCutOff {
                limit: tool("llm.max-tokens 1000"),
            },
            "4 replies in a row were cut off",
            (0..4).map(|_| Does::CutOff(vec![write("half")])).collect(),
        ),
        Case::new(
            FailureCause::ToolsFailed { tool: tool("read") },
            "every tool failed in 5 rounds",
            (0..5).map(absent).collect(),
        ),
        Case::new(FailureCause::CostCap, "cost cap", vec![Does::Ask(vec![same()])])
            .with_config(|config| config.budgets.per_work_cost_usd = Some(0.001)),
    ])
    .await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn every_other_end_of_an_attempt_is_on_the_work() {
    check(vec![
        Case::new(
            FailureCause::AskedForHelp,
            "which lock?",
            vec![Does::Ask(vec![write("x\n")]), help("which lock?")],
        )
        .with_edit(),
        Case::new(
            FailureCause::ModelRefused,
            "refused",
            vec![Does::Stop(StopReason::Refusal)],
        ),
        Case::new(
            FailureCause::NothingToPropose,
            "no in-scope change",
            vec![Does::Ask(vec![
                write("new\n"),
                commit("there"),
                write("old\n"),
                commit("and back"),
            ])],
        )
        .with_config(one_round),
        Case::new(
            FailureCause::OutOfScope,
            "stray.txt",
            vec![Does::Ask(vec![write("new\n")])],
        )
        .with_config(one_round)
        .with_target(hook_adds_a_file)
        .with_edit(),
        Case::new(FailureCause::LlmError, "no model for it", vec![Does::Fail]),
        Case::new(
            FailureCause::GitError,
            "dispatch error",
            vec![Does::Ask(vec![write("new\n"), commit("a\u{0}b")])],
        )
        .with_edit(),
        Case::new(
            FailureCause::Crashed,
            "the model fell over",
            vec![Does::Ask(vec![write("new\n")]), Does::Panic],
        )
        .with_edit(),
    ])
    .await;
}

/// The Implementer names what makes two failures the same, so the comparison is
/// made here with what it wrote.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn another_failed_tool_or_a_raised_limit_is_not_the_same_failure() {
    let bad = |tool: &str, n: u32| match tool {
        "read" => ("read", json!({ "path": format!("absent-{n}") })),
        _ => (
            "edit",
            json!({ "path": "a.txt", "old_string": format!("absent {n}"), "new_string": "x" }),
        ),
    };
    // Every reply ends in a commit that does not run.
    let failing = |tool: &str| {
        (0..5)
            .map(|n| Does::Ask(vec![bad(tool, n), commit("it works")]))
            .collect()
    };
    let cut_off = || (0..4).map(|_| Does::CutOff(vec![write("half")])).collect();

    let rig = Rig::new(|_| {}).await;
    rig.attempt(1, failing("read"), &[]).await;
    let work = rig.attempt(2, failing("edit"), &[]).await;
    assert_eq!(work.no_retry(), None, "{:?}", work.failed_attempts);
    let work = rig.attempt(3, failing("edit"), &[]).await;
    assert!(work.no_retry().is_some(), "{:?}", work.failed_attempts);

    rig.attempt(4, cut_off(), &[]).await;
    rig.script.raised_by.store(1_000, Ordering::Relaxed);
    let work = rig.attempt(5, cut_off(), &[]).await;
    assert_eq!(work.no_retry(), None, "{:?}", work.failed_attempts);
    let work = rig.attempt(6, cut_off(), &[]).await;
    assert!(work.no_retry().is_some(), "{:?}", work.failed_attempts);
}

fn numbered(attempts: &[FailedAttempt]) -> Vec<(u32, String, bool)> {
    let entry = |a: &FailedAttempt| (a.attempt, a.cause.to_string(), a.bundle_id.is_some());
    attempts.iter().map(entry).collect()
}

/// Attempt 2 gets the code of attempt 1 and makes no edit. The reason on the
/// Work is always that of the newest attempt.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_list_grows_by_one_with_every_attempt() {
    let rig = Rig::new(|_| {}).await;
    let first = vec![Does::Ask(vec![write("half\n")]), help("which lock?")];
    rig.attempt(1, first, &[]).await;
    let work = rig.attempt(2, vec![Does::Fail], &[]).await;
    let kept = work.failed_attempts;
    assert_eq!(
        numbered(&kept),
        [
            (1, "asked-for-help".to_string(), false),
            (2, "llm-error".to_string(), false)
        ]
    );
    let ChangedFiles::Known { files, .. } = &kept[1].changed_files else {
        panic!("unknown");
    };
    assert_eq!((files.len(), files[0].own_edit), (1, false), "carried, and not edited");
    assert_eq!(kept[1].differs_from(&kept[0]).unwrap(), Vec::<&str>::new());

    let work = rig.attempt(3, proposes(), &[REJECT]).await;
    assert_eq!(
        work.failed_attempts[..2],
        kept[..],
        "the older entries stay as they are"
    );
    assert_eq!(
        numbered(&work.failed_attempts[2..]),
        [(3, "rejected".to_string(), true)]
    );
    assert_eq!(work.blocked_cause, Some(FailureCause::Rejected));
    let reason = work.blocked_reason.unwrap();
    assert!(
        reason.contains("wrong approach") && !reason.contains("which lock?"),
        "{reason}"
    );
    assert_eq!(work.failed_attempts[2].differs_from(&kept[1]).unwrap(), ["a.txt"]);
}

/// From the records that the real agents and the integrator wrote.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_director_is_told_how_every_attempt_ended() {
    let rig = Rig::new(|config| {
        config.integrator.validation_commands = vec!["echo half of it is missing; exit 3".to_string()];
    })
    .await;
    rig.attempt(1, proposes(), &[CHANGES]).await;
    rig.attempt(2, proposes(), &[REJECT]).await;
    rig.attempt(3, proposes(), &[ACCEPT]).await;
    let told = rig.told_to_the_director().await;
    let mut rest = told.as_str();
    for text in [
        "### Why these Works are Blocked",
        "Allowed files: `a.txt`\n",
        "\nAttempt 1: changes-requested\nChanged files:\n- `a.txt` +",
        "nearly right",
        "[error] a.txt: a line is missing",
        "\nAttempt 2: rejected\n",
        "wrong approach",
        "\nAttempt 3: integration-failed\n",
        "`echo half of it is missing; exit 3` ended with:\n    half of it is missing\n",
    ] {
        let at = rest
            .find(text)
            .unwrap_or_else(|| panic!("{text:?} is missing or too early: {told}"));
        rest = &rest[at + text.len()..];
    }
}

/// Neither an order of the operator nor a dependency says something about an
/// attempt.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_dependency_that_gave_up_adds_no_entry() {
    let rig = Rig::new(|_| {}).await;
    let mut dependent = Work::new(rig.work.parent_id.clone(), "after it".to_string());
    dependent.dependencies = vec![rig.work.id.clone()];
    let id = dependent.id.clone();
    rig.ctx.store.works().create(dependent).await.unwrap();
    rig.spawner()
        .override_work(rig.work.id.clone(), WorkStatus::Abandoned, "give up".to_string());
    let start = Instant::now();
    let blocked = loop {
        let work = rig.ctx.store.works().get(&id).await.unwrap();
        if work.status == WorkStatus::Blocked {
            break work;
        }
        assert!(start.elapsed() < Duration::from_secs(20), "never blocked: {work:?}");
        tokio::time::sleep(Duration::from_millis(5)).await;
    };
    assert_eq!(blocked.blocked_cause, Some(FailureCause::DependencyGaveUp));
    assert!(blocked.blocked_reason.unwrap().contains(rig.work.id.as_ref()));
    assert!(blocked.failed_attempts.is_empty());
    let told = rig.told_to_the_director().await;
    let shown = format!(
        "dependency-gave-up\nHow it ended:\n    dep {} reached Abandoned",
        rig.work.id
    );
    assert!(told.contains(&shown), "{told}");
}
