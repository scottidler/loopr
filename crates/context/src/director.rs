//! The prompt of the Director: its orders, the history that fits, and the state.

use llm::Message;
use serde::Serialize;
use tracing::{instrument, warn};

use crate::history::{estimate_message_tokens, trim_history};
use crate::implementer::{CHARS_PER_TOKEN, InlineContextBuilder};
use crate::{AssembledContext, Block, BundleLine, ContextError, DirectorState, WorkLine};

mod blocked;
mod direction;
mod requests;

pub use blocked::changed_files;
pub use direction::{DirectionRequest, EarlierAudit, GivenUpRepair, LastBundle, RepairHistory};
pub use requests::{AskedFile, FilesRequest, file_request, who};

#[derive(Serialize)]
struct WorkLineCtx<'a> {
    id: &'a str,
    title: &'a str,
    status: &'a str,
    attempt_count: u32,
}

#[derive(Serialize)]
struct BundleLineCtx<'a> {
    id: &'a str,
    work_id: &'a str,
    status: &'a str,
    evidence: &'a str,
}

#[derive(Serialize)]
struct DirectorUserCtx<'a> {
    plan_id: &'a str,
    mode: &'a str,
    works: Vec<WorkLineCtx<'a>>,
    bundles: Vec<BundleLineCtx<'a>>,
    /// One section per Blocked Work.
    blocked: Vec<Block>,
    /// All that wait, with the omitted ones.
    note_count: usize,
    operator_notes: Vec<Block>,
    omitted_notes: usize,
    shown_notes: usize,
    /// Operator-tunable retry budget (`max_work_attempts`). Rendered into
    /// the user message so the prompt's retry guidance tracks config
    /// instead of a hardcoded "3" baked into the cache-stable system
    /// prompt.
    max_work_attempts: u32,
}

impl InlineContextBuilder {
    #[instrument(
        name = "context.build_for_director",
        level = "debug",
        skip_all,
        fields(
            role = "director",
            plan_id = %state.plan_id,
            history_len = history.len(),
            token_budget = token_budget,
            system_chars = tracing::field::Empty,
            token_estimate = tracing::field::Empty,
        ),
        err,
    )]
    pub(crate) fn director_impl(
        &self,
        state: &DirectorState,
        history: &[Message],
        token_budget: usize,
    ) -> Result<AssembledContext, ContextError> {
        let system_prompt = self
            .loader
            .render("agents/director/orders.pmt", &serde_json::json!({}))?;

        let user_ctx = DirectorUserCtx {
            plan_id: &state.plan_id,
            mode: if state.mode.is_empty() { "Normal" } else { &state.mode },
            works: state
                .works
                .iter()
                .map(|w: &WorkLine| WorkLineCtx {
                    id: &w.id,
                    title: &w.title,
                    status: &w.status,
                    attempt_count: w.attempt_count,
                })
                .collect(),
            bundles: state
                .bundles
                .iter()
                .map(|b: &BundleLine| BundleLineCtx {
                    id: &b.id,
                    work_id: &b.work_id,
                    status: &b.status,
                    evidence: &b.evidence,
                })
                .collect(),
            blocked: state
                .blocked
                .iter()
                .map(|work| Block::trusted(blocked::section(work, state.max_failure_chars)))
                .collect(),
            note_count: state.operator_notes.len() + state.omitted_notes,
            omitted_notes: state.omitted_notes,
            shown_notes: state.operator_notes.len(),
            operator_notes: state.operator_notes.iter().map(|note| Block::hanging(note)).collect(),
            max_work_attempts: state.max_work_attempts,
        };
        let state_message = self.loader.render("agents/director/state.pmt", &user_ctx)?;
        let state_msg = Message::user(state_message);

        // Compute budget remaining after system prompt and state message.
        let system_tokens = system_prompt.len() / CHARS_PER_TOKEN;
        let state_tokens = estimate_message_tokens(&state_msg);
        let history_budget = token_budget.saturating_sub(system_tokens + state_tokens);

        let mut trimmed = trim_history(history, history_budget);
        if trimmed.is_empty() && !history.is_empty() {
            warn!(
                history_len = history.len(),
                budget = token_budget,
                "build_for_director: history trimmed to empty; proceeding with state-only context"
            );
        }
        trimmed.push(state_msg);

        let token_estimate = system_tokens + trimmed.iter().map(estimate_message_tokens).sum::<usize>();
        // Post-assembly budget check (bullet 11): history trimming above
        // only bounds the history turns. If the system prompt + state
        // message ALONE exceed the budget (e.g. a Plan with many
        // works/bundles or large operator notes), the assembled context
        // overshoots and nothing warned. Warn so an operator sees the
        // over-budget assembly rather than discovering it via a provider
        // error.
        if token_estimate > token_budget {
            warn!(
                token_estimate,
                token_budget,
                system_tokens,
                "build_for_director: assembled context exceeds token_budget (system + state message alone over budget)"
            );
        }
        let span = tracing::Span::current();
        span.record("system_chars", system_prompt.len());
        span.record("token_estimate", token_estimate);
        Ok(AssembledContext {
            system_prompt,
            messages: trimmed,
            token_estimate,
        })
    }
}

#[cfg(test)]
mod tests;
