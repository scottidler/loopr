//! Streamed replies, from a server that sends them piece by piece.
//!
//! The server runs in the runtime of the test. With a paused clock both sides
//! wait on the same virtual time, see `run_clock`.

#![allow(clippy::unwrap_used)]

use std::sync::{Arc, Mutex};
use std::time::Duration;

use llm::{
    AnthropicClient, CallContext, FatalReason, LlmClient, LlmConfig, LlmError, Message, MessageContent, MessageRole,
    RetryableReason, StopReason, ToolSchema, Turn, Usage,
};
use serde_json::{Value, json};
use telemetry::{TRACE_FILENAME, Trace};
use tempfile::TempDir;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::time::{Instant, sleep};

/// The limit on silence for `MAX_TOKENS`: 60 + 1024 / 40.
const SILENCE: Duration = Duration::from_secs(85);
const MAX_TOKENS: u32 = 1024;

#[derive(Clone)]
enum Step {
    /// Sent as one chunk, which arrives as one chunk.
    Send(Vec<u8>),
    Wait(Duration),
    /// Close the connection in the middle of the reply.
    Cut,
    /// Nothing more, and the connection stays open.
    Hang,
}

struct Rig {
    client: AnthropicClient,
    requests: Arc<Mutex<Vec<Value>>>,
    dir: TempDir,
}

impl Rig {
    /// A server that plays `steps` for every request, after the head of a
    /// streamed reply.
    async fn playing(steps: Vec<Step>) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let config = LlmConfig {
            api_base_url: format!("http://{}", listener.local_addr().unwrap()),
            max_tokens: MAX_TOKENS,
            ..LlmConfig::default()
        };
        let requests = Arc::new(Mutex::new(Vec::new()));
        let seen = Arc::clone(&requests);
        tokio::spawn(async move {
            loop {
                let (socket, _) = listener.accept().await.unwrap();
                tokio::spawn(answer(socket, steps.clone(), Arc::clone(&seen)));
            }
        });
        Self {
            client: AnthropicClient::new(config, "test-key".into()).unwrap(),
            requests,
            dir: tempfile::tempdir().unwrap(),
        }
    }

    async fn streaming(events: &[Value]) -> Self {
        Self::playing(vec![Step::Send(sse(events))]).await
    }

    async fn converse(&self, messages: &[Message]) -> Result<(Turn, Usage), LlmError> {
        let tool = ToolSchema {
            name: "read".into(),
            description: "Read a file".into(),
            input_schema: json!({ "type": "object" }),
            strict: false,
        };
        let context = CallContext {
            trace: Some(Arc::new(Trace::new(self.dir.path().join(TRACE_FILENAME)))),
            ..CallContext::default()
        };
        CallContext::scope(context, self.client.converse("sys", messages, &[tool], None)).await
    }

    async fn ask(&self) -> Result<(Turn, Usage), LlmError> {
        self.converse(&[Message::user("go")]).await
    }

    /// The reply line of the last call.
    fn reply_line(&self) -> Value {
        let trace = std::fs::read_to_string(self.dir.path().join(TRACE_FILENAME)).unwrap();
        let line: Value = serde_json::from_str(trace.lines().last().unwrap()).unwrap();
        assert_eq!(line["data"]["event"], "reply");
        line["data"].clone()
    }
}

/// Read one request, keep its body, and play the steps.
async fn answer(mut socket: TcpStream, steps: Vec<Step>, requests: Arc<Mutex<Vec<Value>>>) {
    let mut read = Vec::new();
    let body = loop {
        socket.read_buf(&mut read).await.unwrap();
        let text = String::from_utf8_lossy(&read);
        let Some((head, body)) = text.split_once("\r\n\r\n") else {
            continue;
        };
        let head = head.to_lowercase();
        let (_, length) = head.split_once("content-length: ").unwrap();
        let length: usize = length.lines().next().unwrap().parse().unwrap();
        if body.len() >= length {
            break serde_json::from_str(body).unwrap();
        }
    };
    requests.lock().unwrap().push(body);

    let mut head_sent = false;
    for step in steps {
        match step {
            Step::Wait(time) => sleep(time).await,
            Step::Hang => std::future::pending().await,
            Step::Cut => return,
            Step::Send(bytes) => {
                if !head_sent {
                    let head = "HTTP/1.1 200 OK\r\ncontent-type: text/event-stream; charset=utf-8\r\n\
                                request-id: req-1\r\ntransfer-encoding: chunked\r\n\r\n";
                    socket.write_all(head.as_bytes()).await.unwrap();
                    head_sent = true;
                }
                let mut chunk = format!("{:x}\r\n", bytes.len()).into_bytes();
                chunk.extend(bytes);
                chunk.extend(b"\r\n");
                // The client has seen enough after `message_stop`.
                if socket.write_all(&chunk).await.is_err() {
                    return;
                }
            }
        }
    }
    let _ = socket.write_all(b"0\r\n\r\n").await;
}

/// Let a paused clock run fast: one second, then a pause in which both sides
/// handle what has arrived. Left alone, the clock jumps to the next timer as
/// soon as no task can run, also while bytes are still on their way.
fn run_clock() {
    tokio::spawn(async {
        loop {
            for _ in 0..20 {
                tokio::task::yield_now().await;
            }
            std::thread::sleep(Duration::from_micros(200));
            tokio::time::advance(Duration::from_secs(1)).await;
        }
    });
}

fn sse(events: &[Value]) -> Vec<u8> {
    let line = |e: &Value| format!("event: {}\ndata: {e}\n\n", e["type"].as_str().unwrap());
    events.iter().map(line).collect::<String>().into_bytes()
}

fn start() -> Value {
    json!({ "type": "message_start", "message": {
        "id": "msg_1", "type": "message", "role": "assistant", "model": "claude-sonnet-4-6",
        "content": [], "stop_reason": null,
        "usage": { "input_tokens": 10, "output_tokens": 1,
                   "cache_creation_input_tokens": 20, "cache_read_input_tokens": 300 },
    }})
}

fn block(index: u32, block: Value, deltas: &[Value]) -> Vec<Value> {
    let mut events = vec![json!({ "type": "content_block_start", "index": index, "content_block": block })];
    let delta = |d: &Value| json!({ "type": "content_block_delta", "index": index, "delta": d });
    events.extend(deltas.iter().map(delta));
    events.push(json!({ "type": "content_block_stop", "index": index }));
    events
}

fn text(index: u32, pieces: &[&str]) -> Vec<Value> {
    let deltas: Vec<Value> = pieces
        .iter()
        .map(|p| json!({ "type": "text_delta", "text": p }))
        .collect();
    block(index, json!({ "type": "text", "text": "" }), &deltas)
}

fn request(index: u32, id: &str, input: &[&str]) -> Vec<Value> {
    let deltas: Vec<Value> = input
        .iter()
        .map(|p| json!({ "type": "input_json_delta", "partial_json": p }))
        .collect();
    block(
        index,
        json!({ "type": "tool_use", "id": id, "name": "read", "input": {} }),
        &deltas,
    )
}

fn stop(reason: &str) -> Vec<Value> {
    vec![
        json!({ "type": "message_delta", "delta": { "stop_reason": reason, "stop_sequence": null },
                "usage": { "output_tokens": 40, "cache_read_input_tokens": null } }),
        json!({ "type": "message_stop" }),
    ]
}

fn reply(blocks: &[Vec<Value>], reason: &str) -> Vec<Value> {
    let mut events = vec![start(), json!({ "type": "ping" })];
    events.extend(blocks.iter().flatten().cloned());
    events.extend(stop(reason));
    events
}

fn tool_use(id: &str, input: Value) -> MessageContent {
    MessageContent::ToolUse {
        id: id.into(),
        name: "read".into(),
        input,
    }
}

#[tokio::test]
async fn streamed_tool_request_reads_like_a_normal_reply() {
    let events = reply(
        &[
            text(0, &["I will ", "look."]),
            request(1, "t1", &["", "{\"path\": \"src/", "a.rs\"}"]),
        ],
        "tool_use",
    );
    let rig = Rig::streaming(&events).await;
    let (turn, usage) = rig.ask().await.unwrap();

    assert_eq!(turn.stop_reason, StopReason::ToolUse);
    let said = MessageContent::Text {
        text: "I will look.".into(),
    };
    assert_eq!(turn.content, [said, tool_use("t1", json!({ "path": "src/a.rs" }))]);
    assert_eq!(usage.output_tokens, 40, "the last count, not the sum");
    assert_eq!(
        (
            usage.input_tokens,
            usage.cache_creation_input_tokens,
            usage.cache_read_input_tokens
        ),
        (10, 20, 300)
    );
    assert_eq!(usage.model.as_deref(), Some("claude-sonnet-4-6"));

    assert_eq!(rig.requests.lock().unwrap()[0]["stream"], true);
    let line = rig.reply_line();
    assert_eq!(
        (&line["outcome"], &line["stop_reason"], &line["request_id"]),
        (&json!("ok"), &json!("tool_use"), &json!("req-1"))
    );
    assert_eq!(
        line["body"]["content"],
        json!([
            { "type": "text", "text": "I will look." },
            { "type": "tool_use", "id": "t1", "name": "read", "input": { "path": "src/a.rs" } },
        ])
    );
}

#[tokio::test]
async fn two_requests_in_one_streamed_reply_keep_their_own_input() {
    // The pieces of the second one start before the first block has ended.
    let mut first = request(0, "t1", &["{\"n\":", " 1}"]);
    let mut second = request(1, "t2", &["{\"n\":", " 2}"]);
    let late = first.split_off(2);
    let rest = second.split_off(2);
    let rig = Rig::streaming(&reply(&[first, second, late, rest], "tool_use")).await;
    let (turn, _) = rig.ask().await.unwrap();
    assert_eq!(
        turn.content,
        [tool_use("t1", json!({ "n": 1 })), tool_use("t2", json!({ "n": 2 }))]
    );
}

#[tokio::test]
async fn cut_off_request_comes_back_with_the_blocks_before_it() {
    let blocks = [
        request(0, "t1", &["{}"]),
        request(1, "t2", &["{\"path\": \"a.rs\", \"content\": \"fn"]),
    ];
    let rig = Rig::streaming(&reply(&blocks, "max_tokens")).await;
    let (turn, usage) = rig.ask().await.unwrap();
    assert_eq!(turn.stop_reason, StopReason::MaxTokens);
    assert_eq!(usage.output_tokens, 40);
    assert_eq!(
        turn.content,
        [
            tool_use("t1", json!({})),
            tool_use("t2", json!("{\"path\": \"a.rs\", \"content\": \"fn")),
        ]
    );
}

#[tokio::test]
async fn input_that_is_not_json_is_kept_as_text_and_goes_back_as_an_object() {
    let rig = Rig::streaming(&reply(&[request(0, "t1", &["{path: a.rs}"])], "tool_use")).await;
    let (turn, _) = rig.ask().await.unwrap();
    assert_eq!(turn.content, [tool_use("t1", json!("{path: a.rs}"))]);
    assert_eq!(rig.reply_line()["body"]["content"][0]["input"], "{path: a.rs}");

    let answered = [
        Message::user("go"),
        Message {
            role: MessageRole::Assistant,
            content: turn.content,
        },
        Message::tool_result("t1", "not run"),
    ];
    rig.converse(&answered).await.unwrap();
    let sent = rig.requests.lock().unwrap()[1].clone();
    assert_eq!(sent["messages"][1]["content"][0]["input"], json!({}));
}

#[tokio::test]
async fn character_split_over_two_chunks_stays_whole() {
    let bytes = sse(&reply(&[text(0, &["caf\u{e9} \u{1f980}"])], "end_turn"));
    let middle = bytes.iter().position(|b| *b == 0xc3).unwrap() + 1;
    let halves = vec![Step::Send(bytes[..middle].into()), Step::Send(bytes[middle..].into())];
    let single_bytes = bytes.iter().map(|b| Step::Send(vec![*b])).collect();
    for steps in [halves, single_bytes] {
        let (turn, _) = Rig::playing(steps).await.ask().await.unwrap();
        let whole = MessageContent::Text {
            text: "caf\u{e9} \u{1f980}".into(),
        };
        assert_eq!(turn.content, [whole]);
    }
}

#[tokio::test]
async fn error_event_maps_like_its_http_status() {
    let retryable = |reason| format!("{:?}", LlmError::Retryable { reason });
    let server_error = |status| retryable(RetryableReason::ServerError { status });
    for (kind, expected) in [
        ("overloaded_error", retryable(RetryableReason::Overloaded)),
        (
            "rate_limit_error",
            retryable(RetryableReason::RateLimited { retry_after: None }),
        ),
        ("api_error", server_error(500)),
        ("timeout_error", server_error(504)),
        ("invalid_request_error", "Fatal { reason: BadRequest(".into()),
        ("authentication_error", "Fatal { reason: Auth(".into()),
        ("permission_error", "Fatal { reason: Auth(".into()),
        ("new_error", "Retryable { reason: MalformedBody {".into()),
    ] {
        let mut events = vec![start()];
        events.extend(text(0, &["half an ans"]));
        events.push(json!({ "type": "error", "error": { "type": kind, "message": "because" } }));
        // Whatever comes after the error does not make the reply a good one.
        events.extend(stop("end_turn"));
        let rig = Rig::streaming(&events).await;
        let err = format!("{:?}", rig.ask().await.unwrap_err());
        assert!(err.starts_with(&expected), "{kind}: {err}");

        let line = rig.reply_line();
        assert_eq!(line["body"]["content"][0]["text"], "half an ans");
        let outcome = if err.starts_with("Fatal") { "fatal" } else { "retryable" };
        assert_eq!(line["outcome"], outcome, "{kind}");
    }
}

#[tokio::test]
async fn stream_without_message_stop_is_retryable_and_its_start_is_in_the_trace() {
    let mut events = reply(&[text(0, &["done, "]), request(1, "t1", &["{\"a\""])], "end_turn");
    events.pop();
    for end in [None, Some(Step::Cut)] {
        let mut steps = vec![Step::Send(sse(&events))];
        steps.extend(end);
        let rig = Rig::playing(steps).await;
        let err = rig.ask().await.unwrap_err();
        assert!(
            matches!(
                &err,
                LlmError::Retryable {
                    reason: RetryableReason::MalformedBody { .. }
                }
            ),
            "{err:?}"
        );
        let line = rig.reply_line();
        assert_eq!((&line["status"], &line["outcome"]), (&json!(200), &json!("retryable")));
        assert_eq!(line["body"]["content"][0]["text"], "done, ");
        assert_eq!(line["body"]["content"][1]["input"], "{\"a\"");
    }
}

#[tokio::test(start_paused = true)]
async fn stream_that_goes_silent_ends_at_the_limit() {
    run_clock();
    let mut events = vec![start()];
    events.extend(text(0, &["half an ans"]));
    let rig = Rig::playing(vec![Step::Send(sse(&events)), Step::Hang]).await;
    let asked = Instant::now();
    let err = rig.ask().await.unwrap_err();
    assert!(matches!(err, LlmError::Retryable { .. }), "{err:?}");
    let waited = asked.elapsed();
    assert!(
        waited >= SILENCE && waited < SILENCE + Duration::from_secs(1),
        "{waited:?}"
    );

    let line = rig.reply_line();
    assert_eq!(line["body"]["content"][0]["text"], "half an ans");
    assert!(line["error"].as_str().unwrap().contains("timed out"), "{line}");
}

#[tokio::test(start_paused = true)]
async fn server_that_sends_nothing_ends_at_the_same_limit() {
    run_clock();
    let rig = Rig::playing(vec![Step::Hang]).await;
    let asked = Instant::now();
    let err = rig.ask().await.unwrap_err();
    assert!(
        matches!(
            &err,
            LlmError::Retryable {
                reason: RetryableReason::Network { .. }
            }
        ),
        "{err:?}"
    );
    let waited = asked.elapsed();
    assert!(
        waited >= SILENCE && waited < SILENCE + Duration::from_secs(1),
        "{waited:?}"
    );
}

#[tokio::test(start_paused = true)]
async fn slow_stream_goes_on_as_long_as_something_comes() {
    run_clock();
    // 120 seconds in all, never 85 of them silent.
    let pause = Step::Wait(Duration::from_secs(60));
    let events = reply(&[text(0, &["slow"])], "end_turn");
    let (first, rest) = events.split_at(1);
    let (second, last) = rest.split_at(2);
    let steps = vec![
        Step::Send(sse(first)),
        pause.clone(),
        Step::Send(sse(second)),
        pause,
        Step::Send(sse(last)),
    ];
    let (turn, _) = Rig::playing(steps).await.ask().await.unwrap();
    assert_eq!(turn.content, [MessageContent::Text { text: "slow".into() }]);
}

#[tokio::test(start_paused = true)]
async fn stream_of_nothing_but_pings_ends_at_twice_the_limit() {
    run_clock();
    let ping = Step::Send(sse(&[json!({ "type": "ping" })]));
    let wait = Step::Wait(Duration::from_secs(30));
    let mut steps = vec![Step::Send(sse(&[start()]))];
    steps.extend((0..20).flat_map(|_| [wait.clone(), ping.clone()]));
    let rig = Rig::playing(steps).await;
    let asked = Instant::now();
    rig.ask().await.unwrap_err();
    let waited = asked.elapsed();
    assert!(
        waited >= SILENCE * 2 && waited < SILENCE * 2 + Duration::from_secs(5),
        "{waited:?}"
    );
}

#[tokio::test]
async fn block_of_an_unknown_type_goes_back_as_it_came() {
    let thinking = block(
        0,
        json!({ "type": "thinking", "thinking": "", "signature": "" }),
        &[
            json!({ "type": "thinking_delta", "thinking": "let me " }),
            json!({ "type": "thinking_delta", "thinking": "see" }),
            json!({ "type": "signature_delta", "signature": "c2ln" }),
        ],
    );
    let redacted = block(1, json!({ "type": "redacted_thinking", "data": "xyz" }), &[]);
    let rig = Rig::streaming(&reply(&[thinking, redacted, text(2, &["ok"])], "end_turn")).await;
    let (turn, _) = rig.ask().await.unwrap();

    let messages = [
        Message::user("go"),
        Message {
            role: MessageRole::Assistant,
            content: turn.content,
        },
        Message::user("on"),
    ];
    rig.converse(&messages).await.unwrap();
    assert_eq!(
        rig.requests.lock().unwrap()[1]["messages"][1]["content"],
        json!([
            { "type": "thinking", "thinking": "let me see", "signature": "c2ln" },
            { "type": "redacted_thinking", "data": "xyz" },
            { "type": "text", "text": "ok" },
        ])
    );
}

#[tokio::test]
async fn calls_of_the_other_roles_read_a_streamed_reply() {
    let free = |rig: Rig| async move { rig.client.complete_free("sys", &[Message::user("go")], None).await };
    let whole = Rig::streaming(&reply(&[text(0, &["ver", "dict"])], "end_turn")).await;
    let (said, usage) = free(whole).await.unwrap();
    assert_eq!((said.as_str(), usage.output_tokens), ("verdict", 40));

    let cut_off = Rig::streaming(&reply(&[text(0, &["half"])], "max_tokens")).await;
    let err = free(cut_off).await.unwrap_err();
    assert!(
        matches!(&err, LlmError::Truncated { text, limit: MAX_TOKENS, usage }
            if text == "half" && usage.output_tokens == 40),
        "{err:?}"
    );

    let tool = || ToolSchema {
        name: "read".into(),
        description: "d".into(),
        input_schema: json!({ "type": "object" }),
        strict: false,
    };
    let good = Rig::streaming(&reply(&[request(0, "t1", &["{\"works\": []}"])], "tool_use")).await;
    let (call, _) = good.client.complete_with_tool("sys", "go", tool(), None).await.unwrap();
    assert_eq!(call.input, json!({ "works": [] }));

    let bad = Rig::streaming(&reply(&[request(0, "t1", &["{works}"])], "tool_use")).await;
    let err = bad
        .client
        .complete_with_tool("sys", "go", tool(), None)
        .await
        .unwrap_err();
    assert!(
        matches!(
            &err,
            LlmError::Fatal {
                reason: FatalReason::SchemaValidation { .. }
            }
        ),
        "{err:?}"
    );
}
