//! Every role runs inside a `CallContext` that names it and holds the trace.
//!
//! The scripted model records a line for each call it gets, the way
//! `AnthropicClient` does, so a role whose context lacks an id or the trace
//! shows up here.

#![allow(clippy::unwrap_used)]

mod common;

use std::path::Path;
use std::sync::Arc;
use std::time::{Duration, Instant};

use domain::{AcceptanceCriteria, Plan, Work};
use ipc::MethodName;
use llm::{
    CallContext, LlmClient, LlmError, Message, MessageContent, ScriptedLlm, ToolCall, ToolSchema, Turn, Usage, asks,
};
use loopr::config::Config;
use loopr::daemon::build_context;
use loopr::transport::{ClientTimeouts, IpcClient};
use serde_json::{Value, json};
use store::Store;
use telemetry::digest::process::ProcessSnapshot;
use telemetry::{ProcessId, SessionId};
use tools::SandboxMode;

use common::harness::spawn_test_daemon;
use common::{init_git_repo, test_trace, test_trace_path};

/// Accepts every reviewed Bundle as the Director and scripts the other roles.
struct TracingLlm(ScriptedLlm);

impl LlmClient for TracingLlm {
    async fn complete_with_tool(
        &self,
        system: &str,
        user: &str,
        tool: ToolSchema,
        model: Option<&str>,
    ) -> Result<(ToolCall, Usage), LlmError> {
        CallContext::current().record("call", Value::Null);
        self.0.complete_with_tool(system, user, tool, model).await
    }

    async fn complete_free(
        &self,
        system: &str,
        messages: &[Message],
        model: Option<&str>,
    ) -> Result<(String, Usage), LlmError> {
        let context = CallContext::current();
        context.record("call", Value::Null);
        if context.role.as_deref() != Some("director") {
            return self.0.complete_free(system, messages, model).await;
        }
        let Some(MessageContent::Text { text }) = messages.last().and_then(|m| m.content.first()) else {
            panic!("the Director's prompt has no text");
        };
        let reviewed = text.lines().filter(|l| l.contains("Reviewed")).find_map(|l| {
            l.split(|c: char| !c.is_alphanumeric() && c != '-')
                .find(|t| t.starts_with("bd-") && t.len() > 3)
        });
        let actions = match reviewed {
            Some(id) => json!([{ "action": "accept_bundle", "bundle_id": id }]),
            None => json!([{ "action": "done", "summary": "waiting" }]),
        };
        Ok((actions.to_string(), Usage::default()))
    }

    async fn converse(
        &self,
        system: &str,
        messages: &[Message],
        tools: &[ToolSchema],
        model: Option<&str>,
    ) -> Result<(Turn, Usage), LlmError> {
        CallContext::current().record("call", Value::Null);
        self.0.converse(system, messages, tools, model).await
    }
}

fn calls(target: &Path) -> Vec<Value> {
    std::fs::read_to_string(test_trace_path(target))
        .unwrap_or_default()
        .lines()
        .map(|l| serde_json::from_str::<Value>(l).unwrap())
        .filter(|l| l["kind"] == "call")
        .collect()
}

/// The ids of the first call that `role` made, without the time.
async fn first_call(target: &Path, role: &str) -> Value {
    let deadline = Instant::now() + Duration::from_secs(20);
    while Instant::now() < deadline {
        if let Some(call) = calls(target).into_iter().find(|c| c["role"] == role) {
            return call;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    panic!("no call of the {role} in the trace: {:#?}", calls(target));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn trace_names_the_role_and_ids_of_every_call_of_a_plan() {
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
    // The implementer takes two turns, so its second call has to say 2.
    script.queue_turn(Ok(asks([
        ("write", json!({ "path": "VERSION.md", "content": "v1\n" })),
        ("bash", json!({ "command": "test -f VERSION.md" })),
    ])));
    script.queue_turn(Ok(asks([(
        "propose_bundle",
        json!({ "claims": ["added VERSION.md"] }),
    )])));
    script.queue_free(Ok(
        r#"{"kind":"accept","summary":"ok","evidence":[{"criterion":1,"sources":[{"run":1}]}]}"#.to_string(),
    ));

    let daemon = spawn_test_daemon(TracingLlm(script)).await.unwrap();
    let target = daemon.target().to_path_buf();
    let mut client = IpcClient::connect(daemon.handle().socket_path(), ClientTimeouts::default())
        .await
        .unwrap();
    client.handshake(None).await.unwrap();
    let (reply, _) = client
        .request(MethodName::PlanCreate, json!({ "goal": "Add VERSION.md" }))
        .await
        .unwrap();
    let plan = reply.result.unwrap()["plan"]["id"].clone();
    drop(client);

    let decomposer = first_call(&target, "decomposer").await;
    let reviewer = first_call(&target, "reviewer").await;
    let director = first_call(&target, "director").await;
    let implementer: Vec<Value> = calls(&target)
        .into_iter()
        .filter(|c| c["role"] == "implementer")
        .collect();
    daemon.shutdown().await.unwrap();

    for call in [&decomposer, &reviewer, &director, &implementer[0], &implementer[1]] {
        assert_eq!(call["plan"], plan, "{call}");
    }
    for call in [&decomposer, &director] {
        assert_eq!(call["work"], Value::Null, "{call}");
        assert_eq!(call["attempt"], Value::Null, "{call}");
        assert_eq!(call["iteration"], 1, "{call}");
    }
    let turns: Vec<_> = implementer.iter().map(|c| c["iteration"].as_u64().unwrap()).collect();
    assert_eq!(turns, [1, 2]);
    assert!(implementer[0]["work"].as_str().unwrap().starts_with("wk-"));
    assert_eq!(implementer[0]["attempt"], 1);
    assert_eq!(implementer[0]["bundle"], Value::Null);
    assert_eq!(reviewer["work"], implementer[0]["work"]);
    assert_eq!(reviewer["attempt"], 1);
    assert_eq!(reviewer["iteration"], 1);
    assert!(reviewer["bundle"].as_str().unwrap().starts_with("bd-"));
}

/// The Director that a daemon start brings back is spawned at another place
/// than the one of a new Plan.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn trace_names_the_director_that_a_restart_brings_back() {
    let tempdir = tempfile::tempdir().unwrap();
    let target = tempdir.path();
    init_git_repo(target);
    let plan = Plan::new("restarted".to_string());
    let plan_id = plan.id.to_string();
    let mut work = Work::new(plan.id.clone(), "waits".to_string());
    work.acceptance_criteria = AcceptanceCriteria::from_texts(vec!["it works".to_string()]);
    let store = Store::open(target).await.unwrap();
    store.plans().create(plan).await.unwrap();
    store.works().create(work).await.unwrap();
    store.close().await.unwrap();

    let mut config = Config::default();
    config.audit.enabled = false;
    config.tools.sandbox = SandboxMode::Off;
    config.integrator.require_validation = false;
    let ctx = build_context(
        target.to_path_buf(),
        SessionId::parse("20260422-000000").unwrap(),
        "-test-trace-restart".to_string(),
        ProcessId::parse("pc-trace1").unwrap(),
        0,
        TracingLlm(ScriptedLlm::new()),
        config,
        false,
        Arc::new(std::sync::Mutex::new(ProcessSnapshot::new("test-stub-model"))),
        test_trace(target),
    )
    .await
    .unwrap();

    let director = first_call(target, "director").await;
    ctx.director_tasks.lock().await.shutdown().await;
    assert_eq!(director["plan"], plan_id.as_str());
    assert_eq!(director["iteration"], 1);
}
