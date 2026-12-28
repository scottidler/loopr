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

use crate::tier::ModelTiers;

/// Configuration for the LLM backend. Loaded from `.loopr/config.yml`
/// under a `llm:` key. Keys on disk are kebab-case; `serde` renames to
/// snake_case for the Rust field names.
#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(rename_all = "kebab-case", deny_unknown_fields, default)]
pub struct LlmConfig {
    /// A tier of the `models:` block or a model id in a config file.
    /// `loopr` resolves it at load. The default is the id of the `primary` tier.
    pub model: String,

    /// Longest reply, in output tokens, for every role: 1 to
    /// `MAX_REPLY_TOKENS`, see `validate`. The time limits of a call follow from it.
    pub max_tokens: u32,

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

/// Highest `max-tokens`: the longest reply that every model with a price can
/// write. Haiku 4.5 has the lowest limit, the others allow 128,000.
pub const MAX_REPLY_TOKENS: u32 = 64_000;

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
                "llm.max-tokens is {got}, and may be at most {MAX_REPLY_TOKENS}: Haiku 4.5 cannot write a longer \
                 reply"
            ));
        }
        Ok(())
    }
}

impl Default for LlmConfig {
    fn default() -> Self {
        Self {
            model: ModelTiers::default().primary,
            max_tokens: 20_000,
            api_key_env: "ANTHROPIC_API_KEY".into(),
            api_base_url: "https://api.anthropic.com".into(),
        }
    }
}

#[cfg(test)]
mod tests;
