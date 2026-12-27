//! Prompt assembly for `decompose`. Renders the on-disk
//! `decompose/work/{rules,plan}.pmt` templates via
//! `context::PromptLoader`.
//!
//! The loader honors the three-layer override chain
//! (`<target>/.loopr/prompts/` -> `~/.config/loopr/prompts/` -> baked
//! into the binary) so a user can edit the decomposer's prompts
//! without rebuilding loopr. The retry-path branching (whether to
//! interpolate a previous attempt) lives here in Rust; the
//! template is responsible only for the final layout.

use serde::Serialize;

use context::{Block, PromptLoader};

use crate::error::DecomposerError;

/// Cap on the error text embedded in the retry prompt. Beyond this
/// the prompt interpolates a truncated slice plus the original byte
/// length so the model knows truncation happened.
///
/// Rationale: `LlmError::Fatal(Auth)`'s body can be several KiB of
/// HTML from an auth-gateway; combined with a typical system prompt
/// (~3 KiB) and workspace tree (up to ~15 KiB at MAX_ENTRIES), an
/// unbounded error body can overrun Anthropic's context window.
/// 2 KiB of error text is plenty for the model to understand *what*
/// went wrong; more is noise.
pub(crate) const RETRY_ERROR_MAX_BYTES: usize = 2048;

#[derive(Serialize)]
struct DecomposeSystemCtx {
    tree: Block,
}

#[derive(Serialize)]
struct DecomposeUserCtx {
    /// The operator's plan, with its sections.
    goal: Block,
    prev_error: Option<Block>,
    prev_reply: Option<String>,
}

/// What went wrong with the attempt before this one.
pub(crate) struct FailedAttempt {
    pub error: String,
    /// The input of its tool call. `None` when the call itself failed.
    pub reply: Option<serde_json::Value>,
}

#[tracing::instrument(level = "debug", skip_all, fields(tree_chars = tree.len()))]
pub(crate) fn assemble_system(loader: &PromptLoader, tree: &str) -> Result<String, DecomposerError> {
    let ctx = DecomposeSystemCtx {
        tree: Block::indented(tree),
    };
    let rendered = loader.render("decompose/work/rules.pmt", &ctx)?;
    tracing::debug!(
        tree_chars = tree.len(),
        rendered_chars = rendered.len(),
        "decomposer: assemble_system ok"
    );
    Ok(rendered)
}

/// Assemble the user message. On first attempt, `failed` is `None`. On
/// retry, the last reply and its error are interpolated under
/// `## Previous Attempt Failed`. The error is capped at
/// `RETRY_ERROR_MAX_BYTES` with a truncation suffix. The reply is whole, so
/// that the model can repair it instead of starting over; the output limit
/// of the call bounds it.
#[tracing::instrument(level = "debug", skip_all, fields(goal_len = goal.len(), retry = failed.is_some()))]
pub(crate) fn assemble_user(
    loader: &PromptLoader,
    goal: &str,
    failed: Option<&FailedAttempt>,
) -> Result<String, DecomposerError> {
    let retry = failed.is_some();
    let ctx = DecomposeUserCtx {
        goal: Block::trusted(goal),
        prev_error: failed.map(|f| Block::indented(&truncate_retry_error(&f.error))),
        prev_reply: failed.and_then(|f| f.reply.as_ref()).map(ToString::to_string),
    };
    let rendered = loader.render("decompose/work/plan.pmt", &ctx)?;
    tracing::debug!(
        goal_len = goal.len(),
        retry,
        rendered_chars = rendered.len(),
        "decomposer: assemble_user ok"
    );
    Ok(rendered)
}

/// Cap `err` at `RETRY_ERROR_MAX_BYTES`, preserving UTF-8 char
/// boundaries, appending `… [error truncated from N bytes]` when
/// truncation actually happens. The exact suffix wording is asserted
/// on by the Phase 6 truncation test — don't change it without
/// updating the test.
fn truncate_retry_error(err: &str) -> String {
    if err.len() <= RETRY_ERROR_MAX_BYTES {
        return err.to_string();
    }
    let original = err.len();
    let mut cut = RETRY_ERROR_MAX_BYTES;
    while !err.is_char_boundary(cut) && cut > 0 {
        cut -= 1;
    }
    format!("{}… [error truncated from {} bytes]", &err[..cut], original)
}

#[cfg(test)]
mod tests;
