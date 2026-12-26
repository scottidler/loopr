//! The one HTTP exchange with the Messages API, and its two trace lines.
//!
//! The request line is on disk before the request goes out, and the reply line
//! after the reply is classified, whatever came back. Both carry the same
//! `call` number. A request without a reply means that the process died or the
//! call was aborted. The trace is written here because only here the raw body,
//! the status and the text of a cut-off reply exist.

use std::error::Error;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Instant;

use reqwest::StatusCode;
use reqwest::header::{CONTENT_TYPE, HeaderMap, HeaderValue};
use serde::Serialize;
use serde_json::{Value, json};
use tracing::debug;

use super::AnthropicClient;
use crate::call::CallContext;
use crate::error::{FatalReason, LlmError, RetryableReason};

const CALL_KIND: &str = "call";

/// Numbers the calls of this process.
static NEXT_CALL: AtomicU64 = AtomicU64::new(1);

impl AnthropicClient {
    /// Send `body` once and let `classify` turn the status, the bytes and the
    /// `retry-after` seconds into the result.
    pub(super) async fn exchange<T>(
        &self,
        body: &impl Serialize,
        classify: impl FnOnce(StatusCode, &[u8], Option<u64>) -> Result<T, LlmError>,
    ) -> Result<T, LlmError> {
        let payload = serde_json::to_vec(body).map_err(|e| LlmError::Fatal {
            reason: FatalReason::BadRequest(format!("request body cannot be serialized: {e}")),
        })?;
        let line = ReplyLine::after_request(&payload);

        let sent = self
            .http
            .post(format!("{}/v1/messages", self.config.api_base_url))
            .header(CONTENT_TYPE, HeaderValue::from_static("application/json"))
            .body(payload)
            .send()
            .await;
        let response = match sent {
            Ok(response) => response,
            Err(e) => {
                let detail = error_chain(&e);
                let err = reqwest_err_to_llm_error(e);
                line.write(None, None, err_outcome(&err), Some(detail));
                return Err(err);
            }
        };

        let status = response.status();
        // Read before the body is consumed. `retry_after` feeds the typed
        // RateLimited reason; `request_id` is diagnostic.
        let retry_after = parse_retry_after(response.headers());
        let request_id = request_id_header(response.headers());
        debug!(
            ?retry_after,
            request_id = request_id.as_deref().unwrap_or(""),
            "anthropic response headers"
        );
        let head = Some(ReplyHead { status, request_id });
        let bytes = match response.bytes().await {
            Ok(bytes) => bytes,
            Err(e) => {
                let detail = error_chain(&e);
                let err = LlmError::Retryable {
                    reason: RetryableReason::MalformedBody {
                        detail: format!("failed to read response body: {e}"),
                    },
                };
                line.write(head, None, err_outcome(&err), Some(detail));
                return Err(err);
            }
        };

        let result = classify(status, &bytes, retry_after);
        match &result {
            Ok(_) => line.write(head, Some(&bytes), "ok", None),
            Err(e) => line.write(head, Some(&bytes), err_outcome(e), Some(e.to_string())),
        }
        result
    }
}

struct ReplyHead {
    status: StatusCode,
    request_id: Option<String>,
}

/// The reply line still to be written for a request line that is on disk.
struct ReplyLine {
    context: CallContext,
    call: u64,
    sent_at: Instant,
}

impl ReplyLine {
    /// Write the request line. `payload` is the body as it goes out. The API
    /// key is a header, so it is not in there.
    fn after_request(payload: &[u8]) -> Self {
        let context = CallContext::current();
        let call = NEXT_CALL.fetch_add(1, Ordering::Relaxed);
        context.record(
            CALL_KIND,
            json!({ "event": "request", "call": call, "body": json_or_text(payload) }),
        );
        Self {
            context,
            call,
            sent_at: Instant::now(),
        }
    }

    fn write(self, head: Option<ReplyHead>, body: Option<&[u8]>, outcome: &str, error: Option<String>) {
        let (status, request_id) = match head {
            Some(head) => (Some(head.status.as_u16()), head.request_id),
            None => (None, None),
        };
        let body = body.map(json_or_text);
        let stop_reason = body.as_ref().and_then(|b| b.get("stop_reason")).cloned();
        self.context.record(
            CALL_KIND,
            json!({
                "event": "reply",
                "call": self.call,
                "status": status,
                "request_id": request_id,
                "latency_ms": self.sent_at.elapsed().as_millis() as u64,
                "stop_reason": stop_reason,
                "outcome": outcome,
                "error": error,
                "body": body,
            }),
        );
    }
}

fn err_outcome(e: &LlmError) -> &'static str {
    match e {
        LlmError::Retryable { .. } => "retryable",
        LlmError::Fatal { .. } => "fatal",
        LlmError::Truncated { .. } => "truncated",
    }
}

/// The body as JSON, or as text when it is not JSON.
fn json_or_text(bytes: &[u8]) -> Value {
    serde_json::from_slice(bytes).unwrap_or_else(|_| Value::String(String::from_utf8_lossy(bytes).into_owned()))
}

/// The error with its causes. `reqwest` names the timeout only in a cause.
fn error_chain(e: &dyn Error) -> String {
    let mut text = e.to_string();
    let mut source = e.source();
    while let Some(cause) = source {
        text.push_str(": ");
        text.push_str(&cause.to_string());
        source = cause.source();
    }
    text
}

/// Parse the `retry-after` response header to whole seconds. Anthropic
/// sends it as an integer-seconds value on 429s; a missing or
/// unparseable header yields `None` (the caller falls back to its own
/// backoff schedule).
fn parse_retry_after(headers: &HeaderMap) -> Option<u64> {
    headers.get("retry-after")?.to_str().ok()?.trim().parse::<u64>().ok()
}

/// Pull the provider's request-id header for diagnostics. Anthropic uses
/// `request-id`; some gateways echo `x-request-id`.
fn request_id_header(headers: &HeaderMap) -> Option<String> {
    headers
        .get("request-id")
        .or_else(|| headers.get("x-request-id"))
        .and_then(|v| v.to_str().ok())
        .map(str::to_string)
}

fn reqwest_err_to_llm_error(e: reqwest::Error) -> LlmError {
    // `is_builder()` covers URL parsing and other client-construction
    // failures that happen when the `reqwest::RequestBuilder` is built
    // from a bad URL string — retrying identically will fail
    // identically, so this is Fatal. The URL validation in
    // `AnthropicClient::new` catches the common case at construction
    // time; this branch catches anything that slips past (e.g. a
    // builder failing mid-send for a reason our pre-check missed).
    if e.is_builder() {
        return LlmError::Fatal {
            reason: FatalReason::ConfigInvalid(format!("request builder error: {e}")),
        };
    }
    LlmError::Retryable {
        reason: RetryableReason::Network { detail: format!("{e}") },
    }
}

#[cfg(test)]
mod tests;
