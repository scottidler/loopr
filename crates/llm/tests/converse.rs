//! `converse` on the wire, in the trace and in the cost ledger. The server
//! answers with whole JSON bodies; `stream.rs` has the streamed ones.

#![allow(clippy::unwrap_used)]

use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use llm::{
    AnthropicClient, CallContext, CostSink, FatalReason, LlmClient, LlmConfig, LlmError, Message, MessageContent,
    MessageRole, MeteredLlmClient, RetryableReason, StopReason, ToolCall, ToolSchema, Turn, Usage,
};
use serde_json::{Value, json};
use telemetry::digest::process::ProcessSnapshot;
use telemetry::{TRACE_FILENAME, Trace};
use tempfile::TempDir;
use wiremock::matchers::method;
use wiremock::{Mock, MockServer, ResponseTemplate};

struct Rig {
    server: MockServer,
    client: AnthropicClient,
    context: CallContext,
    dir: TempDir,
}

impl Rig {
    async fn replying(status: u16, body: Value) -> Self {
        let server = MockServer::start().await;
        let reply = ResponseTemplate::new(status).set_body_json(body);
        Mock::given(method("POST")).respond_with(reply).mount(&server).await;
        let config = LlmConfig {
            api_base_url: server.uri(),
            ..LlmConfig::default()
        };
        let dir = tempfile::tempdir().unwrap();
        // `run` is created by the tests that want the trace to work.
        let trace = Trace::new(dir.path().join("run").join(TRACE_FILENAME));
        Self {
            client: AnthropicClient::new(config, "test-key".into()).unwrap(),
            context: CallContext {
                role: Some("implementer".into()),
                trace: Some(Arc::new(trace)),
                ..CallContext::default()
            },
            server,
            dir,
        }
    }

    async fn good() -> Self {
        let rig = Self::replying(200, body(json!([{ "type": "text", "text": "ok" }]), "end_turn")).await;
        rig.create_run_dir();
        rig
    }

    fn run_dir(&self) -> PathBuf {
        self.dir.path().join("run")
    }

    fn create_run_dir(&self) {
        std::fs::create_dir(self.run_dir()).unwrap();
    }

    async fn converse(&self, messages: &[Message]) -> Result<(Turn, Usage), LlmError> {
        let tools = tools();
        let call = self.client.converse("sys", messages, &tools, None);
        CallContext::scope(self.context.clone(), call).await
    }

    /// The bodies on the wire.
    async fn sent(&self) -> Vec<Value> {
        let requests = self.server.received_requests().await.unwrap();
        requests.iter().map(|r| r.body_json().unwrap()).collect()
    }

    fn request_lines(&self) -> Vec<Value> {
        let trace = std::fs::read_to_string(self.run_dir().join(TRACE_FILENAME)).unwrap();
        trace
            .lines()
            .map(|line| serde_json::from_str::<Value>(line).unwrap()["data"].clone())
            .filter(|data| data["event"] == "request")
            .collect()
    }

    /// `messages_from` and the number of messages of each request line.
    fn traced(&self) -> Vec<(Option<u64>, usize)> {
        let shape = |data: &Value| {
            (
                data["messages_from"].as_u64(),
                data["body"]["messages"].as_array().unwrap().len(),
            )
        };
        self.request_lines().iter().map(shape).collect()
    }
}

fn body(content: Value, stop_reason: &str) -> Value {
    json!({
        "model": "claude-sonnet-4-6", "content": content, "stop_reason": stop_reason,
        "usage": { "input_tokens": 1_000_000, "output_tokens": 7 },
    })
}

fn tools() -> [ToolSchema; 2] {
    ["read", "write"].map(|name| ToolSchema {
        name: name.into(),
        description: format!("{name} a file"),
        input_schema: json!({ "type": "object" }),
        strict: false,
    })
}

fn asks(id: &str) -> Message {
    let request = MessageContent::ToolUse {
        id: id.into(),
        name: "read".into(),
        input: json!({ "path": id }),
    };
    Message {
        role: MessageRole::Assistant,
        content: vec![request],
    }
}

/// The first message and `rounds` rounds.
fn conversation(rounds: usize) -> Vec<Message> {
    let round = |n| [asks(&format!("t{n}")), Message::tool_result(format!("t{n}"), "text")];
    std::iter::once(Message::user("brief"))
        .chain((1..=rounds).flat_map(round))
        .collect()
}

#[tokio::test]
async fn converse_sends_tools_and_blocks_and_marks_system_and_last_block() {
    let rig = Rig::good().await;
    let results = Message {
        role: MessageRole::User,
        content: vec![
            MessageContent::ToolResult {
                tool_use_id: "t1".into(),
                content: "no such file".into(),
                is_error: true,
            },
            MessageContent::Text { text: "go on".into() },
        ],
    };
    rig.converse(&[Message::user("brief"), asks("t1"), results])
        .await
        .unwrap();

    let marker = json!({ "type": "ephemeral" });
    assert_eq!(
        rig.sent().await,
        [json!({
            "model": "claude-sonnet-5-6",
            "max_tokens": 20_000,
            "stream": true,
            "system": [{ "type": "text", "text": "sys", "cache_control": marker }],
            "tools": [
                { "name": "read", "description": "read a file", "input_schema": { "type": "object" } },
                { "name": "write", "description": "write a file", "input_schema": { "type": "object" } },
            ],
            "messages": [
                { "role": "user", "content": [{ "type": "text", "text": "brief" }] },
                { "role": "assistant", "content": [
                    { "type": "tool_use", "id": "t1", "name": "read", "input": { "path": "t1" } },
                ]},
                { "role": "user", "content": [
                    { "type": "tool_result", "tool_use_id": "t1", "content": "no such file", "is_error": true },
                    { "type": "text", "text": "go on", "cache_control": marker },
                ]},
            ],
        })]
    );
}

/// The conversations of one audit start with the same block and go on with another.
#[tokio::test]
async fn converse_marks_the_start_that_conversations_share() {
    let rig = Rig::good().await;
    let mut first = Message::user("the branch");
    let text = "the sentence".to_string();
    first.content.push(MessageContent::Text { text });
    rig.converse(&[first, asks("t1"), Message::tool_result("t1", "text")])
        .await
        .unwrap();
    let sent = &rig.sent().await[0];
    let marked = |message: usize| {
        let blocks = sent["messages"][message]["content"].as_array().unwrap().iter();
        blocks.map(|b| b["cache_control"].is_object()).collect::<Vec<_>>()
    };
    assert_eq!(
        [marked(0), marked(1), marked(2)],
        [vec![true, false], vec![false], vec![true]]
    );
}

#[tokio::test]
async fn second_converse_traces_only_the_new_messages_and_sends_all() {
    let rig = Rig::good().await;
    rig.converse(&conversation(1)).await.unwrap();
    rig.converse(&conversation(2)).await.unwrap();

    let sent = &rig.sent().await[1];
    assert_eq!(sent["messages"].as_array().unwrap().len(), 5);
    let marked = |block: &Value| block["cache_control"] == json!({ "type": "ephemeral" });
    assert!(marked(&sent["system"][0]));
    let blocks = sent["messages"].as_array().unwrap().iter().map(|m| &m["content"][0]);
    assert_eq!(
        blocks.map(marked).collect::<Vec<_>>(),
        [false, false, false, false, true]
    );

    let line = &rig.request_lines()[1];
    assert_eq!(line["messages_from"], 3);
    assert_eq!(line["body"]["tools"], sent["tools"]);
    assert_eq!(
        line["body"]["messages"],
        json!([
            { "role": "assistant", "content": [
                { "type": "tool_use", "id": "t2", "name": "read", "input": { "path": "t2" } },
            ]},
            { "role": "user", "content": [{ "type": "tool_result", "tool_use_id": "t2", "content": "text" }]},
        ])
    );
}

#[tokio::test]
async fn request_lines_put_together_are_the_conversation() {
    let rig = Rig::good().await;
    let summarized = [vec![Message::user("brief and summary")], conversation(2)[3..].to_vec()].concat();
    let mut changed_end = conversation(2);
    changed_end[4] = Message::tool_result("t2", "other text");
    let calls = [
        conversation(1),
        conversation(2),
        conversation(2), // a repeated call
        changed_end,
        summarized,
        vec![Message::user("brief and summary")],
    ];
    for messages in &calls {
        rig.converse(messages).await.unwrap();
    }
    assert_eq!(
        rig.traced(),
        [
            (Some(0), 3),
            (Some(3), 2),
            (Some(5), 0),
            (Some(4), 1),
            (Some(0), 3),
            (Some(1), 0)
        ]
    );

    let mut together: Vec<Value> = Vec::new();
    for (line, messages) in rig.request_lines().iter().zip(&calls) {
        together.truncate(line["messages_from"].as_u64().unwrap() as usize);
        together.extend(line["body"]["messages"].as_array().unwrap().iter().cloned());
        assert_eq!(Value::from(together.clone()), serde_json::to_value(messages).unwrap());
    }
}

#[tokio::test]
async fn request_line_after_a_lost_one_holds_the_whole_conversation() {
    let rig = Rig::replying(200, body(json!([]), "end_turn")).await;
    rig.converse(&conversation(1)).await.unwrap();
    rig.create_run_dir();
    rig.converse(&conversation(2)).await.unwrap();
    rig.converse(&conversation(3)).await.unwrap();
    assert_eq!(rig.traced(), [(Some(0), 5), (Some(5), 2)]);
}

#[tokio::test]
async fn complete_free_between_two_rounds_leaves_the_conversation_alone() {
    let rig = Rig::good().await;
    rig.converse(&conversation(1)).await.unwrap();
    let summary = [Message::user("sum this up")];
    CallContext::scope(
        rig.context.clone(),
        rig.client.complete_free("compactor", &summary, None),
    )
    .await
    .unwrap();
    rig.converse(&conversation(2)).await.unwrap();
    assert_eq!(rig.traced(), [(Some(0), 3), (None, 1), (Some(3), 2)]);
}

#[tokio::test]
async fn converse_through_the_metered_client_writes_its_cost_line() {
    let rig = Rig::good().await;
    let costs = Arc::new(CostSink::new(rig.dir.path(), "pc-1"));
    let snapshot = Arc::new(Mutex::new(ProcessSnapshot::new("claude-sonnet-4-6")));
    let config = LlmConfig {
        api_base_url: rig.server.uri(),
        ..LlmConfig::default()
    };
    let client = AnthropicClient::new(config, "test-key".into()).unwrap();
    let client: Arc<MeteredLlmClient<AnthropicClient>> =
        Arc::new(MeteredLlmClient::with_costs(client, Arc::clone(&snapshot), costs));

    let (messages, tools) = (conversation(1), tools());
    let call = client.converse("sys", &messages, &tools, Some("claude-opus-4-7"));
    let (turn, _) = CallContext::scope(rig.context.clone(), call).await.unwrap();
    assert_eq!(turn.content, [MessageContent::Text { text: "ok".into() }]);
    assert_eq!(rig.sent().await[0]["model"], "claude-opus-4-7");

    let ledger = std::fs::read_to_string(rig.dir.path().join("costs.jsonl")).unwrap();
    let line: Value = serde_json::from_str(&ledger).expect("exactly one line");
    assert_eq!(
        (&line["role"], &line["input_tokens"], &line["output_tokens"]),
        (&json!("implementer"), &json!(1_000_000), &json!(7))
    );
    assert!(line["cost_usd"].as_f64().unwrap() > 0.0);
    assert_eq!(snapshot.lock().unwrap().llm_calls, 1);
}

#[tokio::test]
async fn stop_reasons_are_told_apart() {
    for (reason, expected) in [
        (json!("tool_use"), StopReason::ToolUse),
        (json!("end_turn"), StopReason::EndTurn),
        (json!("max_tokens"), StopReason::MaxTokens),
        (json!("model_context_window_exceeded"), StopReason::ContextFull),
        (json!("refusal"), StopReason::Refusal),
        (json!("something_new"), StopReason::EndTurn),
        (Value::Null, StopReason::EndTurn),
    ] {
        let mut reply = body(json!([]), "");
        reply["stop_reason"] = reason.clone();
        let rig = Rig::replying(200, reply).await;
        let (turn, _) = rig.converse(&conversation(0)).await.unwrap();
        assert_eq!(turn.stop_reason, expected, "{reason}");
    }
}

#[tokio::test]
async fn a_reply_that_broke_its_schema_is_an_error_that_carries_its_usage() {
    let content = json!([{ "type": "tool_use", "id": "1", "name": "read", "input": {} }]);
    let rig = Rig::replying(200, body(content, "schema_enforcement_failed")).await;
    let err = rig.converse(&conversation(0)).await.unwrap_err();
    assert!(err.is_unreadable_reply(), "{err:?}");
    assert!(err.to_string().contains("schema_enforcement_failed"), "{err}");
    assert_eq!(err.billed_usage().unwrap().output_tokens, 7);
}

/// For each of the three calls: the ledger names the Plan, and the counter of the cost cap of a
/// run goes up.
#[tokio::test]
async fn a_refused_reply_counts_towards_the_cost_of_its_plan() {
    let rig = Rig::replying(200, body(json!([{ "type": "text", "text": "No." }]), "refusal")).await;
    let Rig { client, dir, .. } = rig;
    let costs = Arc::new(CostSink::new(dir.path(), "pc-1"));
    let snapshot = Arc::new(Mutex::new(ProcessSnapshot::new("claude-sonnet-4-6")));
    let client = MeteredLlmClient::with_costs(client, Arc::clone(&snapshot), costs);
    let context = CallContext {
        plan_id: Some("pl-1".into()),
        ..CallContext::default()
    };
    let [tool, _] = tools();
    let messages = conversation(0);
    CallContext::scope(context, async {
        let refused = client.complete_with_tool("sys", "usr", tool, None).await.unwrap_err();
        assert!(refused.is_final(), "{refused:?}");
        let refused = client.complete_free("sys", &messages, None).await.unwrap_err();
        assert!(refused.is_final(), "{refused:?}");
        let (turn, _) = client.converse("sys", &messages, &tools(), None).await.unwrap();
        assert_eq!(turn.stop_reason, StopReason::Refusal);
    })
    .await;

    let ledger = std::fs::read_to_string(dir.path().join("costs.jsonl")).unwrap();
    let lines: Vec<Value> = ledger.lines().map(|line| serde_json::from_str(line).unwrap()).collect();
    assert_eq!(lines.len(), 3);
    for line in &lines {
        assert_eq!(
            (&line["plan_id"], &line["input_tokens"]),
            (&json!("pl-1"), &json!(1_000_000))
        );
        assert!(line["cost_usd"].as_f64().unwrap() > 0.0, "{line}");
    }
    let snapshot = snapshot.lock().unwrap();
    let ledgered: f64 = lines.iter().map(|line| line["cost_usd"].as_f64().unwrap()).sum();
    assert_eq!(snapshot.llm_calls, 3);
    assert_eq!(snapshot.llm_cost_micros, (ledgered * 1e6).round() as u64);
}

#[tokio::test]
async fn http_error_of_converse_is_read_as_for_the_other_calls() {
    let rig = Rig::replying(529, json!({ "type": "error", "error": { "type": "overloaded_error" } })).await;
    let err = rig.converse(&conversation(0)).await.unwrap_err();
    assert!(
        matches!(
            &err,
            LlmError::Retryable {
                reason: RetryableReason::Overloaded
            }
        ),
        "{err:?}"
    );
}

#[tokio::test]
async fn request_without_an_id_is_an_error_that_carries_its_usage() {
    let content = json!([{ "type": "tool_use", "name": "read", "input": {} }]);
    let rig = Rig::replying(200, body(content, "tool_use")).await;
    let err = rig.converse(&conversation(0)).await.unwrap_err();
    assert!(
        matches!(
            &err,
            LlmError::Fatal {
                reason: FatalReason::SchemaValidation { .. }
            }
        ),
        "{err:?}"
    );
    assert_eq!(err.billed_usage().unwrap().output_tokens, 7);
}

/// A test fake of a role without tools.
struct NoTools;

impl LlmClient for NoTools {
    async fn complete_with_tool(
        &self,
        _system: &str,
        _user: &str,
        _tool: ToolSchema,
        _model: Option<&str>,
    ) -> Result<(ToolCall, Usage), LlmError> {
        unreachable!()
    }

    async fn complete_free(
        &self,
        _system: &str,
        _messages: &[Message],
        _model: Option<&str>,
    ) -> Result<(String, Usage), LlmError> {
        unreachable!()
    }
}

#[tokio::test]
async fn converse_of_a_client_without_it_is_a_fatal_error() {
    let err = Arc::new(NoTools).converse("sys", &[], &[], None).await.unwrap_err();
    assert!(
        matches!(
            &err,
            LlmError::Fatal {
                reason: FatalReason::NotSupported("converse")
            }
        ),
        "{err:?}"
    );
}
