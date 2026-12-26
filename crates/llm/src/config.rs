//! `LlmConfig`: deserialized from `.loopr/config.yml` by `loopr` and
//! passed to `AnthropicClient::new`.
//!
//! The API key is NOT a field here: the config records only the NAME
//! of the env var holding it (`api-key-env`). The daemon resolves the
//! name to a value and hands the string to `AnthropicClient::new`,
//! which installs it as a sensitive `HeaderValue` and drops the
//! `String`. See `anthropic.rs` and the design doc's Security section
//! for the end-to-end contract.

use serde::{Deserialize, Serialize};

/// Configuration for the LLM backend. Loaded from `.loopr/config.yml`
/// under a `llm:` key. Keys on disk are kebab-case; `serde` renames to
/// snake_case for the Rust field names.
#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(rename_all = "kebab-case", deny_unknown_fields, default)]
pub struct LlmConfig {
    /// Literal Anthropic model ID. Stage 7+ will promote this to a
    /// tier name or literal via a small resolver.
    pub model: String,

    /// Longest reply, in output tokens, for every role: 1 to
    /// `MAX_REPLY_TOKENS`, see `validate`. The request timeout follows from it.
    pub max_tokens: u32,

    /// Sampling temperature in [0, 1]. `None` means "do not send the
    /// parameter," which is required for models that have deprecated
    /// it (e.g., Opus 4.7) and acceptable for any model where the
    /// caller is fine with the API default.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub temperature: Option<f32>,

    /// Name of the env var holding the API key. NEVER the literal key.
    pub api_key_env: String,

    /// Base URL of the Anthropic-compatible Messages API. Defaults
    /// to the hosted endpoint. Overridable to support local mocks
    /// (testing), corporate proxies, or Anthropic-compatible
    /// gateways (e.g. AWS Bedrock fronted by a shim). The value is
    /// concatenated with `/v1/messages` at call time; must not end
    /// with a slash.
    pub api_base_url: String,
}

/// Highest `max-tokens`. Replies are not streamed, and such a call has to stay
/// under 10 minutes. Anthropic's Python SDK expects 128,000 output tokens per
/// hour, so this is what fits into 10 minutes.
pub const MAX_REPLY_TOKENS: u32 = 21_333;

impl LlmConfig {
    /// `Err` holds a sentence that names the key and the reason.
    pub fn validate(&self) -> Result<(), String> {
        let got = self.max_tokens;
        if got == 0 {
            return Err(format!(
                "llm.max-tokens is 0, and a reply needs at least 1 output token; set it to 1 to {MAX_REPLY_TOKENS}"
            ));
        }
        if got > MAX_REPLY_TOKENS {
            return Err(format!(
                "llm.max-tokens is {got}, and may be at most {MAX_REPLY_TOKENS}: loopr does not stream replies, \
                 and a call that is not streamed must stay under 10 minutes"
            ));
        }
        Ok(())
    }
}

impl Default for LlmConfig {
    fn default() -> Self {
        Self {
            model: "claude-sonnet-4-6".into(),
            max_tokens: 20_000,
            temperature: None,
            api_key_env: "ANTHROPIC_API_KEY".into(),
            api_base_url: "https://api.anthropic.com".into(),
        }
    }
}

#[cfg(test)]
mod tests;
