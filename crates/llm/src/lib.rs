//! Network boundary for LLM API calls. Agnostic of prompt content,
//! tool schemas, and context assembly: prompt assembly lives in
//! `agents`; this crate is the API-bounds layer only.
//!
//! One trait, `LlmClient`, and one backend, Anthropic's Messages API. Its
//! replies are streamed and put together before a caller sees them.

mod anthropic;
mod call;
mod client;
mod config;
mod error;
mod message;
mod metered;
mod stage;
mod strict;
mod tier;
mod tool;
mod usage;

#[cfg(feature = "stub")]
mod stub;

pub use anthropic::AnthropicClient;
pub use call::{CallContext, TracedConversation};
pub use client::LlmClient;
pub use config::{LlmConfig, MAX_REPLY_TOKENS};
pub use error::{FatalReason, LlmError, RetryableReason};
pub use message::{Message, MessageContent, MessageRole, StopReason, Turn};
pub use metered::{CostSink, MeteredLlmClient};
pub use stage::{PanicPayload, STAGE_KIND, StageRun, catch_panic, panic_message};
pub use strict::strict_faults;
pub use tier::ModelTiers;
pub use tool::{ToolCall, ToolSchema};
pub use usage::Usage;

#[cfg(feature = "stub")]
pub use stub::{ScriptedLlm, asks};
