//! `AnthropicClient`: the `LlmClient` that talks to Anthropic's Messages API.
//! One HTTP call per invocation, no retry.
//!
//! `exchange.rs` sends a request and returns the whole reply, `stream.rs` puts
//! a streamed one together, and `converse.rs` is the call with tools. The
//! status code and the reply are classified into `LlmError` variants here.

mod converse;
mod exchange;
mod stream;

use std::time::{Duration, Instant};

use reqwest::header::{HeaderMap, HeaderValue};
use serde::Serialize;
use serde_json::{Value, json};
use tracing::{Instrument, debug, info_span, instrument, warn};

use crate::client::LlmClient;
use crate::config::LlmConfig;
use crate::error::{FatalReason, LlmError, RetryableReason};
use crate::message::{Message, MessageContent, MessageRole, Turn};
use crate::tool::{ToolCall, ToolSchema};
use crate::usage::Usage;

/// Maximum bytes of `system` / `user` prompt to emit as a span field.
/// Beyond this, the span records a truncated preview plus the
/// original byte-length suffix so `events.log` stays bounded on long
/// prompts without losing debugging signal. Locked by design doc
/// Security → Telemetry payload rules.
const PROMPT_PREVIEW_MAX_BYTES: usize = 4096;

/// Longest silence of the API, before the max_tokens-scaled component. The
/// daemon is async, so other IPC traffic is unaffected while a call is
/// outstanding; the limit exists only to guarantee that a call eventually
/// returns an error instead of hanging forever.
const BASE_TIMEOUT_SECS: u64 = 60;

/// Conservative per-token output rate (tokens/sec) used to size the
/// limit. The API can hold back a long tool input until it is complete, and
/// whether it sends pings meanwhile is not documented. So a reply near
/// `max_tokens` must not be aborted at this rate: it would be billed in full
/// and retried into the same limit. Real throughput is far higher.
const TIMEOUT_OUTPUT_TOKENS_PER_SEC: u64 = 40;

/// How long the API may be silent, before the first byte and between two
/// chunks: `BASE + max_tokens / RATE`. The default of 32,000 gives 860s.
fn scaled_timeout_secs(max_tokens: u32) -> u64 {
    BASE_TIMEOUT_SECS + (max_tokens as u64) / TIMEOUT_OUTPUT_TOKENS_PER_SEC
}

/// The whole call may take this many times the limit on silence. Pings reset
/// that limit, and a call has to end at some point.
const CALL_LIMIT_IN_SILENCES: u32 = 2;

/// The limit on silence and the limit on the whole call.
fn time_limits(max_tokens: u32) -> (Duration, Duration) {
    let silence = Duration::from_secs(scaled_timeout_secs(max_tokens));
    (silence, silence * CALL_LIMIT_IN_SILENCES)
}

/// Anthropic Messages API version header value. Pinned to a known-
/// stable date; upgrade deliberately when a specific newer feature is
/// needed. Do not track-the-latest.
const ANTHROPIC_VERSION: &str = "2023-06-01";

/// Concrete `LlmClient` backed by the Anthropic Messages API.
///
/// Holds a `reqwest::Client` configured with the API key baked into
/// `default_headers` as a sensitive `HeaderValue`. The raw API key
/// string is dropped by the time the constructor returns, so no
/// struct field holds the secret; `reqwest`'s own `Debug` impl
/// redacts sensitive header values automatically.
pub struct AnthropicClient {
    http: reqwest::Client,
    config: LlmConfig,
}

impl AnthropicClient {
    /// Build a new client. `api_key` is consumed and dropped inside
    /// this function; only a sensitive `HeaderValue` clone survives
    /// in `http`'s default headers.
    ///
    /// Returns `Fatal(ConfigInvalid)` if the key is empty, the key
    /// is not a valid HTTP header value (e.g. embedded control
    /// characters), or the underlying `reqwest::Client::build` fails
    /// (rare; usually TLS backend misconfiguration).
    #[instrument(
        name = "llm.anthropic.new",
        level = "info",
        skip_all,
        fields(
            model = %config.model,
            api_base_url = %config.api_base_url,
            max_tokens = config.max_tokens,
        ),
        err,
    )]
    pub fn new(config: LlmConfig, api_key: String) -> Result<Self, LlmError> {
        if api_key.is_empty() {
            return Err(LlmError::Fatal {
                reason: FatalReason::ConfigInvalid("empty API key".into()),
            });
        }

        validate_api_base_url(&config.api_base_url)?;

        let mut headers = HeaderMap::new();
        let mut key_val = HeaderValue::from_str(&api_key).map_err(|e| LlmError::Fatal {
            reason: FatalReason::ConfigInvalid(format!("invalid API key header: {e}")),
        })?;
        key_val.set_sensitive(true);
        headers.insert("x-api-key", key_val);
        headers.insert("anthropic-version", HeaderValue::from_static(ANTHROPIC_VERSION));

        let (silence, whole_call) = time_limits(config.max_tokens);
        let http = reqwest::Client::builder()
            .default_headers(headers)
            .read_timeout(silence)
            .timeout(whole_call)
            .build()
            .map_err(|e| LlmError::Fatal {
                reason: FatalReason::ConfigInvalid(format!("reqwest client build failed: {e}")),
            })?;

        Ok(Self { http, config })
    }
}

/// Request-body shape for Anthropic's Messages API. Serialized via
/// `serde_json`; field order is the Messages-API documented order.
///
/// `system` is a `serde_json::Value` holding a one-element array of
/// content blocks (so we can attach `cache_control: ephemeral` to the
/// system block). The Messages API also accepts a bare string for
/// `system`; the array form is required when any block carries
/// `cache_control`. See `build_system_block`.
#[derive(Serialize)]
struct AnthropicRequest<'a> {
    model: &'a str,
    max_tokens: u32,
    #[serde(skip_serializing_if = "Value::is_null")]
    system: Value,
    messages: [AnthropicMessage<'a>; 1],
    tools: [ToolSchemaWire<'a>; 1],
    tool_choice: ToolChoiceWire,
}

#[derive(Serialize)]
struct AnthropicMessage<'a> {
    role: &'a str,
    content: String,
}

#[derive(Serialize)]
struct ToolSchemaWire<'a> {
    name: &'a str,
    description: &'a str,
    input_schema: SchemaWire<'a>,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    strict: bool,
}

impl<'a> From<&'a ToolSchema> for ToolSchemaWire<'a> {
    fn from(tool: &'a ToolSchema) -> Self {
        Self {
            name: &tool.name,
            description: &tool.description,
            input_schema: SchemaWire {
                schema: &tool.input_schema,
                is_ordered: tool.strict,
            },
            strict: tool.strict,
        }
    }
}

/// The API writes the fields of a strict tool in the order of its schema, and a `Value` sorts
/// them by name. The model would have to write a text before it says what it is about. So the
/// fields of an ordered schema go out in the order of its `required`, and the others follow.
struct SchemaWire<'a> {
    schema: &'a Value,
    is_ordered: bool,
}

impl Serialize for SchemaWire<'_> {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let ordered = |schema| SchemaWire {
            schema,
            is_ordered: true,
        };
        match self.schema {
            Value::Object(fields) if self.is_ordered => serializer.collect_map(fields.iter().map(|(name, value)| {
                let value = match name.as_str() {
                    "properties" => Either::Properties(value, &self.schema["required"]),
                    _ => Either::Schema(ordered(value)),
                };
                (name, value)
            })),
            Value::Array(entries) if self.is_ordered => serializer.collect_seq(entries.iter().map(ordered)),
            other => other.serialize(serializer),
        }
    }
}

enum Either<'a> {
    Schema(SchemaWire<'a>),
    /// With the names that are required.
    Properties(&'a Value, &'a Value),
}

impl Serialize for Either<'_> {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let (properties, required) = match self {
            Self::Schema(schema) => return schema.serialize(serializer),
            Self::Properties(properties, required) => (properties, required),
        };
        let required: Vec<&str> = required
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .collect();
        let mut properties: Vec<_> = properties.as_object().into_iter().flatten().collect();
        properties.sort_by_key(|(name, _)| {
            required
                .iter()
                .position(|known| known == name)
                .unwrap_or(required.len())
        });
        serializer.collect_map(properties.into_iter().map(|(name, schema)| {
            let schema = SchemaWire {
                schema,
                is_ordered: true,
            };
            (name, schema)
        }))
    }
}

#[derive(Serialize)]
struct ToolChoiceWire {
    #[serde(rename = "type")]
    kind: &'static str,
    /// One reply, one call: with a strict tool, the model deals its answer out to several.
    disable_parallel_tool_use: bool,
}

/// `user` with the request for the call at its end. The API of the current models refuses a
/// forced call. Asked for here and not in the prompts, no caller can forget it, and a target
/// with its own copies of the prompts has it too.
fn asking_for_the_call(user: &str, tool: &str) -> String {
    format!("{user}\n\nAnswer with one call of the tool `{tool}`, and with nothing else.")
}

/// Request-body shape for `complete_free`. No `tools`, no
/// `tool_choice`: the model replies with plain content blocks.
/// Same `system: Value` shape as `AnthropicRequest` so the cached
/// system block carries across both call paths.
///
/// `content` on each message is a `Value` rather than `&str` because
/// multi-block turns (tool-use arcs) require the content-block array
/// form `[{"type":"...","text":"..."}]` while plain-text turns may use
/// a bare string. `to_wire_content` handles the conversion.
#[derive(Serialize)]
struct AnthropicFreeRequest {
    model: String,
    max_tokens: u32,
    #[serde(skip_serializing_if = "Value::is_null")]
    system: Value,
    messages: Vec<AnthropicFreeMessage>,
}

#[derive(Serialize)]
struct AnthropicFreeMessage {
    role: String,
    content: Value,
}

/// Build the `system` field as a one-element content-block array with
/// `cache_control: { "type": "ephemeral" }`. Anthropic charges for the
/// first request that crosses the per-model cacheable threshold (1024
/// tokens for Haiku, 2048 for Sonnet/Opus 4.x) and reads from the
/// cache on subsequent matching requests, surfacing the result in
/// `usage.cache_creation_input_tokens` / `usage.cache_read_input_tokens`.
/// Below the threshold, the cache silently no-ops; the wire shape is
/// the same either way.
///
/// An EMPTY system prompt returns `Value::Null`, which the request
/// struct's `skip_serializing_if = "Value::is_null"` omits entirely —
/// an empty `{"type":"text","text":""}` block is an invalid request body
/// (finding 7).
fn build_system_block(system: &str) -> Value {
    if system.is_empty() {
        return Value::Null;
    }
    json!([{
        "type": "text",
        "text": system,
        "cache_control": { "type": "ephemeral" }
    }])
}

impl LlmClient for AnthropicClient {
    async fn complete_with_tool(
        &self,
        system: &str,
        user: &str,
        tool: ToolSchema,
        model: Option<&str>,
    ) -> Result<(ToolCall, Usage), LlmError> {
        // Span fields per design doc Security → Telemetry rules:
        // model + prompt byte-lengths + previews (truncated to
        // PROMPT_PREVIEW_MAX_BYTES) + duration. NEVER the tool
        // schema, ToolCall.input, headers, or API key.
        let effective_model = model.unwrap_or(&self.config.model);
        let span = info_span!(
            "llm.anthropic",
            model = %effective_model,
            system_len = system.len(),
            user_len = user.len(),
            system_preview = %truncate_preview(system),
            user_preview = %truncate_preview(user),
            tool_name = %tool.name,
            duration_ms = tracing::field::Empty,
            outcome = tracing::field::Empty,
            input_tokens = tracing::field::Empty,
            output_tokens = tracing::field::Empty,
            cost_micros = tracing::field::Empty,
            model_returned = tracing::field::Empty,
            cache_creation_input_tokens = tracing::field::Empty,
            cache_read_input_tokens = tracing::field::Empty,
            cache_hit_ratio = tracing::field::Empty,
        );
        let started = Instant::now();

        // Instrument the awaited send with the span rather than holding a
        // `span.enter()` guard across the await (finding 7: an entered
        // guard held across `.await` mis-attributes the span when the task
        // yields). Re-enter only for the synchronous recording below.
        let result = self
            .send_request(system, user, &tool, effective_model)
            .instrument(span.clone())
            .await;

        record_result(&span, "llm.anthropic", effective_model, started, &result);
        result
    }

    async fn complete_free(
        &self,
        system: &str,
        messages: &[Message],
        model: Option<&str>,
    ) -> Result<(String, Usage), LlmError> {
        let last_user_preview = messages
            .last()
            .and_then(|m| m.content.first())
            .and_then(|c| {
                if let MessageContent::Text { text } = c {
                    Some(truncate_preview(text))
                } else {
                    None
                }
            })
            .unwrap_or_default();
        let effective_model = model.unwrap_or(&self.config.model);
        let span = info_span!(
            "llm.anthropic.free",
            model = %effective_model,
            system_len = system.len(),
            message_count = messages.len(),
            system_preview = %truncate_preview(system),
            last_user_preview = %last_user_preview,
            duration_ms = tracing::field::Empty,
            outcome = tracing::field::Empty,
            input_tokens = tracing::field::Empty,
            output_tokens = tracing::field::Empty,
            cost_micros = tracing::field::Empty,
            model_returned = tracing::field::Empty,
            cache_creation_input_tokens = tracing::field::Empty,
            cache_read_input_tokens = tracing::field::Empty,
            cache_hit_ratio = tracing::field::Empty,
        );
        let started = Instant::now();

        let result = self
            .send_free_request(system, messages, effective_model)
            .instrument(span.clone())
            .await;

        record_result(&span, "llm.anthropic.free", effective_model, started, &result);
        result
    }

    async fn converse(
        &self,
        system: &str,
        messages: &[Message],
        tools: &[ToolSchema],
        model: Option<&str>,
    ) -> Result<(Turn, Usage), LlmError> {
        let effective_model = model.unwrap_or(&self.config.model);
        let span = info_span!(
            "llm.anthropic.converse",
            model = %effective_model,
            system_len = system.len(),
            message_count = messages.len(),
            tool_count = tools.len(),
            system_preview = %truncate_preview(system),
            duration_ms = tracing::field::Empty,
            outcome = tracing::field::Empty,
            stop_reason = tracing::field::Empty,
            input_tokens = tracing::field::Empty,
            output_tokens = tracing::field::Empty,
            cost_micros = tracing::field::Empty,
            model_returned = tracing::field::Empty,
            cache_creation_input_tokens = tracing::field::Empty,
            cache_read_input_tokens = tracing::field::Empty,
            cache_hit_ratio = tracing::field::Empty,
        );
        let started = Instant::now();
        let result = self
            .send_converse_request(system, messages, tools, effective_model)
            .instrument(span.clone())
            .await;
        if let Ok((turn, _)) = &result {
            span.record("stop_reason", tracing::field::debug(turn.stop_reason));
        }
        record_result(&span, "llm.anthropic.converse", effective_model, started, &result);
        result
    }

    fn model(&self) -> &str {
        &self.config.model
    }
}

impl AnthropicClient {
    async fn send_free_request(
        &self,
        system: &str,
        messages: &[Message],
        model: &str,
    ) -> Result<(String, Usage), LlmError> {
        let wire_messages = messages
            .iter()
            .map(|m| AnthropicFreeMessage {
                role: wire_role(&m.role).to_string(),
                content: to_wire_content(&m.content),
            })
            .collect();
        let body = AnthropicFreeRequest {
            model: model.to_string(),
            max_tokens: self.config.max_tokens,
            system: build_system_block(system),
            messages: wire_messages,
        };

        self.exchange(&body, None, |status, bytes, retry_after| {
            classify_free_response(status, bytes, self.config.max_tokens, retry_after)
        })
        .await
    }

    async fn send_request(
        &self,
        system: &str,
        user: &str,
        tool: &ToolSchema,
        model: &str,
    ) -> Result<(ToolCall, Usage), LlmError> {
        let body = AnthropicRequest {
            model,
            max_tokens: self.config.max_tokens,
            system: build_system_block(system),
            messages: [AnthropicMessage {
                role: "user",
                content: asking_for_the_call(user, &tool.name),
            }],
            tools: [tool.into()],
            tool_choice: ToolChoiceWire {
                kind: "auto",
                disable_parallel_tool_use: true,
            },
        };

        self.exchange(&body, None, |status, bytes, retry_after| {
            classify_response(status, bytes, &tool.name, self.config.max_tokens, retry_after)
        })
        .await
        .map_err(|error| name_a_refused_schema(error, tool))
    }
}

/// A 400 about a strict tool names the tool, so that nobody looks for the fault in a prompt.
fn name_a_refused_schema(error: LlmError, tool: &ToolSchema) -> LlmError {
    match error {
        LlmError::Fatal {
            reason: FatalReason::BadRequest(why),
        } if tool.strict && ["tools.", "schema", "grammar"].iter().any(|word| why.contains(word)) => LlmError::Fatal {
            reason: FatalReason::BadRequest(format!(
                "the API does not take the strict schema of the tool `{}`. This is a fault of loopr and not of the \
                 plan: {why}",
                tool.name
            )),
        },
        other => other,
    }
}

/// Validate `api_base_url` at construction time so a malformed config
/// value surfaces as `Fatal(ConfigInvalid)` immediately instead of as
/// a misclassified `Retryable` at call time.
///
/// Checks: non-empty, no control characters, must parse as a URL,
/// scheme must be `http` or `https`, host must be present, path must
/// not include a trailing slash (since we concatenate `/v1/messages`
/// at call time).
#[instrument(level = "debug", skip_all, fields(url = url_str), err)]
fn validate_api_base_url(url_str: &str) -> Result<(), LlmError> {
    if url_str.is_empty() {
        return Err(LlmError::Fatal {
            reason: FatalReason::ConfigInvalid("empty api-base-url".into()),
        });
    }
    if url_str.chars().any(|c| c.is_control()) {
        return Err(LlmError::Fatal {
            reason: FatalReason::ConfigInvalid("api-base-url contains control characters".into()),
        });
    }
    if url_str.ends_with('/') {
        return Err(LlmError::Fatal {
            reason: FatalReason::ConfigInvalid("api-base-url must not end with a trailing slash".into()),
        });
    }
    let parsed = url::Url::parse(url_str).map_err(|e| LlmError::Fatal {
        reason: FatalReason::ConfigInvalid(format!("api-base-url not a valid URL: {e}")),
    })?;
    match parsed.scheme() {
        "http" | "https" => {}
        other => {
            return Err(LlmError::Fatal {
                reason: FatalReason::ConfigInvalid(format!("api-base-url scheme must be http or https, got {other}")),
            });
        }
    }
    if parsed.host_str().is_none_or(str::is_empty) {
        return Err(LlmError::Fatal {
            reason: FatalReason::ConfigInvalid("api-base-url missing host".into()),
        });
    }
    Ok(())
}

/// Convert a slice of `MessageContent` blocks into the Anthropic wire
/// `content` field. Rules:
/// - Exactly one `Text` block → a bare JSON string (plain string form,
///   matching the existing single-turn wire shape for cache locality).
/// - Any other combination → a JSON array of content-block objects.
fn to_wire_content(blocks: &[MessageContent]) -> Value {
    match blocks {
        [MessageContent::Text { text }] => Value::String(text.clone()),
        blocks => blocks.iter().map(to_wire_block).collect(),
    }
}

fn to_wire_block(block: &MessageContent) -> Value {
    match block {
        MessageContent::Text { text } => json!({ "type": "text", "text": text }),
        MessageContent::ToolUse { id, name, input } => {
            // The API refuses any other input, also in a request that failed.
            let input = if input.is_object() { input.clone() } else { json!({}) };
            json!({ "type": "tool_use", "id": id, "name": name, "input": input })
        }
        MessageContent::ToolResult {
            tool_use_id,
            content,
            is_error,
        } => {
            let mut block = json!({ "type": "tool_result", "tool_use_id": tool_use_id, "content": content });
            if *is_error {
                block["is_error"] = true.into();
            }
            block
        }
        MessageContent::Other(block) => block.clone(),
    }
}

fn wire_role(role: &MessageRole) -> &'static str {
    match role {
        MessageRole::User => "user",
        MessageRole::Assistant => "assistant",
    }
}

/// Truncate a prompt to `PROMPT_PREVIEW_MAX_BYTES` for span emission,
/// preserving UTF-8 boundaries. Longer prompts get an ellipsis plus
/// the original byte-length suffix so readers of `events.log` know a
/// truncation happened and can find the full prompt in the caller's
/// own records.
fn truncate_preview(s: &str) -> String {
    if s.len() <= PROMPT_PREVIEW_MAX_BYTES {
        return s.to_string();
    }
    let mut cut = PROMPT_PREVIEW_MAX_BYTES;
    while !s.is_char_boundary(cut) && cut > 0 {
        cut -= 1;
    }
    format!("{}… [truncated; original {} bytes]", &s[..cut], s.len())
}

/// The `Usage` whose token/cost fields belong on the call span: the
/// success payload's usage, or the billed usage carried on an
/// error-classified 200 (`max_tokens` truncation / schema refusal).
/// `None` for genuine transient/fatal errors that billed nothing.
fn usage_to_record<T>(result: &Result<(T, Usage), LlmError>) -> Option<&Usage> {
    match result {
        Ok((_, usage)) => Some(usage),
        Err(e) => e.billed_usage(),
    }
}

/// Record on `span` how a call ended, and log it as an event inside the span.
/// Token and cost fields are recorded on billed errors too (a reply that was
/// cut off, a refused schema): those 200s cost tokens that must show on the
/// span (vision cost audit).
fn record_result<T>(
    span: &tracing::Span,
    call: &str,
    effective_model: &str,
    started: Instant,
    result: &Result<(T, Usage), LlmError>,
) {
    let _enter = span.enter();
    span.record("duration_ms", started.elapsed().as_millis() as u64);
    if let Some(usage) = usage_to_record(result) {
        record_usage_span(span, effective_model, usage);
    }
    match result {
        Ok((_, usage)) => {
            span.record("outcome", "ok");
            debug!(
                target: "llm.anthropic.cache",
                created = usage.cache_creation_input_tokens,
                read = usage.cache_read_input_tokens,
                ratio = usage.cache_hit_ratio(),
                "{call} call succeeded"
            );
        }
        Err(LlmError::Retryable { reason }) => {
            span.record("outcome", "retryable");
            warn!(reason = %reason, "{call} call failed (retryable)");
        }
        Err(LlmError::Fatal { reason }) => {
            span.record("outcome", "fatal");
            warn!(reason = ?reason, "{call} call failed (fatal)");
        }
        Err(e @ LlmError::Truncated { .. }) => {
            span.record("outcome", "truncated");
            warn!(error = %e, "{call} reply cut off");
        }
    }
}

/// Record the per-call token + cost fields on the active span. The
/// `cost_micros` figure uses the model the API actually ran
/// (`usage.model`, falling back to the configured `effective_model` when it
/// has no price)
/// against the shared digest rate table, so the span and the per-process
/// digest agree on cost. Cache fields are recorded here too (the single
/// place usage lands on the span).
fn record_usage_span(span: &tracing::Span, effective_model: &str, usage: &Usage) {
    let model = usage.model.as_deref().unwrap_or(effective_model);
    let cost = telemetry::digest::cost::cost_micros(
        telemetry::digest::cost::priced_model(usage.model.as_deref(), effective_model),
        usage.input_tokens,
        usage.output_tokens,
        usage.cache_creation_input_tokens,
        usage.cache_read_input_tokens,
    );
    span.record("input_tokens", usage.input_tokens);
    span.record("output_tokens", usage.output_tokens);
    span.record("cost_micros", cost);
    span.record("model_returned", model);
    span.record("cache_creation_input_tokens", usage.cache_creation_input_tokens);
    span.record("cache_read_input_tokens", usage.cache_read_input_tokens);
    span.record("cache_hit_ratio", usage.cache_hit_ratio());
}

/// Classify a non-2xx status into a typed `LlmError`. Shared by both
/// response paths: 401/403 → Auth (fatal); 429 → RateLimited (typed,
/// carries `retry_after`); 529 → Overloaded; 408/5xx → ServerError;
/// 400/other → BadRequest (fatal).
fn classify_status(code: u16, body_text: String, retry_after: Option<u64>) -> LlmError {
    // Cap the body before it lands in an error string that gets logged
    // (finding 7: a multi-KB error body should not flood events.log).
    let body_text = truncate_preview(&body_text);
    match code {
        401 | 403 => LlmError::Fatal {
            reason: FatalReason::Auth(body_text),
        },
        429 => LlmError::Retryable {
            reason: RetryableReason::RateLimited { retry_after },
        },
        529 => LlmError::Retryable {
            reason: RetryableReason::Overloaded,
        },
        408 | 500..=599 => LlmError::Retryable {
            reason: RetryableReason::ServerError { status: code },
        },
        400 => LlmError::Fatal {
            reason: FatalReason::BadRequest(body_text),
        },
        _ => LlmError::Fatal {
            reason: FatalReason::BadRequest(format!("HTTP {code}: {body_text}")),
        },
    }
}

/// The JSON of a good reply, or the error of its status.
fn read_body(status: reqwest::StatusCode, body: &[u8], retry_after: Option<u64>) -> Result<Value, LlmError> {
    if !status.is_success() {
        let body_text = String::from_utf8_lossy(body).to_string();
        return Err(classify_status(status.as_u16(), body_text, retry_after));
    }
    serde_json::from_slice(body).map_err(|e| LlmError::Retryable {
        reason: RetryableReason::MalformedBody {
            detail: format!("non-JSON response body: {e}"),
        },
    })
}

#[instrument(
    name = "llm.anthropic.classify_response",
    level = "debug",
    skip_all,
    fields(status = status.as_u16(), body_bytes = body.len(), expected_tool_name),
    err,
)]
fn classify_response(
    status: reqwest::StatusCode,
    body: &[u8],
    expected_tool_name: &str,
    max_tokens: u32,
    retry_after: Option<u64>,
) -> Result<(ToolCall, Usage), LlmError> {
    extract_tool_call(&read_body(status, body, retry_after)?, expected_tool_name, max_tokens)
}

#[instrument(
    name = "llm.anthropic.classify_free_response",
    level = "debug",
    skip_all,
    fields(status = status.as_u16(), body_bytes = body.len()),
    err,
)]
fn classify_free_response(
    status: reqwest::StatusCode,
    body: &[u8],
    max_tokens: u32,
    retry_after: Option<u64>,
) -> Result<(String, Usage), LlmError> {
    extract_text_block(&read_body(status, body, retry_after)?, max_tokens)
}

/// Pull the `usage` object out of a Messages-API response and stamp it
/// with the response's top-level `model` field. `serde_json`
/// deserialization defaults missing cache fields to zero (see `Usage`
/// field annotations); `model` is set manually here because the API
/// reports it at the response root, not inside `usage`. The captured
/// `model` is the model-pinning carrier (the concrete id the provider
/// actually ran, which may differ from the floating tag we requested).
fn extract_usage(response: &Value) -> Usage {
    let raw = response.get("usage");
    let mut usage = match raw {
        Some(v) => match serde_json::from_value::<Usage>(v.clone()) {
            Ok(u) => u,
            Err(e) => {
                // A present-but-unparseable usage object means we silently
                // under-count cost; surface it instead of zeroing quietly.
                warn!(error = %e, "anthropic response has a malformed `usage` object; counting zero");
                Usage::default()
            }
        },
        None => Usage::default(),
    };
    usage.model = response.get("model").and_then(Value::as_str).map(str::to_string);
    usage
}

fn content_of<'a>(response: &'a Value, usage: &Usage) -> Result<&'a [Value], LlmError> {
    let content = response.get("content").and_then(Value::as_array);
    content.map(Vec::as_slice).ok_or_else(|| LlmError::Fatal {
        reason: FatalReason::SchemaValidation {
            message: "response missing `content` array".into(),
            usage: usage.clone(),
        },
    })
}

/// The error for a reply that was cut off or refused, `None` for any other. The provider
/// billed it, so the usage rides along for the cost counters.
fn unfinished(response: &Value, usage: &Usage, max_tokens: u32) -> Option<LlmError> {
    let limit = match response.get("stop_reason").and_then(Value::as_str) {
        Some("max_tokens") => max_tokens,
        // What the conversation left of the context window.
        Some("model_context_window_exceeded") => u32::try_from(usage.output_tokens).unwrap_or(max_tokens),
        Some("refusal") => {
            return Some(LlmError::Fatal {
                reason: FatalReason::Refused {
                    message: "the model refused to answer (stop reason `refusal`)".into(),
                    usage: usage.clone(),
                },
            });
        }
        _ => return None,
    };
    let blocks = response.get("content").and_then(Value::as_array);
    let text = blocks
        .into_iter()
        .flatten()
        .find(|block| block.get("type").and_then(Value::as_str) == Some("text"))
        .and_then(|block| block.get("text").and_then(Value::as_str))
        .unwrap_or_default();
    Some(LlmError::Truncated {
        text: text.to_string(),
        limit,
        usage: usage.clone(),
    })
}

/// Extract the first `{"type": "text"}` content block from a
/// Messages-API response. Thinking blocks (`{"type": "thinking"}`)
/// are skipped at debug level; they appear when the model's
/// extended-thinking mode is enabled upstream and we do not surface
/// that content to the Implementer.
fn extract_text_block(response: &Value, max_tokens: u32) -> Result<(String, Usage), LlmError> {
    let usage = extract_usage(response);
    if let Some(error) = unfinished(response, &usage, max_tokens) {
        return Err(error);
    }

    let content = content_of(response, &usage)?;

    for block in content {
        let kind = block.get("type").and_then(Value::as_str);
        match kind {
            Some("text") => {
                let text = block
                    .get("text")
                    .and_then(Value::as_str)
                    .ok_or_else(|| LlmError::Fatal {
                        reason: FatalReason::SchemaValidation {
                            message: "text block missing `text` field".into(),
                            usage: usage.clone(),
                        },
                    })?;
                return Ok((text.to_string(), usage));
            }
            Some("thinking") => {
                debug!("llm.anthropic.free: thinking block discarded");
                continue;
            }
            _ => continue,
        }
    }

    Err(LlmError::Fatal {
        reason: FatalReason::SchemaValidation {
            message: "no text content block in response".into(),
            usage: usage.clone(),
        },
    })
}

/// The call counts only when the stop reason is `tool_use`: with any other one, its input can be
/// cut off or have another form. Several calls of the tool with the same input are one. With
/// different ones, nobody knows which of them the model means.
fn extract_tool_call(
    response: &Value,
    expected_tool_name: &str,
    max_tokens: u32,
) -> Result<(ToolCall, Usage), LlmError> {
    let usage = extract_usage(response);
    if let Some(error) = unfinished(response, &usage, max_tokens) {
        return Err(error);
    }

    let stop_reason = response["stop_reason"].as_str().unwrap_or("none");
    if stop_reason != "tool_use" {
        return Err(LlmError::Fatal {
            reason: FatalReason::SchemaValidation {
                message: format!(
                    "the reply did not end with a call of the tool `{expected_tool_name}` (stop reason `{stop_reason}`)"
                ),
                usage,
            },
        });
    }

    let content = content_of(response, &usage)?;

    let mut found: Option<&Value> = None;
    for block in content {
        let kind = block.get("type").and_then(Value::as_str);
        if kind != Some("tool_use") {
            continue;
        }
        let name = block
            .get("name")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string();
        if name != expected_tool_name {
            continue;
        }
        let input = block.get("input").ok_or_else(|| LlmError::Fatal {
            reason: FatalReason::SchemaValidation {
                message: "tool_use block missing `input` field".into(),
                usage: usage.clone(),
            },
        })?;
        if !input.is_object() && !input.is_array() {
            return Err(LlmError::Fatal {
                reason: FatalReason::SchemaValidation {
                    message: "tool_use input unparseable: expected object or array".into(),
                    usage: usage.clone(),
                },
            });
        }
        if found.is_some_and(|first| first != input) {
            return Err(LlmError::Fatal {
                reason: FatalReason::SchemaValidation {
                    message: format!("the reply calls `{expected_tool_name}` more than once, with different input"),
                    usage: usage.clone(),
                },
            });
        }
        found = Some(input);
    }

    let Some(input) = found else {
        return Err(LlmError::Fatal {
            reason: FatalReason::SchemaValidation {
                message: "no tool-use content block".into(),
                usage: usage.clone(),
            },
        });
    };
    let call = ToolCall {
        tool_name: expected_tool_name.to_string(),
        input: input.clone(),
    };
    Ok((call, usage))
}

#[cfg(test)]
mod tests;
