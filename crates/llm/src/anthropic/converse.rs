//! `converse`: one call of a conversation with tools.

use reqwest::StatusCode;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tracing::{instrument, warn};

use super::{
    AnthropicClient, ToolSchemaWire, build_system_block, content_of, extract_usage, read_body, to_wire_block, wire_role,
};
use crate::error::{FatalReason, LlmError};
use crate::message::{Message, MessageContent, StopReason, Turn};
use crate::tool::ToolSchema;
use crate::usage::Usage;

/// The stop reason of a reply whose strict tool has an input of another form.
const SCHEMA_BROKEN: &str = "schema_enforcement_failed";

/// No `tool_choice`: the model decides whether to use a tool.
#[derive(Serialize)]
struct ConverseRequest<'a> {
    model: &'a str,
    max_tokens: u32,
    #[serde(skip_serializing_if = "Value::is_null")]
    system: Value,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    tools: Vec<ToolSchemaWire<'a>>,
    messages: Vec<Value>,
}

impl AnthropicClient {
    pub(super) async fn send_converse_request(
        &self,
        system: &str,
        messages: &[Message],
        tools: &[ToolSchema],
        model: &str,
    ) -> Result<(Turn, Usage), LlmError> {
        let unmarked: Vec<Value> = messages.iter().map(to_wire_message).collect();
        let mut marked = unmarked.clone();
        mark_shared_start(&mut marked);
        mark_last_block(&mut marked);
        let body = ConverseRequest {
            model,
            max_tokens: self.config.max_tokens,
            system: build_system_block(system),
            tools: tools.iter().map(ToolSchemaWire::from).collect(),
            messages: marked,
        };
        self.exchange(&body, Some(&unmarked), classify_converse_response).await
    }
}

/// `content` is always a list of blocks, so that a message has the same form
/// with and without the cache marker.
fn to_wire_message(message: &Message) -> Value {
    let content: Vec<Value> = message.content.iter().map(to_wire_block).collect();
    json!({ "role": wire_role(&message.role), "content": content })
}

/// Put the cache marker on the last block of the last message, so that the
/// next round reads everything up to there from the cache.
fn mark_last_block(messages: &mut [Value]) {
    let content = messages
        .last_mut()
        .and_then(|message| message["content"].as_array_mut());
    mark(content.and_then(|content| content.last_mut()));
}

/// When the first message has several blocks, put a marker on its first one:
/// another conversation can start with the same block.
fn mark_shared_start(messages: &mut [Value]) {
    let content = messages
        .first_mut()
        .and_then(|message| message["content"].as_array_mut());
    mark(content.filter(|c| c.len() > 1).and_then(|content| content.first_mut()));
}

fn mark(block: Option<&mut Value>) {
    if let Some(Value::Object(block)) = block {
        block.insert("cache_control".to_string(), json!({ "type": "ephemeral" }));
    }
}

#[instrument(
    name = "llm.anthropic.classify_converse_response",
    level = "debug",
    skip_all,
    fields(status = status.as_u16(), body_bytes = body.len()),
    err,
)]
fn classify_converse_response(
    status: StatusCode,
    body: &[u8],
    retry_after: Option<u64>,
) -> Result<(Turn, Usage), LlmError> {
    let response = read_body(status, body, retry_after)?;
    let usage = extract_usage(&response);
    if response["stop_reason"] == SCHEMA_BROKEN {
        return Err(LlmError::Fatal {
            reason: FatalReason::SchemaValidation {
                message: format!("the input of a tool broke its schema (stop reason `{SCHEMA_BROKEN}`)"),
                usage,
            },
        });
    }
    let content = content_of(&response, &usage)?
        .iter()
        .map(|block| read_block(block, &usage))
        .collect::<Result<_, _>>()?;
    let stop_reason = read_stop_reason(&response["stop_reason"]);
    Ok((Turn { content, stop_reason }, usage))
}

/// A block of a known type that lacks a field is an error. Kept like one of an
/// unknown type, a tool request would never get its result.
fn read_block(block: &Value, usage: &Usage) -> Result<MessageContent, LlmError> {
    let kind = block["type"].as_str();
    match MessageContent::deserialize(block) {
        Ok(MessageContent::Other(_)) | Err(_) if matches!(kind, None | Some("text" | "tool_use")) => {
            // Without the block: errors are logged, and it can hold tool input.
            Err(LlmError::Fatal {
                reason: FatalReason::SchemaValidation {
                    message: format!("a content block of type {kind:?} lacks a field"),
                    usage: usage.clone(),
                },
            })
        }
        Ok(known) => Ok(known),
        Err(_) => Ok(MessageContent::Other(block.clone())),
    }
}

fn read_stop_reason(reason: &Value) -> StopReason {
    match reason.as_str() {
        Some("tool_use") => StopReason::ToolUse,
        Some("end_turn") => StopReason::EndTurn,
        Some("max_tokens") => StopReason::MaxTokens,
        Some("model_context_window_exceeded") => StopReason::ContextFull,
        Some("refusal") => StopReason::Refusal,
        _ => {
            warn!(stop_reason = %reason, "stop reason is not known and counts as end_turn");
            StopReason::EndTurn
        }
    }
}
