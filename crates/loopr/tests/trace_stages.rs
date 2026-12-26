//! Each run of a pipeline stage leaves one input and one output line in the
//! trace, on every way out.

#![allow(clippy::unwrap_used)]

mod common;

use std::collections::HashMap;
use std::path::Path;
use std::process::Command;
use std::sync::Arc;
use std::time::{Duration, Instant};

use domain::{Bundle, BundleStatus, Plan, Work, WorkStatus};
use ipc::MethodName;
use llm::{
    CallContext, FatalReason, LlmClient, LlmError, Message, MessageContent, ScriptedLlm, ToolCall, ToolSchema, Turn,
    Usage, asks,
};
use loopr::config::Config;
use loopr::daemon::{DaemonContext, DaemonHandle, build_context, serve_core};
use loopr::transport::{ClientTimeouts, IpcClient};
use serde_json::{Value, json};
use telemetry::digest::process::ProcessSnapshot;
use telemetry::{ProcessId, SessionId};
use tempfile::TempDir;
use tools::SandboxMode;

use common::{init_git_repo, test_trace, test_trace_path};

fn write() -> Turn {
    asks([
        (
            "write",
            json!({ "path": "VERSION.md", "content": "v1
" }),
        ),
        ("bash", json!({ "command": "test -f VERSION.md" })),
        ("propose_bundle", json!({ "claims": ["added VERSION.md"] })),
    ])
}

fn propose_only() -> Turn {
    asks([
        ("bash", json!({ "command": "test -f VERSION.md" })),
        ("propose_bundle", json!({ "claims": ["VERSION.md is right as it is"] })),
    ])
}

const CHANGES: &str = r#"{"kind":"change_requested","summary":"evidence is missing","reasons":[
  {"severity":"error","file":"VERSION.md","message":"no run covers criterion 1"}]}"#;
const ACCEPT: &str = r#"{"kind":"accept","summary":"ok","evidence":[{"criterion":1,"sources":[{"run":1}]}]}"#;

/// What the model does when a given role calls it.
#[derive(Clone, Copy)]
enum Break {
    Panic,
    Error,
    Hang,
    Say(&'static str),
}

/// Scripts the roles, except that the Director accepts what was reviewed and
/// retries what is blocked.
struct StageLlm {
    script: ScriptedLlm,
    broken: Option<(&'static str, Break)>,
}

impl StageLlm {
    /// `turns` are the implementer's, `replies` the reviewer's.
    fn new(turns: Vec<Turn>, replies: &[&str], broken: Option<(&'static str, Break)>) -> Self {
        let script = ScriptedLlm::new();
        script.queue_tool(Ok(ToolCall {
            tool_name: "submit_decomposition".to_string(),
            input: json!({ "children": [{
                "title": "Add VERSION.md",
                "content": "Create VERSION.md.",
                "dependencies": [],
                "acceptance_criteria": ["VERSION.md exists"],
                "files": ["VERSION.md"],
            }]}),
        }));
        for turn in turns {
            script.queue_turn(Ok(turn));
        }
        for reply in replies {
            script.queue_free(Ok(reply.to_string()));
        }
        Self { script, broken }
    }

    /// `Some` when this role gets a reply that is not in the script.
    async fn break_role(&self, role: Option<&str>) -> Result<Option<String>, LlmError> {
        match self.broken {
            Some((broken, how)) if role == Some(broken) => match how {
                Break::Panic => panic!("the model of the {broken} fell over"),
                Break::Error => Err(LlmError::Fatal {
                    reason: FatalReason::BadRequest("no model for it".to_string()),
                }),
                Break::Hang => std::future::pending().await,
                Break::Say(reply) => Ok(Some(reply.to_string())),
            },
            _ => Ok(None),
        }
    }
}

impl LlmClient for StageLlm {
    async fn complete_with_tool(
        &self,
        system: &str,
        user: &str,
        tool: ToolSchema,
        model: Option<&str>,
    ) -> Result<(ToolCall, Usage), LlmError> {
        self.break_role(CallContext::current().role.as_deref()).await?;
        self.script.complete_with_tool(system, user, tool, model).await
    }

    async fn complete_free(
        &self,
        system: &str,
        messages: &[Message],
        model: Option<&str>,
    ) -> Result<(String, Usage), LlmError> {
        let role = CallContext::current().role;
        if let Some(reply) = self.break_role(role.as_deref()).await? {
            return Ok((reply, Usage::default()));
        }
        if role.as_deref() != Some("director") {
            return self.script.complete_free(system, messages, model).await;
        }
        let Some(MessageContent::Text { text }) = messages.last().and_then(|m| m.content.first()) else {
            panic!("the Director's prompt has no text");
        };
        let id_on_line = |status: &str, prefix: &str| {
            text.lines().filter(|l| l.contains(status)).find_map(|l| {
                l.split(|c: char| !c.is_alphanumeric() && c != '-')
                    .find(|t| t.starts_with(prefix) && t.len() > prefix.len())
            })
        };
        let action = if let Some(id) = id_on_line("Reviewed", "bd-") {
            json!({ "action": "accept_bundle", "bundle_id": id })
        } else if let Some(id) = id_on_line("Blocked", "wk-") {
            json!({ "action": "override_work", "work_id": id, "target_status": "Ready", "reason": "again" })
        } else {
            json!({ "action": "done", "summary": "waiting" })
        };
        Ok((json!([action]).to_string(), Usage::default()))
    }

    async fn converse(
        &self,
        system: &str,
        messages: &[Message],
        tools: &[ToolSchema],
        model: Option<&str>,
    ) -> Result<(Turn, Usage), LlmError> {
        self.break_role(CallContext::current().role.as_deref()).await?;
        self.script.converse(system, messages, tools, model).await
    }
}

/// The two lines of one run of a stage.
#[derive(Debug)]
struct Run {
    input: Value,
    output: Value,
}

impl Run {
    fn outcome(&self) -> &str {
        self.output["data"]["outcome"].as_str().unwrap()
    }

    fn error(&self) -> &str {
        self.output["data"]["error"].as_str().unwrap()
    }
}

fn lines(target: &Path, kind: &str) -> Vec<Value> {
    std::fs::read_to_string(test_trace_path(target))
        .unwrap_or_default()
        .lines()
        .filter_map(|l| serde_json::from_str::<Value>(l).ok())
        .filter(|l| l["kind"] == kind)
        .collect()
}

/// The finished runs in the order of their inputs. Panics on an input that
/// follows an open one of the same run, and on an output without an input.
fn finished_runs(target: &Path) -> (Vec<(usize, Run)>, usize) {
    let mut open: HashMap<String, (usize, Value)> = HashMap::new();
    let mut runs = Vec::new();
    for (at, line) in lines(target, "stage").into_iter().enumerate() {
        let of = [&line["work"], &line["attempt"], &line["bundle"]].map(Value::to_string);
        let key = format!("{} {} {}", line["data"]["stage"], line["data"]["try"], of.join(" "));
        if line["data"]["event"] == "input" {
            assert!(open.insert(key.clone(), (at, line)).is_none(), "two inputs: {key}");
        } else {
            let (at, input) = open
                .remove(&key)
                .unwrap_or_else(|| panic!("an output without an input: {line}"));
            runs.push((at, Run { input, output: line }));
        }
    }
    runs.sort_by_key(|(at, _)| *at);
    (runs, open.len())
}

/// The runs of `stage`, once nothing runs any more.
fn runs_of(target: &Path, stage: &str) -> Vec<Run> {
    let (runs, open) = finished_runs(target);
    assert_eq!(open, 0, "inputs without an output");
    runs.into_iter()
        .map(|(_, run)| run)
        .filter(|r| r.input["data"]["stage"] == stage)
        .collect()
}

/// The Director's last pass: it finds the goal done, or the Plan complete
/// already.
fn last_pass(run: &Run) -> bool {
    let output = &run.output["data"]["output"];
    output["goal_done"] == true || output["plan_inactive"] == true
}

/// Wait until the trace holds a finished run that `wanted` accepts.
async fn wait_for_run(target: &Path, wanted: impl Fn(&Run) -> bool) {
    let deadline = Instant::now() + Duration::from_secs(30);
    while Instant::now() < deadline {
        if finished_runs(target).0.iter().any(|(_, run)| wanted(run)) {
            return;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    panic!("the run never came: {:#?}", lines(target, "stage"));
}

/// A daemon context on a fresh git repo. `process` names the run directory.
async fn context_for(
    llm: StageLlm,
    process: &str,
    customize: impl FnOnce(&mut Config),
) -> (TempDir, Arc<DaemonContext<StageLlm>>) {
    let dir = TempDir::new().unwrap();
    let target = dir.path().to_path_buf();
    init_git_repo(&target);
    let mut config = Config::default();
    config.tools.sandbox = SandboxMode::Off;
    // Fewer passes in the trace than with no interval at all.
    config.agents.director.poll_interval_secs = 1;
    config.agents.director.idle_interval_secs = 1;
    config.agents.director.needs_operator_grace_iters = u32::MAX;
    config.integrator.require_validation = false;
    customize(&mut config);
    let ctx = build_context(
        target.clone(),
        SessionId::parse("20260422-000000").unwrap(),
        "-test-trace-stages".to_string(),
        ProcessId::parse(process).unwrap(),
        0,
        llm,
        config,
        false,
        Arc::new(std::sync::Mutex::new(ProcessSnapshot::new("test-stub-model"))),
        test_trace(&target),
    )
    .await
    .unwrap();
    (dir, ctx)
}

/// Serve a Plan until a run comes that `wanted` accepts, then stop the daemon,
/// so that every stage has ended.
async fn run_plan(llm: StageLlm, customize: impl FnOnce(&mut Config), wanted: impl Fn(&Run) -> bool) -> TempDir {
    let (dir, ctx) = context_for(llm, "pc-stage1", customize).await;
    let handle = DaemonHandle::from_context(&ctx);
    let task = tokio::spawn(serve_core(ctx));
    let deadline = Instant::now() + Duration::from_secs(5);
    while !handle.socket_path().exists() && Instant::now() < deadline {
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    let mut client = IpcClient::connect(handle.socket_path(), ClientTimeouts::default())
        .await
        .unwrap();
    client.handshake(None).await.unwrap();
    client
        .request(MethodName::PlanCreate, json!({ "goal": "Add VERSION.md" }))
        .await
        .unwrap();
    drop(client);
    wait_for_run(dir.path(), wanted).await;
    handle.shutdown();
    drop(task.await.unwrap().unwrap());
    dir
}

/// A saved Work of a saved Plan, with the Plan's integration branch.
async fn saved_work(ctx: &DaemonContext<StageLlm>, status: WorkStatus) -> Work {
    let plan = Plan::new("stages".to_string());
    git(&ctx.target, &["branch", &format!("loopr/plan-{}", plan.id)]);
    let mut work = Work::new(plan.id.clone(), "w".to_string());
    (work.status, work.attempt_count) = (status, 1);
    ctx.store.plans().create(plan).await.unwrap();
    ctx.store.works().create(work.clone()).await.unwrap();
    work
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

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn trace_stage_shows_what_went_into_and_out_of_a_plan_with_a_retry() {
    let llm = StageLlm::new(vec![write(), propose_only()], &[CHANGES, ACCEPT], None);
    let dir = run_plan(
        llm,
        |config| {
            // Names only: the values are the ones of whoever runs the test.
            config.integrator.validation_commands = vec!["env | cut -d= -f1".to_string()];
            config.llm.api_key_env = "CARGO_MANIFEST_DIR".to_string();
        },
        last_pass,
    )
    .await;
    let target = dir.path();

    let decompose = runs_of(target, "decompose");
    assert_eq!(decompose.len(), 1);
    assert_eq!(decompose[0].input["data"]["input"]["plan"]["goal"], "Add VERSION.md");
    assert_eq!(decompose[0].input["data"]["input"]["config"]["max-children"], 10);
    let saved = std::fs::read_to_string(target.join(".loopr/taskstore/works.jsonl")).unwrap();
    let work_id = &decompose[0].output["data"]["output"]["works"][0]["id"];
    assert!(saved.contains(work_id.as_str().unwrap()));

    let implement = runs_of(target, "implement");
    assert_eq!(implement.len(), 2);
    let first = &implement[0].input["data"]["input"];
    assert_eq!(first["work"]["id"], *work_id);
    assert_eq!(first["base_commit"], git(target, &["rev-parse", "main"]));
    assert_eq!(first["branch"], format!("loopr/wk-{}-1", work_id.as_str().unwrap()));
    assert_eq!(first["feedback"], Value::Null);
    assert_eq!(first["prior_work"], Value::Null);
    assert_eq!(implement[0].input["attempt"], 1);
    let first_bundle = &implement[0].output["data"]["output"]["bundle"];
    assert_eq!(first_bundle["paths"], json!(["VERSION.md"]));
    let second = &implement[1].input;
    assert_eq!(second["attempt"], 2);
    let second = &second["data"]["input"];
    assert!(
        second["feedback"]
            .as_str()
            .unwrap()
            .contains("no run covers criterion 1")
    );
    assert_eq!(
        second["prior_work"],
        json!({ "source": { "bundle": first_bundle["id"] }, "state": { "carried": { "paths": ["VERSION.md"] } } })
    );

    // The first attempt wrote the file. The second one got it carried in.
    let attempts = lines(target, "attempt");
    let data = attempts.iter().map(|a| (&a["attempt"], &a["data"]));
    let created: Vec<_> = data
        .map(|(n, d)| (n.as_u64().unwrap(), d["outcome"].as_str().unwrap(), &d["created"]))
        .collect();
    assert_eq!(
        created,
        [(1, "bundle", &json!(["VERSION.md"])), (2, "bundle", &json!([]))]
    );
    assert!(attempts[1]["data"]["patch"].as_str().unwrap().contains("+v1\n"));

    let review = runs_of(target, "review");
    assert_eq!(review.len(), 2);
    assert_eq!(review[0].input["data"]["input"]["bundle"]["id"], first_bundle["id"]);
    assert_eq!(review[0].input["data"]["input"]["check_commands"], json!([]));
    assert_eq!(
        review[0].input["data"]["input"]["checkout_path"],
        target.display().to_string()
    );
    let verdicts = review.iter().map(|r| &r.output["data"]["output"]["verdict"]);
    assert_eq!(
        verdicts.map(|v| v["kind"].as_str().unwrap()).collect::<Vec<_>>(),
        ["change_requested", "accept"]
    );

    let direct = runs_of(target, "direct");
    let accepts = |r: &&Run| r.output["data"]["output"]["actions"][0]["action"] == "accept_bundle";
    let accepted = direct.iter().find(accepts).expect("the Director accepted");
    let state = &accepted.input["data"]["input"]["state"];
    let reviewed = state["bundles"]
        .as_array()
        .unwrap()
        .iter()
        .any(|b| b["status"] == "Reviewed");
    assert!(reviewed, "{state}");

    let integrate = runs_of(target, "integrate");
    assert_eq!(integrate.len(), 1);
    assert_eq!(integrate[0].input["data"]["try"], 1);
    assert_eq!(integrate[0].input["role"], "integrator");
    let bundle = &integrate[0].input["data"]["input"]["bundle"]["id"];
    let output = &integrate[0].output["data"]["output"];
    assert_eq!(output["tick"]["bundles"], json!([bundle]));
    assert_eq!(output["check_runs"].as_array().unwrap().len(), 1);
    let names = output["check_runs"][0]["output_excerpt"].as_str().unwrap();
    assert!(names.lines().any(|n| n == "PATH"));
    assert!(names.lines().all(|n| n != "CARGO_MANIFEST_DIR"));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn trace_stage_ends_when_an_agent_panics() {
    let stages = [
        ("decomposer", "decompose"),
        ("implementer", "implement"),
        ("reviewer", "review"),
        ("director", "direct"),
    ];
    for (role, stage) in stages {
        let llm = StageLlm::new(vec![write()], &[], Some((role, Break::Panic)));
        let dir = run_plan(llm, |_| {}, |run| run.input["role"] == role && run.outcome() == "panic").await;
        for run in runs_of(dir.path(), stage) {
            assert!(!run.input["data"]["input"].as_object().unwrap().is_empty(), "{run:#?}");
            if run.outcome() == "panic" {
                assert_eq!(run.error(), format!("the model of the {role} fell over"));
            }
        }
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn trace_stage_ends_when_an_agent_fails() {
    let stages = [
        ("decomposer", "decompose"),
        ("implementer", "implement"),
        ("reviewer", "review"),
        ("director", "direct"),
    ];
    for (role, stage) in stages {
        let llm = StageLlm::new(vec![write()], &[], Some((role, Break::Error)));
        let dir = run_plan(llm, |_| {}, |run| run.input["role"] == role && run.outcome() == "error").await;
        let runs = runs_of(dir.path(), stage);
        let failed = runs.iter().find(|r| r.outcome() == "error").unwrap();
        assert!(failed.error().contains("no model for it"), "{role}: {}", failed.error());
    }
}

/// The run keeps the actions that it took before it failed.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn trace_stage_of_a_director_that_gives_up_holds_its_action_and_the_error() {
    let give_up = r#"[{"action":"need_help","reason":"nobody answers"}]"#;
    let llm = StageLlm::new(vec![write()], &[], Some(("director", Break::Say(give_up))));
    let dir = run_plan(llm, |_| {}, |run| run.input["role"] == "director").await;
    let runs = runs_of(dir.path(), "direct");
    assert_eq!(runs.len(), 1);
    assert_eq!(runs[0].input["iteration"], 1);
    assert_eq!(
        runs[0].output["data"]["output"]["actions"],
        serde_json::from_str::<Value>(give_up).unwrap()
    );
    assert_eq!(runs[0].outcome(), "error");
    assert!(runs[0].error().contains("nobody answers"));
}

/// `work override` stops the task of an attempt from outside.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn trace_stage_ends_when_the_task_is_stopped() {
    let llm = StageLlm::new(vec![], &[], Some(("implementer", Break::Hang)));
    let (dir, ctx) = context_for(llm, "pc-stage2", |_| {}).await;
    let work = saved_work(&ctx, WorkStatus::Ready).await;
    let task = tokio::spawn(Arc::clone(&ctx).spawn_implementer_for_work(work));
    let deadline = Instant::now() + Duration::from_secs(20);
    while lines(dir.path(), "stage").is_empty() && Instant::now() < deadline {
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    task.abort();
    assert!(task.await.unwrap_err().is_cancelled());
    let runs = runs_of(dir.path(), "implement");
    assert_eq!(runs.len(), 1);
    assert_eq!(runs[0].outcome(), "stopped");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn trace_stage_ends_when_the_worktree_cannot_be_made() {
    let (dir, ctx) = context_for(StageLlm::new(vec![], &[], None), "pc-stage3", |_| {}).await;
    std::fs::write(dir.path().join(".loopr/worktrees"), "a file in the way").unwrap();
    let work = saved_work(&ctx, WorkStatus::Ready).await;
    tokio::spawn(Arc::clone(&ctx).spawn_implementer_for_work(work.clone()))
        .await
        .unwrap();
    let runs = runs_of(dir.path(), "implement");
    assert_eq!(runs.len(), 1);
    assert_eq!(runs[0].input["work"], work.id.to_string());
    assert_eq!(runs[0].input["attempt"], 1);
    assert_eq!(runs[0].outcome(), "error");
    assert!(runs[0].error().contains("the worktree could not be created on "));
}

/// The rejected Bundle has nothing to apply, and a hook dirties each new
/// worktree, so it is not equal to its base.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn trace_stage_ends_when_the_prior_work_cannot_be_carried() {
    use std::os::unix::fs::PermissionsExt;

    let (dir, ctx) = context_for(StageLlm::new(vec![], &[], None), "pc-stage4", |_| {}).await;
    let work = saved_work(&ctx, WorkStatus::Ready).await;
    let hook = dir.path().join(".git/hooks/post-checkout");
    std::fs::create_dir_all(hook.parent().unwrap()).unwrap();
    std::fs::write(&hook, "#!/bin/sh\necho x > debris.txt\n").unwrap();
    std::fs::set_permissions(&hook, std::fs::Permissions::from_mode(0o755)).unwrap();
    git(
        dir.path(),
        &["config", "core.hooksPath", hook.parent().unwrap().to_str().unwrap()],
    );
    let head = git(dir.path(), &["rev-parse", "HEAD"]);
    let mut prior = Bundle::new(work.id.clone(), format!("loopr/wk-{}-1", work.id), Vec::new());
    prior.status = BundleStatus::Triaged;
    prior.base_commit = Some(head.clone());
    prior.head_commit = Some(head);
    ctx.store.bundles().create(prior).await.unwrap();

    tokio::spawn(Arc::clone(&ctx).spawn_implementer_for_work(work))
        .await
        .unwrap();
    let runs = runs_of(dir.path(), "implement");
    assert_eq!(runs.len(), 1);
    let input = &runs[0].input["data"]["input"];
    assert!(input["branch"].is_string());
    assert!(input["feedback"].as_str().unwrap().contains("never judged"));
    assert_eq!(runs[0].outcome(), "error");
    assert!(runs[0].error().contains("debris.txt"), "{}", runs[0].error());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn trace_stage_ends_when_the_checkout_cannot_be_made() {
    let (dir, ctx) = context_for(StageLlm::new(vec![], &[], None), "pc-stage5", |config| {
        config.agents.reviewer.check_commands = vec!["true".to_string()];
    })
    .await;
    let work = saved_work(&ctx, WorkStatus::InReview).await;
    let bundle = Bundle::new(work.id.clone(), format!("loopr/wk-{}-1", work.id), Vec::new());
    ctx.store.bundles().create(bundle.clone()).await.unwrap();
    tokio::spawn(Arc::clone(&ctx).spawn_reviewer_for_bundle(bundle.clone()))
        .await
        .unwrap();
    let runs = runs_of(dir.path(), "review");
    assert_eq!(runs.len(), 1);
    assert_eq!(runs[0].input["bundle"], bundle.id.to_string());
    assert_eq!(runs[0].input["data"]["input"]["check_commands"], json!(["true"]));
    assert_eq!(runs[0].outcome(), "error");
    assert!(runs[0].error().contains("cannot recreate the Bundle's checkout"));
    assert_eq!(lines(dir.path(), "check"), Vec::<Value>::new());
}

/// The Bundle in hand is older than the saved one, which the integrator tries
/// again.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn trace_stage_has_one_pair_for_each_try_of_the_integrator() {
    let (dir, ctx) = context_for(StageLlm::new(vec![], &[], None), "pc-stage6", |_| {}).await;
    let work = saved_work(&ctx, WorkStatus::InReview).await;
    let mut bundle = Bundle::new(work.id.clone(), format!("loopr/wk-{}-1", work.id), Vec::new());
    bundle.status = BundleStatus::Accepted;
    ctx.store.bundles().create(bundle.clone()).await.unwrap();
    // The second try reads it again and finds a Bundle without a commit.
    bundle.updated_at -= 1000;
    let task = tokio::spawn(Arc::clone(&ctx).spawn_integrator_for_bundle(bundle));
    wait_for_run(dir.path(), |run| run.input["data"]["try"] == 2).await;
    task.abort();
    let _ = task.await;
    let runs = runs_of(dir.path(), "integrate");
    let tries: Vec<_> = runs.iter().map(|r| r.output["data"]["try"].as_u64().unwrap()).collect();
    assert_eq!(tries, [1, 2]);
    assert!(runs.iter().all(|r| r.outcome() == "error"));
    assert!(runs[0].error().contains("update failed"), "{}", runs[0].error());
    assert!(runs[1].error().contains("has no head_commit"), "{}", runs[1].error());
}

/// The tool layer passes on 32,000 bytes of a check's output and writes the
/// rest to a file.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn trace_stage_check_with_a_long_output_names_a_file_in_the_run_directory() {
    let (dir, ctx) = context_for(StageLlm::new(vec![], &[ACCEPT], None), "pc-stage7", |config| {
        config.agents.reviewer.check_commands = vec!["seq 1 20000".to_string(), "echo short".to_string()];
    })
    .await;
    let work = saved_work(&ctx, WorkStatus::InReview).await;
    let mut bundle = Bundle::new(work.id.clone(), format!("loopr/wk-{}-1", work.id), Vec::new());
    bundle.head_commit = Some(git(dir.path(), &["rev-parse", "HEAD"]));
    ctx.store.bundles().create(bundle.clone()).await.unwrap();
    tokio::spawn(Arc::clone(&ctx).spawn_reviewer_for_bundle(bundle.clone()))
        .await
        .unwrap();

    let checks = lines(dir.path(), "check");
    assert_eq!(checks.len(), 2);
    assert!(
        checks
            .iter()
            .all(|c| c["bundle"] == bundle.id.to_string() && c["role"] == "reviewer")
    );
    let long = &checks[0]["data"];
    assert_eq!(long["command"], "seq 1 20000");
    assert_eq!(long["exit_code"], 0);
    assert!(long["duration_ms"].is_u64());
    let run_dir = telemetry::session_run_dir(&ctx.session_id, &ctx.target_slug, &ctx.process_id).unwrap();
    let file = Path::new(long["output_file"].as_str().unwrap());
    assert!(file.starts_with(&run_dir), "{}", file.display());
    assert!(!file.starts_with(run_dir.join("work")), "that is the implementer's");
    assert!(std::fs::read_to_string(file).unwrap().ends_with("\n19999\n20000\n"));
    let short = &checks[1]["data"];
    assert_eq!(short["output"], "short\n");
    assert_eq!(short["output_file"], Value::Null);
    std::fs::remove_dir_all(run_dir).unwrap();
    assert_eq!(runs_of(dir.path(), "review").len(), 1);
}
