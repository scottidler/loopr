//! The `LlmClient` trait: a call with one tool, a call for plain text,
//! and one call of a conversation with tools. Each returns the whole reply.
//!
//! Generics rather than `dyn` (scope memo U+4). `#[trait_variant::make(Send)]`
//! generates the explicit `+ Send` bound on returned futures (tokio-spawned
//! tasks need it) from a clean `async fn` source.

use crate::error::{FatalReason, LlmError};
use crate::message::{Message, Turn};
use crate::tool::{ToolCall, ToolSchema};
use crate::usage::Usage;

/// Swappable LLM backend. Implementations MUST be cancel-safe at the
/// boundary: callers may drop the returned future without leaking
/// state.
///
/// Phase 4 of the Tier-1 cleanup widened both methods to return
/// `Usage` alongside the existing payload so the daemon's per-process
/// digest can record cache-hit ratios without re-instrumenting every
/// call site. Callers that don't care about token counts destructure
/// with `let (payload, _usage) = ...`.
#[trait_variant::make(Send)]
pub trait LlmClient {
    /// Ask for one call of `tool`, and return it with the response's
    /// `Usage`. The backend offers the tool and asks for the call at the
    /// end of `user`, because the API refuses to force it. A reply without
    /// the call is `FatalReason::SchemaValidation`.
    ///
    /// `system` and `user` are fully-assembled prompt strings. They do not
    /// have to say that the tool has to be called.
    ///
    /// `model` overrides the configured default when `Some`. `None`
    /// uses the client's configured model (the common case). Callers
    /// that need a specific model tier (e.g. Director using Opus) pass
    /// `Some("claude-opus-4-7")`; all other callers pass `None`.
    async fn complete_with_tool(
        &self,
        system: &str,
        user: &str,
        tool: ToolSchema,
        model: Option<&str>,
    ) -> Result<(ToolCall, Usage), LlmError>;

    /// Send a free-form multi-turn completion. No `tool_choice`, no
    /// `tools`: the model replies with plain text (possibly JSON, at
    /// the caller's request inside the prompt). Used by the
    /// Reviewer, by the Director, for the summary of an Implementer's
    /// conversation, and (later) by the Researcher.
    ///
    /// Contract: the last message in `messages` MUST have
    /// `role = User` (Anthropic's Messages API requires the turn list
    /// to end with user). The returned `String` is the first
    /// `{"type": "text"}` content block from the response; thinking
    /// blocks are discarded by the backend. The returned `Usage`
    /// carries the same per-call counts as `complete_with_tool`.
    ///
    /// For a conversation with tool requests and results use
    /// [`converse`](LlmClient::converse): the API wants the tools described in
    /// the same request.
    ///
    /// `model` overrides the configured default when `Some`. `None`
    /// uses the client's configured model (the common case).
    async fn complete_free(
        &self,
        system: &str,
        messages: &[Message],
        model: Option<&str>,
    ) -> Result<(String, Usage), LlmError>;

    /// One call of a conversation with tools. The model may ask for any of
    /// `tools`, for several at once, or for none.
    ///
    /// A reply that was cut off is not an error here, unlike in the other two
    /// calls: the caller has to see the blocks that are complete.
    ///
    /// The default refuses the call, so a test fake for a role without tools
    /// does not need it.
    async fn converse(
        &self,
        _system: &str,
        _messages: &[Message],
        _tools: &[ToolSchema],
        _model: Option<&str>,
    ) -> Result<(Turn, Usage), LlmError> {
        // `trait_variant` makes this a plain `fn` that returns a future, and
        // leaves the body as it is.
        async {
            Err(LlmError::Fatal {
                reason: FatalReason::NotSupported("converse"),
            })
        }
    }

    /// The client's configured default model ID (the value used when a
    /// call passes `model: None`). Surfaced so callers that record the
    /// model in side channels - e.g. the implementer's `Loopr-Model`
    /// commit trailer - don't have to thread the config string
    /// separately. Returns the literal configured ID, not the
    /// per-response model the provider echoes back (that is the Phase 6
    /// model-pinning detector's concern).
    ///
    /// Defaults to `"unknown-model"` for the benefit of test fakes that
    /// model no particular ID. Every production backend
    /// (`AnthropicClient`, `MeteredLlmClient`, the `Arc<L>` forward)
    /// overrides this; the default is never reached on a real call path.
    fn model(&self) -> &str {
        "unknown-model"
    }
}

/// Forwarding impl for `Arc<L>` so daemon code can build
/// `agents::Deps { llm: Arc::clone(&ctx.llm), .. }` without
/// unwrapping or cloning the underlying client.
impl<L: LlmClient + Send + Sync + ?Sized> LlmClient for std::sync::Arc<L> {
    async fn complete_with_tool(
        &self,
        system: &str,
        user: &str,
        tool: ToolSchema,
        model: Option<&str>,
    ) -> Result<(ToolCall, Usage), LlmError> {
        (**self).complete_with_tool(system, user, tool, model).await
    }

    async fn complete_free(
        &self,
        system: &str,
        messages: &[Message],
        model: Option<&str>,
    ) -> Result<(String, Usage), LlmError> {
        (**self).complete_free(system, messages, model).await
    }

    async fn converse(
        &self,
        system: &str,
        messages: &[Message],
        tools: &[ToolSchema],
        model: Option<&str>,
    ) -> Result<(Turn, Usage), LlmError> {
        (**self).converse(system, messages, tools, model).await
    }

    fn model(&self) -> &str {
        (**self).model()
    }
}
