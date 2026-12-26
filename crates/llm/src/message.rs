//! `Message`: the multi-turn conversation unit consumed by
//! `LlmClient::complete_free` and `LlmClient::converse`, and `Turn`, what the
//! latter returns.
//!
//! Lives in `llm` (not `agents`) because the public trait signature of
//! `LlmClient` has `&[Message]`. `llm` depends
//! only on `domain` + `telemetry`; `agents` depends on `llm`.
//! Putting `Message` in `agents` would create a `llm → agents` cycle.

use serde::{Deserialize, Serialize};

/// A single turn in a multi-turn conversation.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Message {
    pub role: MessageRole,
    pub content: Vec<MessageContent>,
}

/// Conversation participant. Serialises as `"user"` / `"assistant"` to
/// match the Anthropic Messages API wire format.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum MessageRole {
    User,
    Assistant,
}

/// The payload of a single content block within a message.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum MessageContent {
    /// Plain text. Used by Director (state summaries), Implementer
    /// self-correction, and Reviewer. Named field `text` matches the
    /// Anthropic wire format and satisfies serde's internal-tag
    /// requirement (a map, not a bare string).
    Text { text: String },
    /// A tool request of the assistant. When `input` is not an object, the
    /// model wrote no valid one: the tool must not run. Text that is not JSON
    /// is a JSON string here, as the model wrote it. The API wants an object,
    /// so `AnthropicClient` sends such a block back with `{}`.
    ToolUse {
        id: String,
        name: String,
        input: serde_json::Value,
    },
    /// The result of a tool request, in the user message right after it. The
    /// API refuses a conversation in which a request has no result.
    ToolResult {
        tool_use_id: String,
        content: String,
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        is_error: bool,
    },
    /// A block of a type that this crate does not know, such as `thinking`. It
    /// goes back to the API as it came.
    #[serde(untagged)]
    Other(serde_json::Value),
}

/// One reply in a conversation with tools.
#[derive(Debug, Clone, PartialEq)]
pub struct Turn {
    /// In the order in which the model wrote them. When the reply was cut off,
    /// the last one can be incomplete.
    pub content: Vec<MessageContent>,
    pub stop_reason: StopReason,
}

/// Why the model stopped.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StopReason {
    /// It waits for the results of its tool requests.
    ToolUse,
    EndTurn,
    /// The reply reached `max-tokens`.
    MaxTokens,
    /// The conversation and the reply filled the model's context window.
    ContextFull,
    Refusal,
}

impl Message {
    /// Construct a user turn with a single `Text` block.
    pub fn user(text: impl Into<String>) -> Self {
        Self {
            role: MessageRole::User,
            content: vec![MessageContent::Text { text: text.into() }],
        }
    }

    /// Construct an assistant turn with a single `Text` block.
    pub fn assistant(text: impl Into<String>) -> Self {
        Self {
            role: MessageRole::Assistant,
            content: vec![MessageContent::Text { text: text.into() }],
        }
    }

    /// Construct a user turn carrying a single `ToolResult` block.
    /// The `tool_use_id` must match the `id` on the preceding
    /// `ToolUse` block in the assistant turn.
    pub fn tool_result(tool_use_id: impl Into<String>, content: impl Into<String>) -> Self {
        Self {
            role: MessageRole::User,
            content: vec![MessageContent::ToolResult {
                tool_use_id: tool_use_id.into(),
                content: content.into(),
                is_error: false,
            }],
        }
    }

    /// Returns `true` if this message's content contains any
    /// `ToolResult` block. Used by `trim_history` to identify the
    /// boundary between Logical Turn Arcs.
    pub fn has_tool_result(&self) -> bool {
        self.content
            .iter()
            .any(|c| matches!(c, MessageContent::ToolResult { .. }))
    }
}
