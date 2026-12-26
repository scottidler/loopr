//! A streamed reply, put together into the JSON body of a normal one. So the
//! code that reads replies, and the reply line of the trace, do not know
//! whether a reply was streamed.
//!
//! No I/O here: [`StreamedReply::push`] takes the bytes as they come from the
//! network. They are collected until a line is complete and only then decoded,
//! because a chunk can end in the middle of a character.

use serde_json::{Map, Value, json};
use tracing::{debug, warn};

use super::classify_status;
use crate::error::{LlmError, RetryableReason};

/// Media type of a streamed reply. A reply of any other type is a whole body.
pub(super) const EVENT_STREAM: &str = "text/event-stream";

/// What has arrived of one reply.
#[derive(Debug, Default)]
pub(super) struct StreamedReply {
    /// The bytes after the last line break.
    unfinished_line: Vec<u8>,
    /// The `data` lines of the event that is being read.
    data: Vec<u8>,
    /// The body, without `content` until [`StreamedReply::into_body`].
    message: Option<Map<String, Value>>,
    blocks: Vec<Block>,
    finished: bool,
}

/// One content block. `partial_input` is the input of a tool request as far as
/// it got: JSON in pieces that mean nothing on their own.
#[derive(Debug)]
struct Block {
    index: Option<u64>,
    value: Value,
    partial_input: String,
}

impl StreamedReply {
    /// Take the next bytes. `retry_after` is the header of this reply, for an
    /// `error` event about a rate limit.
    pub(super) fn push(&mut self, bytes: &[u8], retry_after: Option<u64>) -> Result<(), LlmError> {
        for part in bytes.split_inclusive(|b| *b == b'\n') {
            self.unfinished_line.extend_from_slice(part);
            if part.ends_with(b"\n") {
                let line = std::mem::take(&mut self.unfinished_line);
                self.line(line.trim_ascii_end(), retry_after)?;
            }
        }
        Ok(())
    }

    /// Whether `message_stop` has arrived. Only then is the reply complete: a
    /// connection that was closed cleanly says nothing.
    pub(super) fn is_finished(&self) -> bool {
        self.finished
    }

    /// The body of a normal reply, or of what had arrived of one. `None` when
    /// not even its start did.
    pub(super) fn into_body(self) -> Option<Value> {
        let mut message = self.message?;
        let blocks = self.blocks.into_iter().map(Block::into_value).collect();
        message.insert("content".to_string(), Value::Array(blocks));
        Some(Value::Object(message))
    }

    /// An event is one or more `data:` lines and ends with an empty line. Its
    /// type is also in the data, so the `event:` line is not needed.
    fn line(&mut self, line: &[u8], retry_after: Option<u64>) -> Result<(), LlmError> {
        if let Some(data) = line.strip_prefix(b"data:") {
            if !self.data.is_empty() {
                self.data.push(b'\n');
            }
            self.data.extend_from_slice(data.trim_ascii_start());
            return Ok(());
        }
        if !line.is_empty() || self.data.is_empty() {
            return Ok(());
        }
        let data = std::mem::take(&mut self.data);
        let event = serde_json::from_slice(&data).map_err(|e| broken(format!("an event is not JSON: {e}")))?;
        self.event(event, retry_after)
    }

    fn event(&mut self, mut event: Value, retry_after: Option<u64>) -> Result<(), LlmError> {
        match event["type"].as_str().unwrap_or_default() {
            "message_start" => match event["message"].take() {
                Value::Object(message) => self.message = Some(message),
                _ => return Err(broken("`message_start` has no message")),
            },
            "content_block_start" => self.blocks.push(Block {
                index: event["index"].as_u64(),
                value: event["content_block"].take(),
                partial_input: String::new(),
            }),
            "content_block_delta" => {
                let index = event["index"].as_u64();
                let block = self
                    .blocks
                    .iter_mut()
                    .rfind(|block| block.index == index)
                    .ok_or_else(|| broken("a `content_block_delta` belongs to no block"))?;
                block.add(&mut event["delta"]);
            }
            "message_delta" => {
                let message = self
                    .message
                    .as_mut()
                    .ok_or_else(|| broken("`message_delta` came before `message_start`"))?;
                merge(message, &event["delta"]);
                // Cumulative counts: they replace the ones of `message_start`.
                match message.entry("usage").or_insert_with(|| json!({})) {
                    Value::Object(usage) => merge(usage, &event["usage"]),
                    other => *other = event["usage"].take(),
                }
            }
            "message_stop" => {
                if self.message.is_none() {
                    return Err(broken("`message_stop` came before `message_start`"));
                }
                self.finished = true;
            }
            "error" => return Err(error_event(&event, retry_after)),
            "ping" | "content_block_stop" => {}
            unknown => debug!(kind = unknown, "event of a streamed reply is not known and skipped"),
        }
        Ok(())
    }
}

impl Block {
    fn add(&mut self, delta: &mut Value) {
        match delta["type"].as_str().unwrap_or_default() {
            "input_json_delta" => self
                .partial_input
                .push_str(delta["partial_json"].as_str().unwrap_or_default()),
            "text_delta" => self.append("text", delta),
            "thinking_delta" => self.append("thinking", delta),
            "signature_delta" => self.append("signature", delta),
            unknown => warn!(
                delta = unknown,
                block = self.value["type"].as_str(),
                "delta of a content block is not known; the block is incomplete"
            ),
        }
    }

    fn append(&mut self, key: &str, delta: &Value) {
        let more = delta[key].as_str().unwrap_or_default();
        match self.value.get_mut(key) {
            Some(Value::String(text)) => text.push_str(more),
            _ => {
                if let Value::Object(block) = &mut self.value {
                    block.insert(key.to_string(), more.into());
                }
            }
        }
    }

    /// Input that is neither an object nor an array stays as the text that the
    /// model wrote. Without any input, the `{}` of the block's start stays.
    fn into_value(self) -> Value {
        let mut value = self.value;
        if !self.partial_input.is_empty()
            && let Value::Object(block) = &mut value
        {
            let input = match serde_json::from_str(&self.partial_input) {
                Ok(input @ (Value::Object(_) | Value::Array(_))) => input,
                _ => Value::String(self.partial_input),
            };
            block.insert("input".to_string(), input);
        }
        value
    }
}

/// Copy the fields of `from` that have a value.
fn merge(into: &mut Map<String, Value>, from: &Value) {
    for (key, value) in from.as_object().into_iter().flatten() {
        if !value.is_null() {
            into.insert(key.clone(), value.clone());
        }
    }
}

/// The error of an `error` event: the one of its HTTP status. The status of
/// the reply was 200 before the error was known.
fn error_event(event: &Value, retry_after: Option<u64>) -> LlmError {
    let kind = event["error"]["type"].as_str().unwrap_or_default();
    let status = match kind {
        "invalid_request_error" => 400,
        "authentication_error" => 401,
        "billing_error" => 402,
        "permission_error" => 403,
        "not_found_error" => 404,
        "request_too_large" => 413,
        "rate_limit_error" => 429,
        "api_error" => 500,
        "timeout_error" => 504,
        "overloaded_error" => 529,
        _ => return broken(format!("the stream ended with an unknown error: {}", event["error"])),
    };
    classify_status(status, event["error"].to_string(), retry_after)
}

/// A stream that cannot be read to its end. The next try can go well.
pub(super) fn broken(detail: impl Into<String>) -> LlmError {
    LlmError::Retryable {
        reason: RetryableReason::MalformedBody { detail: detail.into() },
    }
}

#[cfg(test)]
mod tests;
