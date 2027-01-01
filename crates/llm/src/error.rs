//! Typed errors surfaced by `LlmClient` implementations.
//!
//! The split into variants encodes *invariants*, not *policy*:
//! "retrying this same call with this same config will almost certainly
//! fail" is an invariant the caller cannot learn by inspecting
//! `stop_reason` or scraping error body strings. Retry counts and
//! backoff shape remain caller-owned (the decomposer picks a
//! `RetryStrategy`); the taxonomy here just surfaces the
//! what-retrying-achieves signal in a form callers can `match` on.

use crate::usage::Usage;

/// Errors returned by the calls of `LlmClient`.
#[derive(thiserror::Error)]
pub enum LlmError {
    /// Transient condition. The caller's retry policy may re-issue the
    /// same call and reasonably expect a different result. The typed
    /// `RetryableReason` lets a backoff strategy distinguish a rate limit
    /// (honor `retry-after`) from a 5xx (exponential backoff) from a
    /// network blip, instead of scraping an opaque string.
    #[error("retryable LLM call failure: {reason}")]
    Retryable { reason: RetryableReason },

    /// Permanent condition for this call shape. Retrying identically
    /// will fail identically. The caller must either change inputs
    /// (e.g. a different schema) or abort.
    #[error("fatal LLM call failure: {reason:?}")]
    Fatal { reason: FatalReason },

    /// The reply reached its limit before it was finished: `max_tokens`, or
    /// what the conversation left of the context window. The same call would
    /// be cut off again, so it is not `Retryable`. The caller can go on with
    /// what `text` holds, or ask for less, so it is not `Fatal`.
    /// `text` is the first text block as far as it got, empty when there is
    /// none. Errors end up in prompts, logs and records, so neither `Display`
    /// nor `Debug` prints it. The trace holds the whole body.
    #[error("the reply was cut off at the limit of {limit} output tokens")]
    Truncated { text: String, limit: u32, usage: Usage },
}

impl std::fmt::Debug for LlmError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            LlmError::Retryable { reason } => f.debug_struct("Retryable").field("reason", reason).finish(),
            LlmError::Fatal { reason } => f.debug_struct("Fatal").field("reason", reason).finish(),
            LlmError::Truncated { text, limit, usage } => f
                .debug_struct("Truncated")
                .field("text_bytes", &text.len())
                .field("limit", limit)
                .field("usage", usage)
                .finish(),
        }
    }
}

/// Typed causes for `LlmError::Retryable`. Replaces the bare string so a
/// retry strategy can `match` the failure class. `retry-after` is
/// captured here (for `RateLimited`); the response's request-id header is
/// captured onto the call span for diagnostics rather than into the enum.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RetryableReason {
    /// HTTP 429. `retry_after` is the parsed `retry-after` header (seconds)
    /// when present — the caller's backoff should honor it.
    RateLimited { retry_after: Option<u64> },
    /// HTTP 529 (Anthropic `overloaded_error`). Back off and retry.
    Overloaded,
    /// HTTP 5xx (and 408). `status` is the concrete code.
    ServerError { status: u16 },
    /// Transport-level failure before a complete HTTP response (timeout,
    /// connect, request build). `detail` is the underlying message.
    Network { detail: String },
    /// A complete HTTP response whose body could not be read or parsed
    /// (truncated read, non-JSON from a broken proxy). `detail` is the
    /// underlying message.
    MalformedBody { detail: String },
}

impl std::fmt::Display for RetryableReason {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            RetryableReason::RateLimited { retry_after } => match retry_after {
                Some(s) => write!(f, "rate limited (retry-after: {s}s)"),
                None => write!(f, "rate limited"),
            },
            RetryableReason::Overloaded => write!(f, "server overloaded (HTTP 529)"),
            RetryableReason::ServerError { status } => write!(f, "server error (HTTP {status})"),
            RetryableReason::Network { detail } => write!(f, "network error: {detail}"),
            RetryableReason::MalformedBody { detail } => write!(f, "malformed response body: {detail}"),
        }
    }
}

impl LlmError {
    /// Token usage the provider billed on an error-classified 200
    /// response. A cut-off reply (`Truncated`), a refused one (`Refused`) and one
    /// of the wrong form (`SchemaValidation`) are HTTP 200s that cost tokens but
    /// short-circuit before the success path's metering. The metered
    /// client records this on the error path so the cost counters see
    /// the expensive failures (Phase 1 of the code-review remediation).
    pub fn billed_usage(&self) -> Option<&Usage> {
        match self {
            LlmError::Fatal { reason } => match reason {
                FatalReason::SchemaValidation { usage, .. } | FatalReason::Refused { usage, .. } => Some(usage),
                _ => None,
            },
            LlmError::Truncated { usage, .. } => Some(usage),
            LlmError::Retryable { .. } => None,
        }
    }

    /// There was a reply, and nothing in it that can be read: it was cut off, it calls no
    /// tool, or its input is no JSON. Another call can bring a better one.
    pub fn is_unreadable_reply(&self) -> bool {
        matches!(
            self,
            LlmError::Truncated { .. }
                | LlmError::Fatal {
                    reason: FatalReason::SchemaValidation { .. }
                }
        )
    }

    /// Another prompt changes nothing: the key, the schema or the configuration is wrong, the
    /// cost cap is reached, or the model refused.
    pub fn is_final(&self) -> bool {
        match self {
            LlmError::Fatal { reason } => !matches!(reason, FatalReason::SchemaValidation { .. }),
            LlmError::Retryable { .. } | LlmError::Truncated { .. } => false,
        }
    }
}

/// Typed causes for `LlmError::Fatal`. Each variant names a class of
/// failure the caller might handle differently (e.g., the decomposer
/// uses `SchemaValidation` as its signal to try the text-parse
/// fallback path).
#[derive(Debug)]
pub enum FatalReason {
    /// 401 / 403 from the provider. API key missing, invalid, or revoked.
    Auth(String),

    /// 400 with an `invalid_request_error`.
    BadRequest(String),

    /// The reply does not have the form that the caller asked for: no call
    /// of the tool, an input that is not JSON, or one that broke its schema.
    /// This captures STRUCTURAL problems only; semantic validation (required
    /// fields, field types matching the caller's JSON Schema) is the
    /// caller's job, not `llm`'s.
    ///
    /// `Fatal`, because the identical call is not worth a blind retry. The
    /// model is asked for the call and not forced, so a caller asks again
    /// and says what was wrong (`is_unreadable_reply`).
    SchemaValidation { message: String, usage: Usage },

    /// The model refused to answer. The same prompt brings the same answer.
    Refused { message: String, usage: Usage },

    /// Config was missing the API key, or the key env var was unset,
    /// or the base URL was malformed.
    ConfigInvalid(String),

    /// This `LlmClient` has no such call. The value is the call's name.
    NotSupported(&'static str),
}

#[cfg(test)]
mod tests;
