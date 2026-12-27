//! What the operator reads about a Plan, through the real daemon: why it
//! stalled, after three rejected replies and after the Director gave up, and what
//! no Work owns.

#![allow(clippy::unwrap_used)]

mod common;

use std::path::Path;
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::{Duration, Instant};

use serde_json::{Value, json};
use tokio::time::sleep;

use ipc::{MethodName, PlanCreateResult, PlanOverrideResult, RecordResult};
use llm::{FatalReason, LlmClient, LlmError, Message, ToolCall, ToolSchema, Turn, Usage};
use loopr::output::{Format, render};
use loopr::transport::{ClientTimeouts, IpcClient};

use common::harness::spawn_test_daemon;

const PLAN: &str = "\
# A walker

## Goals

- Walk the tree
- Never rewrite a skipped file

## Alternatives

- Call git
";

/// Leaves out item 2 three times, then assigns every item. The Director gives up when
/// the Work is blocked.
#[derive(Default)]
struct Agents {
    decompositions: AtomicU32,
}

impl LlmClient for Agents {
    async fn complete_with_tool(
        &self,
        _system: &str,
        _user: &str,
        _tool: ToolSchema,
        _model: Option<&str>,
    ) -> Result<(ToolCall, Usage), LlmError> {
        let owned = match self.decompositions.fetch_add(1, Ordering::Relaxed) {
            0..=2 => "1",
            _ => "1-2",
        };
        let call = ToolCall {
            tool_name: "submit_decomposition".to_string(),
            input: json!({
                "children": [{
                    "title": "Walker",
                    "content": "Build the walker.",
                    "acceptance_criteria": ["it walks"],
                    "files": ["walker.txt"],
                    "plan_requirements": [{"items": [owned]}],
                }],
                "background": [{"items": ["3"], "reason": "not chosen"}],
            }),
        };
        Ok((call, Usage::default()))
    }

    async fn complete_free(
        &self,
        _system: &str,
        messages: &[Message],
        _model: Option<&str>,
    ) -> Result<(String, Usage), LlmError> {
        let reply = if format!("{messages:?}").contains("(Blocked, attempt ") {
            // Every change of a Work writes the summary of its Plan too. After
            // the pause, only the Director's own write can bring its reason.
            sleep(Duration::from_millis(300)).await;
            json!([{"action": "need_help", "reason": "the Work cannot be built"}])
        } else {
            json!([{"action": "done", "summary": "nothing to do"}])
        };
        Ok((reply.to_string(), Usage::default()))
    }

    /// Blocks the Work, and that is what the Director is asked about.
    async fn converse(
        &self,
        _system: &str,
        _messages: &[Message],
        _tools: &[ToolSchema],
        _model: Option<&str>,
    ) -> Result<(Turn, Usage), LlmError> {
        Err(LlmError::Fatal {
            reason: FatalReason::BadRequest("no model".to_string()),
        })
    }

    fn model(&self) -> &str {
        "plays-every-role"
    }
}

async fn request(client: &mut IpcClient, method: MethodName, params: Value) -> Value {
    let (resp, _events) = client.request(method, params).await.unwrap();
    assert!(resp.error.is_none(), "{:?}", resp.error);
    resp.result.unwrap()
}

/// What `loopr show` prints on a terminal, once the Plan is stalled.
async fn show_stalled(client: &mut IpcClient, plan_id: &str) -> String {
    let start = Instant::now();
    loop {
        let answer = request(client, MethodName::RecordGet, json!({"id": plan_id})).await;
        let record: RecordResult = serde_json::from_value(answer).unwrap();
        let text = render(&record, Format::Text).unwrap();
        if text.contains("status: stalled") {
            return text;
        }
        assert!(start.elapsed() < Duration::from_secs(30), "never stalled: {text}");
        sleep(Duration::from_millis(20)).await;
    }
}

/// The summary is written right after the record, so it can be late.
async fn wait_for_summary(target: &Path, plan_id: &str, needle: &str) -> String {
    let path = target.join(".loopr/records/plans").join(plan_id).join("summary.md");
    let start = Instant::now();
    loop {
        let text = std::fs::read_to_string(&path).unwrap_or_default();
        if text.contains(needle) {
            return text;
        }
        assert!(start.elapsed() < Duration::from_secs(10), "no {needle:?} in {text}");
        sleep(Duration::from_millis(20)).await;
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_operator_reads_why_a_plan_stalled_and_what_is_background() {
    let daemon = spawn_test_daemon(Agents::default()).await.unwrap();
    let mut client = IpcClient::connect(daemon.handle().socket_path(), ClientTimeouts::default())
        .await
        .unwrap();
    client.handshake(None).await.unwrap();

    let answer = request(&mut client, MethodName::PlanCreate, json!({"goal": PLAN})).await;
    let created: PlanCreateResult = serde_json::from_value(answer).unwrap();
    let id = created.plan.id.to_string();

    let shown = show_stalled(&mut client, &id).await;
    let missing = "Items with neither a Work nor a `background` entry: 2.";
    assert!(shown.contains("the decomposition failed: "), "{shown}");
    assert!(shown.contains(missing), "{shown}");
    assert!(shown.contains("background: null"), "not recorded: {shown}");
    let summary = wait_for_summary(daemon.target(), &id, missing).await;
    assert!(summary.contains("## Background\nNot recorded.\n"), "{summary}");

    let params = json!({"plan_id": id, "target_status": "active"});
    let answer = request(&mut client, MethodName::PlanOverride, params).await;
    let revived: PlanOverrideResult = serde_json::from_value(answer).unwrap();
    assert_eq!(revived.plan.status, domain::PlanStatus::Active);

    let shown = show_stalled(&mut client, &id).await;
    let reason = "the Director stopped: the Work cannot be built";
    assert!(
        shown.contains(&format!("stalled_reason: |-\n      {reason}\n")),
        "{shown}"
    );
    assert!(!shown.contains(missing), "{shown}");
    for part in ["number: 3", "text: Call git", "- Alternatives", "reason: not chosen"] {
        assert!(shown.contains(part), "no {part:?} in {shown}");
    }
    let summary = wait_for_summary(daemon.target(), &id, &format!("## Stalled\n```\n{reason}\n")).await;
    assert!(
        summary.contains("- [3] Alternatives\n  Reason: not chosen\n\n  > Call git\n"),
        "{summary}"
    );
    assert!(summary.contains("**Children:** 1\n"), "{summary}");

    daemon.shutdown().await.unwrap();
}
