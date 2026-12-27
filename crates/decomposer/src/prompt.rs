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
use crate::frame::{Frame, PhaseToFill};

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

/// The same for a planning doc, where one reply can have faults in each of many phases.
pub(crate) const DOC_RETRY_ERROR_MAX_BYTES: usize = 8192;

#[derive(Serialize)]
struct DecomposeSystemCtx {
    tree: Block,
}

#[derive(Serialize)]
struct DocSystemCtx {
    tree: Block,
    /// Whether a goal that asks for no work can be background.
    final_audit: bool,
}

#[derive(Serialize)]
struct DecomposeUserCtx {
    /// The operator's plan, with its sections.
    goal: Block,
    prev_error: Option<Block>,
    prev_reply: Option<String>,
}

#[derive(Serialize)]
struct DocUserCtx {
    doc: Block,
    phases: Vec<PhaseToFill>,
    /// The numbers of the items to assign, in the notation of the reply. Empty for a
    /// doc without any.
    open: String,
    brief_max_words: usize,
    prev_error: Option<Block>,
    prev_reply: Option<String>,
    /// What is left to repair in the last reply that could be read.
    faults: Option<Block>,
    /// What that reply says about it.
    kept: Option<Block>,
    briefs: Option<String>,
    paths: Option<String>,
}

#[derive(Serialize)]
struct OwnersSystemCtx {
    doc: Block,
    /// Whether a goal can have no owner.
    final_audit: bool,
}

/// A goal or a non-goal that needs its owners.
#[derive(Serialize)]
pub(crate) struct NamedGoal {
    pub number: usize,
    /// "Non-Goals", or "Non-Goals > Never build these:".
    pub place: String,
    pub text: String,
}

#[derive(Serialize)]
struct OwnersUserCtx<'a> {
    goals: &'a [NamedGoal],
    prev_error: Option<Block>,
}

/// What went wrong with the attempt before this one.
pub(crate) struct FailedAttempt {
    pub error: String,
    /// The input of its tool call. `None` when the call itself failed.
    pub reply: Option<serde_json::Value>,
}

/// What the next call is about.
pub(crate) enum Retry {
    /// A whole new reply.
    Again(FailedAttempt),
    /// Only what is missing or wrong in the reply about the phases of a doc. `kept` is what
    /// that one says about it, and `error` why the last call brought nothing.
    Repair {
        faults: String,
        kept: String,
        /// The numbers of the items to assign again, and no others: the model answers for each
        /// one that it is shown.
        items: String,
        /// The headings of the phases whose brief is asked for, and of those with paths.
        briefs: String,
        paths: String,
        error: Option<String>,
    },
}

#[tracing::instrument(level = "debug", skip_all, fields(tree_chars = tree.len()))]
pub(crate) fn assemble_system(loader: &PromptLoader, tree: &str) -> Result<String, DecomposerError> {
    let ctx = DecomposeSystemCtx {
        tree: Block::indented(tree),
    };
    render_system(loader, "decompose/work/rules.pmt", &ctx)
}

/// The rules for a planning doc.
pub(crate) fn assemble_doc_system(
    loader: &PromptLoader,
    tree: &str,
    final_audit: bool,
) -> Result<String, DecomposerError> {
    let ctx = DocSystemCtx {
        tree: Block::indented(tree),
        final_audit,
    };
    render_system(loader, "decompose/doc/rules.pmt", &ctx)
}

/// The rules for who owns a goal, and `doc`, with numbers in front of the goals and the
/// items of the phases. It is the same for each call of a split, so the cache has it.
pub(crate) fn assemble_owners_system(
    loader: &PromptLoader,
    doc: &str,
    final_audit: bool,
) -> Result<String, DecomposerError> {
    let ctx = OwnersSystemCtx {
        doc: Block::trusted(doc),
        final_audit,
    };
    render_system(loader, "decompose/doc/owners.pmt", &ctx)
}

/// The user message about the owners of the goals. `error` is about the last reply.
#[tracing::instrument(level = "debug", skip_all, fields(goal_count = goals.len(), retry = error.is_some()))]
pub(crate) fn assemble_owners_user(
    loader: &PromptLoader,
    goals: &[NamedGoal],
    error: Option<&str>,
) -> Result<String, DecomposerError> {
    let ctx = OwnersUserCtx {
        goals,
        prev_error: error.map(|error| Block::indented(&truncate_retry_error(error, DOC_RETRY_ERROR_MAX_BYTES))),
    };
    let rendered = loader.render("decompose/doc/goals.pmt", &ctx)?;
    tracing::debug!(rendered_chars = rendered.len(), "decomposer: assemble_owners_user ok");
    Ok(rendered)
}

fn render_system(loader: &PromptLoader, template: &str, ctx: &impl Serialize) -> Result<String, DecomposerError> {
    let rendered = loader.render(template, ctx)?;
    tracing::debug!(rendered_chars = rendered.len(), "decomposer: assemble_system ok");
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
        prev_error: failed.map(|f| Block::indented(&truncate_retry_error(&f.error, RETRY_ERROR_MAX_BYTES))),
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

/// The user message for a planning doc: its phases, the numbers to assign, and `doc`,
/// the text with those numbers in it.
#[tracing::instrument(level = "debug", skip_all, fields(doc_len = doc.len(), retry = retry.is_some()))]
pub(crate) fn assemble_doc_user(
    loader: &PromptLoader,
    doc: &str,
    frame: &Frame,
    retry: Option<&Retry>,
) -> Result<String, DecomposerError> {
    let (error, reply) = match retry {
        None => (None, None),
        Some(Retry::Again(failed)) => (Some(&failed.error), failed.reply.as_ref()),
        Some(Retry::Repair { error, .. }) => (error.as_ref(), None),
    };
    let [faults, kept, briefs, paths] = match retry {
        Some(Retry::Repair {
            faults,
            kept,
            briefs,
            paths,
            ..
        }) => [faults, kept, briefs, paths].map(Some),
        _ => [None; 4],
    };
    let shown = |text: &String| Block::indented(&truncate_retry_error(text, DOC_RETRY_ERROR_MAX_BYTES));
    let open = match retry {
        Some(Retry::Repair { items, .. }) => items.clone(),
        _ => frame.open_numbers(),
    };
    let ctx = DocUserCtx {
        doc: Block::trusted(doc),
        phases: frame.phases_to_fill(),
        open,
        brief_max_words: frame.brief_max_words(),
        prev_error: error.map(shown),
        prev_reply: reply.map(ToString::to_string),
        faults: faults.map(shown),
        kept: kept.filter(|kept| !kept.is_empty()).map(|kept| Block::indented(kept)),
        briefs: briefs.cloned(),
        paths: paths.cloned(),
    };
    let rendered = loader.render("decompose/doc/plan.pmt", &ctx)?;
    tracing::debug!(rendered_chars = rendered.len(), "decomposer: assemble_doc_user ok");
    Ok(rendered)
}

/// Cap `err` at `max_bytes`, preserving UTF-8 char
/// boundaries, appending `… [error truncated from N bytes]` when
/// truncation actually happens. The exact suffix wording is asserted
/// on by the Phase 6 truncation test — don't change it without
/// updating the test.
pub(crate) fn truncate_retry_error(err: &str, max_bytes: usize) -> String {
    if err.len() <= max_bytes {
        return err.to_string();
    }
    let original = err.len();
    let mut cut = max_bytes;
    while !err.is_char_boundary(cut) && cut > 0 {
        cut -= 1;
    }
    format!("{}… [error truncated from {} bytes]", &err[..cut], original)
}

#[cfg(test)]
mod tests;
