//! Thinking blocks for scripted models, with the rule of the API for them: a
//! block is bound to everything before it, and is refused after a change there.

use std::hash::{DefaultHasher, Hash, Hasher};

use serde_json::json;

use llm::{Message, MessageContent, Turn};

/// `sign` gives it its signature.
pub(crate) fn thinking(text: &str) -> MessageContent {
    MessageContent::Other(json!({ "type": "thinking", "thinking": text }))
}

pub(crate) fn redacted() -> MessageContent {
    MessageContent::Other(json!({ "type": "redacted_thinking" }))
}

/// `turn` with thinking at its start.
pub(crate) fn after_thinking(mut turn: Turn) -> Turn {
    turn.content.splice(0..0, [thinking("let me see"), redacted()]);
    turn
}

pub(crate) fn has_thinking(messages: &[Message]) -> bool {
    let mut blocks = messages.iter().flat_map(|m| &m.content);
    blocks.any(|block| signature_key(block).is_some())
}

/// Bind the thinking in a reply to the messages that were sent and to what
/// comes before it in the reply.
pub(crate) fn sign(turn: &mut Turn, sent: &[Message]) {
    let mut before = DefaultHasher::new();
    sent.iter().for_each(|message| hash_all(&message.content, &mut before));
    "message".hash(&mut before);
    for block in &mut turn.content {
        if let Some(key) = signature_key(block)
            && let MessageContent::Other(block) = block
        {
            block[key] = signature(&before).into();
        }
        hash(block, &mut before);
    }
}

/// Panics where the API would refuse the thinking in a request.
pub(crate) fn check(messages: &[Message]) {
    let mut before = DefaultHasher::new();
    for (at, message) in messages.iter().enumerate() {
        "message".hash(&mut before);
        for block in &message.content {
            if let Some(key) = signature_key(block)
                && let MessageContent::Other(block) = block
            {
                assert_eq!(
                    block[key],
                    signature(&before),
                    "the thinking in message {at} is bound to a different conversation"
                );
            }
            hash(block, &mut before);
        }
        let last = message.content.last();
        assert!(last.and_then(signature_key).is_none(), "message {at} ends in thinking");
    }
}

/// Where a thinking block has its signature. `None` for every other block.
fn signature_key(block: &MessageContent) -> Option<&'static str> {
    let MessageContent::Other(block) = block else {
        return None;
    };
    match block["type"].as_str()? {
        "thinking" => Some("signature"),
        "redacted_thinking" => Some("data"),
        _ => None,
    }
}

fn signature(before: &DefaultHasher) -> String {
    format!("signature-{}", before.finish())
}

fn hash_all(content: &[MessageContent], into: &mut DefaultHasher) {
    "message".hash(into);
    content.iter().for_each(|block| hash(block, into));
}

fn hash(block: &MessageContent, into: &mut DefaultHasher) {
    match block {
        MessageContent::Text { text } => text.hash(into),
        MessageContent::ToolUse { id, name, input } => (id, name, input.to_string()).hash(into),
        MessageContent::ToolResult {
            tool_use_id,
            content,
            is_error,
        } => (tool_use_id, content, is_error).hash(into),
        MessageContent::Other(block) => block.to_string().hash(into),
    }
}
