//! The brief through the real daemon: decomposer -> store -> implementer ->
//! reviewer -> retry. The scripted agents answer only a prompt that holds
//! `REQUIREMENT`, a sentence that exists nowhere but in the decomposer's
//! `content`, so a cut link leaves the call without a reply and the Work
//! goes `Blocked`.

#![allow(clippy::unwrap_used)]

mod common;

use std::collections::HashMap;
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use serde::de::DeserializeOwned;
use serde_json::{Value, json};
use tokio::time::sleep;

use domain::{Review, Tick, Verdict, Work, WorkStatus};
use ipc::MethodName;
use llm::{LlmClient, LlmError, Message, MessageContent, ScriptedLlm, ToolCall, ToolSchema, Turn, Usage, asks};
use loopr::transport::{ClientTimeouts, IpcClient};

use common::harness::{TestDaemon, spawn_test_daemon};

const DIRECTOR_MODEL: &str = "claude-opus-4-7";
const REQUIREMENT: &str = "The number comes from the function in release.py.";
/// Only in the reviewer's reply, never in the brief: the retry prompt shows the
/// brief anyway, so brief text there would not prove that the feedback arrived.
const MARKER: &str = "the literal v1 is typed in by hand";

fn propose() -> Turn {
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
const ACCEPT: &str =
    r#"{"kind":"accept","summary":"built as asked","evidence":[{"criterion":1,"sources":[{"run":1}]}]}"#;

fn decomposition() -> ToolCall {
    ToolCall {
        tool_name: "submit_decomposition".to_string(),
        input: json!({
            "children": [{
                "title": "Add VERSION.md",
                "content": format!("## File\n\n```text\nVERSION.md\n```\n\n{REQUIREMENT}\n"),
                "dependencies": [],
                "acceptance_criteria": ["VERSION.md exists at repo root"],
                "files": ["VERSION.md"],
            }]
        }),
    }
}

/// Plays the Director itself and forwards the other roles to the script.
/// Keeps the first user message of every implementer and reviewer call.
#[derive(Clone)]
struct Agents {
    script: ScriptedLlm,
    prompts: Arc<Mutex<Vec<String>>>,
    /// Whether the Director sends a `Blocked` Work back for another attempt.
    retries: bool,
}

impl Agents {
    /// Each reply answers one prompt that holds `REQUIREMENT`, in order.
    /// The implementer proposes in each of `attempts`.
    fn new(attempts: usize, reviews: &[&str], retries: bool) -> Self {
        let script = ScriptedLlm::new();
        script.queue_tool(Ok(decomposition()));
        for _ in 0..attempts {
            script.queue_turn_keyed(REQUIREMENT, Ok(propose()));
        }
        for reply in reviews {
            script.queue_free_keyed(REQUIREMENT, Ok(reply.to_string()));
        }
        Self {
            script,
            prompts: Arc::default(),
            retries,
        }
    }

    /// The prompts of one role, by a heading that only its template has.
    fn prompts_with(&self, heading: &str) -> Vec<String> {
        let prompts = self.prompts.lock().unwrap();
        prompts.iter().filter(|p| p.contains(heading)).cloned().collect()
    }

    fn direct(&self, state: &str) -> String {
        if let Some(bundle) = id_on_line(state, "Reviewed", "bd-") {
            return json!([{"action": "accept_bundle", "bundle_id": bundle}]).to_string();
        }
        match id_on_line(state, "Blocked", "wk-").filter(|_| self.retries) {
            Some(work) => json!([{
                "action": "override_work", "work_id": work, "target_status": "Ready", "reason": "try again"
            }]),
            None => json!([{"action": "done", "summary": "nothing to do"}]),
        }
        .to_string()
    }
}

fn id_on_line(text: &str, status: &str, prefix: &str) -> Option<String> {
    text.lines()
        .filter(|l| l.contains(status))
        .flat_map(|l| l.split(|c: char| !c.is_alphanumeric() && c != '-'))
        .find(|token| token.starts_with(prefix) && token.len() > prefix.len())
        .map(str::to_string)
}

fn text_of(message: Option<&Message>) -> &str {
    match message.and_then(|m| m.content.first()) {
        Some(MessageContent::Text { text }) => text,
        _ => "",
    }
}

impl LlmClient for Agents {
    async fn complete_with_tool(
        &self,
        system: &str,
        user: &str,
        tool: ToolSchema,
        model: Option<&str>,
    ) -> Result<(ToolCall, Usage), LlmError> {
        self.script.complete_with_tool(system, user, tool, model).await
    }

    async fn complete_free(
        &self,
        system: &str,
        messages: &[Message],
        model: Option<&str>,
    ) -> Result<(String, Usage), LlmError> {
        if model == Some(DIRECTOR_MODEL) {
            return Ok((self.direct(text_of(messages.last())), Usage::default()));
        }
        self.prompts.lock().unwrap().push(text_of(messages.first()).to_string());
        self.script.complete_free(system, messages, model).await
    }

    async fn converse(
        &self,
        system: &str,
        messages: &[Message],
        tools: &[ToolSchema],
        model: Option<&str>,
    ) -> Result<(Turn, Usage), LlmError> {
        self.prompts.lock().unwrap().push(text_of(messages.first()).to_string());
        self.script.converse(system, messages, tools, model).await
    }
}

async fn start_plan(agents: &Agents) -> TestDaemon<Agents> {
    let daemon = spawn_test_daemon(agents.clone()).await.expect("spawn_test_daemon");
    let mut client = IpcClient::connect(daemon.handle().socket_path(), ClientTimeouts::default())
        .await
        .expect("connect");
    client.handshake(None).await.expect("handshake");
    let (resp, _events) = client
        .request(MethodName::PlanCreate, json!({"goal": "Add a VERSION.md file"}))
        .await
        .expect("plan.create");
    assert!(resp.error.is_none(), "plan.create errored: {:?}", resp.error);
    daemon
}

/// The latest row of every record in one of the store's JSONL files.
fn rows<T: DeserializeOwned>(target: &Path, file: &str) -> Vec<T> {
    let text = std::fs::read_to_string(target.join(".loopr/taskstore").join(file)).unwrap_or_default();
    let mut latest = HashMap::new();
    // The daemon may be in the middle of a line, so a line can fail to parse.
    for row in text.lines().filter_map(|l| serde_json::from_str::<Value>(l).ok()) {
        latest.insert(row["id"].to_string(), row);
    }
    latest
        .into_values()
        .map(|row| serde_json::from_value(row).unwrap())
        .collect()
}

/// Poll until the one Work is in a status that `ended` accepts, or 30 s pass.
/// Returns the status last seen, for the caller to assert.
async fn work_status_once(target: &Path, ended: impl Fn(WorkStatus) -> bool) -> Option<WorkStatus> {
    let start = Instant::now();
    loop {
        let status = rows::<Work>(target, "works.jsonl").first().map(|w| w.status);
        if status.is_some_and(&ended) || start.elapsed() > Duration::from_secs(30) {
            return status;
        }
        sleep(Duration::from_millis(50)).await;
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn brief_reaches_both_agents() {
    let agents = Agents::new(1, &[ACCEPT], false);
    let daemon = start_plan(&agents).await;
    let target = daemon.target().to_path_buf();

    let status = work_status_once(&target, |s| matches!(s, WorkStatus::Done | WorkStatus::Blocked)).await;
    assert_eq!(
        status,
        Some(WorkStatus::Done),
        "an agent did not see the brief; prompts: {:#?}",
        agents.prompts.lock().unwrap()
    );
    assert_eq!(rows::<Tick>(&target, "ticks.jsonl").len(), 1);
    assert!(
        agents.script.is_empty(),
        "unused replies: {:?}",
        agents.script.remaining()
    );

    // The sentence can have reached the agents through the brief only.
    let mut work = rows::<Work>(&target, "works.jsonl").remove(0);
    assert!(work.brief.take().unwrap().contains(REQUIREMENT));
    assert!(!serde_json::to_string(&work).unwrap().contains(REQUIREMENT));

    daemon.shutdown().await.expect("shutdown");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_rejection_that_quotes_the_brief_reaches_the_retry() {
    let rejection = json!({
        "kind": "change_requested",
        "summary": "the Brief is not followed",
        "reasons": [{
            "severity": "error",
            "file": "VERSION.md",
            "message": format!("the Brief says \"{REQUIREMENT}\", but {MARKER}"),
        }],
    })
    .to_string();
    let agents = Agents::new(2, &[&rejection, ACCEPT], true);
    let daemon = start_plan(&agents).await;
    let target = daemon.target().to_path_buf();

    // `Blocked` is on the way here: the Director sends the Work back.
    let status = work_status_once(&target, |s| s == WorkStatus::Done).await;
    assert_eq!(status, Some(WorkStatus::Done));

    let work = rows::<Work>(&target, "works.jsonl").remove(0);
    assert!(!work.brief.unwrap().contains(MARKER));
    let persisted = rows::<Review>(&target, "reviews.jsonl")
        .into_iter()
        .find(|r| matches!(r.verdict, Verdict::ChangeRequested { .. }))
        .expect("the change request is persisted");
    assert_eq!(persisted.reasons.len(), 1);
    assert!(persisted.reasons[0].message.contains(MARKER), "{:?}", persisted.reasons);

    let attempts = agents.prompts_with("\n## Acceptance Criteria\n");
    assert_eq!(attempts.len(), 2);
    assert!(!attempts[0].contains(MARKER), "{}", attempts[0]);
    // The rejection quotes the brief, so the scripted reply alone does not show
    // that the retry still has the brief itself.
    let brief = attempts[1].split("\n## Acceptance Criteria\n").next().unwrap();
    assert!(
        brief.contains("\n## Brief\n") && brief.contains(REQUIREMENT),
        "{}",
        attempts[1]
    );
    let feedback = attempts[1]
        .split("\n## ")
        .find(|section| section.starts_with("Why The Last Attempt Did Not Pass\n"));
    assert!(feedback.is_some_and(|f| f.contains(MARKER)), "{}", attempts[1]);

    daemon.shutdown().await.expect("shutdown");
}
