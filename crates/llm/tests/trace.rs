//! The trace of the model calls: every exchange with the API leaves a request
//! line and a reply line in `trace.jsonl`, whatever came back.

#![allow(clippy::unwrap_used)]

use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use llm::{AnthropicClient, CallContext, LlmClient, LlmConfig, LlmError, Message, ToolSchema};
use serde_json::{Value, json};
use telemetry::{TRACE_FILENAME, Trace};
use tempfile::TempDir;
use wiremock::matchers::method;
use wiremock::{Mock, MockServer, Request, ResponseTemplate};

const API_KEY: &str = "sk-ant-test-key-that-must-not-leak";

struct Rig {
    server: MockServer,
    client: AnthropicClient,
    dir: TempDir,
    trace: Arc<Trace>,
}

impl Rig {
    async fn new() -> Self {
        let server = MockServer::start().await;
        let config = LlmConfig {
            api_base_url: server.uri(),
            ..LlmConfig::default()
        };
        let dir = tempfile::tempdir().unwrap();
        Self {
            client: AnthropicClient::new(config, API_KEY.into()).unwrap(),
            trace: Arc::new(Trace::new(dir.path().join(TRACE_FILENAME))),
            server,
            dir,
        }
    }

    async fn replying(reply: ResponseTemplate) -> Self {
        let rig = Self::new().await;
        Mock::given(method("POST")).respond_with(reply).mount(&rig.server).await;
        rig
    }

    fn context(&self) -> CallContext {
        CallContext {
            plan_id: Some("pl-1".into()),
            role: Some("implementer".into()),
            trace: Some(Arc::clone(&self.trace)),
            ..CallContext::default()
        }
    }

    async fn call(&self, text: &str) -> Result<String, LlmError> {
        let messages = [Message::user(text)];
        CallContext::scope(self.context(), self.client.complete_free("sys", &messages, None))
            .await
            .map(|(text, _)| text)
    }

    /// The request and the reply line of the only call in the trace.
    fn exchange(&self) -> (Value, Value) {
        let lines = lines(self.trace.path());
        let [request, reply] = <[Value; 2]>::try_from(lines).expect("one request and one reply");
        for (line, event) in [(&request, "request"), (&reply, "reply")] {
            assert_eq!(line["kind"], "call");
            assert_eq!(line["data"]["event"], event);
        }
        assert_eq!(request["data"]["call"], reply["data"]["call"]);
        assert!(reply["data"]["latency_ms"].is_u64());
        (request["data"].clone(), reply["data"].clone())
    }
}

fn lines(path: &Path) -> Vec<Value> {
    std::fs::read_to_string(path)
        .unwrap()
        .lines()
        .map(|l| serde_json::from_str(l).unwrap())
        .collect()
}

fn body(text: &str, stop_reason: &str) -> Value {
    json!({
        "model": "claude-sonnet-4-6",
        "content": [{ "type": "text", "text": text }],
        "stop_reason": stop_reason,
        "usage": { "input_tokens": 10, "output_tokens": 5 },
    })
}

#[tokio::test]
async fn good_reply_is_traced_with_its_request() {
    let sent = body("hello", "end_turn");
    let rig = Rig::replying(
        ResponseTemplate::new(200)
            .insert_header("request-id", "req-7")
            .set_body_json(&sent),
    )
    .await;
    assert_eq!(rig.call("say hi").await.unwrap(), "hello");

    let (request, reply) = rig.exchange();
    let on_the_wire: Value = rig.server.received_requests().await.unwrap()[0].body_json().unwrap();
    assert_eq!(request["body"], on_the_wire);
    assert_eq!(request["body"]["messages"][0]["content"], "say hi");
    assert_eq!(reply["status"], 200);
    assert_eq!(reply["request_id"], "req-7");
    assert_eq!(reply["stop_reason"], "end_turn");
    assert_eq!(reply["outcome"], "ok");
    assert_eq!(reply["error"], Value::Null);
    assert_eq!(reply["body"], sent);
}

#[tokio::test]
async fn tool_call_is_traced_like_a_free_call() {
    let rig = Rig::replying(ResponseTemplate::new(200).set_body_json(json!({
        "content": [{ "type": "tool_use", "name": "submit", "input": { "a": 1 } }],
        "stop_reason": "tool_use",
    })))
    .await;
    let tool = ToolSchema {
        name: "submit".into(),
        description: "d".into(),
        input_schema: json!({ "type": "object" }),
        strict: false,
    };
    CallContext::scope(
        rig.context(),
        rig.client.complete_with_tool("sys", "decompose this", tool, None),
    )
    .await
    .unwrap();

    let (request, reply) = rig.exchange();
    assert_eq!(request["body"]["tools"][0]["name"], "submit");
    assert_eq!(reply["body"]["content"][0]["input"]["a"], 1);
}

#[tokio::test]
async fn cut_off_reply_keeps_its_text_in_the_trace() {
    let rig = Rig::replying(ResponseTemplate::new(200).set_body_json(body("half an act", "max_tokens"))).await;
    rig.call("go").await.unwrap_err();

    let (_, reply) = rig.exchange();
    assert_eq!(reply["stop_reason"], "max_tokens");
    assert_eq!(reply["outcome"], "truncated");
    assert_eq!(reply["body"]["content"][0]["text"], "half an act");
}

#[tokio::test]
async fn server_error_is_traced_with_status_and_body() {
    let error = json!({ "error": { "message": "internal" } });
    let rig = Rig::replying(ResponseTemplate::new(500).set_body_json(&error)).await;
    rig.call("go").await.unwrap_err();

    let (_, reply) = rig.exchange();
    assert_eq!(reply["status"], 500);
    assert_eq!(reply["outcome"], "retryable");
    assert_eq!(reply["body"], error);
    assert!(reply["error"].as_str().unwrap().contains("500"), "{reply}");
}

#[tokio::test]
async fn body_that_is_not_json_is_traced_as_text() {
    let rig = Rig::replying(ResponseTemplate::new(200).set_body_string("<html>bad gateway</html>")).await;
    rig.call("go").await.unwrap_err();

    let (_, reply) = rig.exchange();
    assert_eq!(reply["body"], "<html>bad gateway</html>");
    assert_eq!(reply["outcome"], "retryable");
}

#[tokio::test]
async fn timeout_is_traced_without_a_status() {
    let rig = Rig::replying(ResponseTemplate::new(200).set_delay(Duration::from_secs(30))).await;
    // The clock of this runtime jumps to the client's timeout as soon as only
    // timers are left. The server runs on its own clock and never gets there.
    tokio::time::pause();
    rig.call("go").await.unwrap_err();

    let (_, reply) = rig.exchange();
    assert_eq!(reply["status"], Value::Null);
    assert_eq!(reply["body"], Value::Null);
    assert_eq!(reply["outcome"], "retryable");
    assert!(reply["error"].as_str().unwrap().contains("timed out"), "{reply}");
}

#[tokio::test]
async fn bodies_over_100_kb_are_whole_and_the_key_is_nowhere() {
    let prompt = "prompt \u{e9}\n".repeat(20_000);
    let answer = "answer \"quoted\"\n".repeat(20_000);
    let rig = Rig::replying(ResponseTemplate::new(200).set_body_json(body(&answer, "end_turn"))).await;
    rig.call(&prompt).await.unwrap();

    let (request, reply) = rig.exchange();
    assert!(request["body"]["messages"][0]["content"] == prompt.as_str());
    assert!(reply["body"]["content"][0]["text"] == answer.as_str());

    let sent = &rig.server.received_requests().await.unwrap()[0];
    assert_eq!(sent.headers["x-api-key"], API_KEY);
    let file = std::fs::read_to_string(rig.trace.path()).unwrap();
    assert!(!file.contains(API_KEY));
    let mode = rig.trace.path().metadata().unwrap().permissions().mode();
    assert_eq!(mode & 0o777, 0o600);
}

#[tokio::test]
async fn request_line_is_on_disk_before_the_request_arrives() {
    let rig = Rig::new().await;
    let path: PathBuf = rig.trace.path().into();
    Mock::given(method("POST"))
        .respond_with(move |_: &Request| {
            let trace = std::fs::read_to_string(&path).unwrap_or_default();
            let seen = trace.lines().count().to_string();
            ResponseTemplate::new(200).set_body_json(body(&seen, "end_turn"))
        })
        .mount(&rig.server)
        .await;
    assert_eq!(rig.call("go").await.unwrap(), "1", "lines when the request arrived");
}

#[tokio::test]
async fn works_that_run_at_once_keep_their_own_ids() {
    let rig = Rig::replying(
        ResponseTemplate::new(200)
            .set_body_json(body("ok", "end_turn"))
            .set_delay(Duration::from_millis(50)),
    )
    .await;
    let work = |name: &'static str, attempt: u32, first_turn: u32| {
        let context = CallContext {
            work_id: Some(name.into()),
            attempt: Some(attempt),
            ..rig.context()
        };
        let client = &rig.client;
        CallContext::scope(context, async move {
            for turn in first_turn..first_turn + 3 {
                CallContext::begin_iteration(turn);
                let messages = [Message::user(format!("{name} {attempt} {turn}"))];
                client.complete_free("sys", &messages, None).await.unwrap();
            }
        })
    };
    tokio::join!(work("wk-a", 1, 1), work("wk-b", 2, 11));

    let lines = lines(rig.trace.path());
    assert_eq!(lines.len(), 12);
    let ids = |l: &Value| {
        format!(
            "{} {} {}",
            l["work"].as_str().unwrap(),
            l["attempt"],
            l["iteration"].as_u64().unwrap()
        )
    };
    let (requests, replies): (Vec<_>, Vec<_>) = lines.iter().partition(|l| l["data"]["event"] == "request");
    for request in &requests {
        assert_eq!(request["data"]["body"]["messages"][0]["content"], ids(request));
        let reply = replies
            .iter()
            .find(|r| r["data"]["call"] == request["data"]["call"])
            .unwrap();
        assert_eq!(ids(reply), ids(request));
    }
    assert_ne!(lines[0]["work"], lines[1]["work"], "the two Works did not overlap");
}

#[tokio::test]
async fn line_that_cannot_be_written_leads_to_a_lost_line() {
    let mut rig = Rig::replying(ResponseTemplate::new(200).set_body_json(body("ok", "end_turn"))).await;
    let run_dir = rig.dir.path().join("run");
    rig.trace = Arc::new(Trace::new(run_dir.join(TRACE_FILENAME)));
    assert_eq!(
        rig.call("first").await.unwrap(),
        "ok",
        "the call goes on without a trace"
    );
    std::fs::create_dir(&run_dir).unwrap();
    rig.call("second").await.unwrap();

    let lines = lines(rig.trace.path());
    let kinds: Vec<_> = lines.iter().map(|l| l["kind"].as_str().unwrap()).collect();
    assert_eq!(kinds, ["lost", "call", "call"]);
    assert_eq!(lines[0]["data"]["count"], 2);
}
