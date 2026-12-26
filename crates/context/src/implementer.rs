//! `InlineContextBuilder`: the `ContextBuilder` impl backed by the
//! disk-resident `.pmt` tree via `PromptLoader`.
//!
//! "Inline" once meant inline string literals; it now means stateless,
//! deterministic, thread-safe rendering on top of the loader (the
//! prompt source moved from Rust strings to `crates/context/prompts/`
//! `.pmt` files). Per the v5 "no coexistence migrations" rule,
//! callers don't choose between inline-string and file-loaded modes —
//! the latter is the only mode.

pub(crate) mod history;

use std::path::Path;
use std::sync::Arc;

use serde::Serialize;
use tracing::instrument;

use domain::{Bundle, Work};
use tools::ToolSchema;

use llm::Message;
use tracing::{info, warn};

use self::history::{LeftOut, ShownTurn};
use crate::history::{estimate_message_tokens, trim_history};
use crate::loader::PromptLoader;
use crate::reviewer::build_reviewer_user_ctx;
use crate::{
    AssembledContext, BundleLine, CARRIED_PATHS_CAP, ContextBuilder, ContextError, DirectorState, HistoryLimits,
    PriorWork, PriorWorkSource, PriorWorkState, ResearchQuery, StateSummary, TurnRecord, WorkLine,
};

/// Rough tokens-per-char estimate (English text averages ~4 chars
/// per token; we use 4 as the divisor for a generous-side estimate
/// that errs toward undercounting).
pub(crate) const CHARS_PER_TOKEN: usize = 4;

/// `ContextBuilder` impl that renders prompts via `PromptLoader`.
/// Construct with `new()` (baked-only loader, used by tests) or
/// `with_loader(loader)` (production: pass a layer-aware loader from
/// the binary's `PromptLoader::for_target(target)` call).
#[derive(Debug, Clone)]
pub struct InlineContextBuilder {
    loader: Arc<PromptLoader>,
}

impl Default for InlineContextBuilder {
    fn default() -> Self {
        Self::new()
    }
}

impl InlineContextBuilder {
    /// Construct with a baked-only loader. The baked layer is always
    /// available, so this cannot fail in practice; an `expect` here
    /// catches the (programmer-error) case of a malformed baked
    /// `.pmt` file slipping through CI.
    pub fn new() -> Self {
        let loader = PromptLoader::new(None, None).expect("baked .pmt tree must compile");
        Self {
            loader: Arc::new(loader),
        }
    }

    /// Construct with a caller-supplied loader. Production code uses
    /// this with the result of `PromptLoader::for_target(target)` so
    /// the project and user override layers participate.
    pub fn with_loader(loader: Arc<PromptLoader>) -> Self {
        Self { loader }
    }
}

#[derive(Serialize)]
struct ToolCtx<'a> {
    name: &'a str,
    description: &'a str,
}

#[derive(Serialize)]
struct ImplementerSystemCtx<'a> {
    tools: Vec<ToolCtx<'a>>,
}

#[derive(Serialize)]
struct AcCtx<'a> {
    n: u32,
    text: &'a str,
}

#[derive(Serialize)]
struct PriorWorkCtx<'a> {
    /// Reads after "The changes of".
    source: String,
    /// Empty when nothing was carried.
    carried_paths: Vec<String>,
    omitted_paths: usize,
    already_on_base: bool,
    not_carried_reason: Option<&'a str>,
}

impl<'a> From<&'a PriorWork> for PriorWorkCtx<'a> {
    fn from(prior: &'a PriorWork) -> Self {
        let (paths, not_carried_reason): (&[String], _) = match &prior.state {
            PriorWorkState::Carried { paths } => (paths, None),
            PriorWorkState::AlreadyOnBase => (&[], None),
            PriorWorkState::NotCarried { reason } => (&[], Some(reason.as_str())),
        };
        Self {
            source: match &prior.source {
                PriorWorkSource::Bundle(id) => format!("Bundle {id}"),
                PriorWorkSource::LastAttempt(_) => {
                    "the last attempt, which ended before it proposed anything,".to_string()
                }
                PriorWorkSource::EarlierAttempt(_) => {
                    "an earlier attempt, which ended before it proposed anything,".to_string()
                }
            },
            // Escaped: a line break in a file name must not start a prompt line.
            carried_paths: paths
                .iter()
                .take(CARRIED_PATHS_CAP)
                .map(|p| p.escape_debug().to_string())
                .collect(),
            omitted_paths: paths.len().saturating_sub(CARRIED_PATHS_CAP),
            already_on_base: prior.state == PriorWorkState::AlreadyOnBase,
            not_carried_reason,
        }
    }
}

#[derive(Serialize)]
struct ImplementerUserCtx<'a> {
    work_id: String,
    work_title: &'a str,
    worktree_path: String,
    iteration: u32,
    /// `work.brief`, already fenced: it holds headings and code fences that
    /// would otherwise read as prompt sections.
    brief: Option<String>,
    acceptance_criteria: Vec<AcCtx<'a>>,
    rejected_bundle_reason: Option<&'a str>,
    prior_work: Option<PriorWorkCtx<'a>>,
    /// Oldest first; the outputs are already fenced.
    prior_iterations: Vec<ShownTurn>,
    /// Results whose output is not in `prior_iterations`, newest first.
    left_out_results: Vec<LeftOut>,
    unlisted_results: usize,
    /// Per-Work allowed-files scope (`work.files`). Rendered as an "Allowed
    /// Files" section so the agent can actually SEE the scope it is told to
    /// respect (Phase-5 finding 10: previously the scope existed on the
    /// record but was never rendered into any prompt). Empty = no restriction.
    files: &'a [String],
}

impl ContextBuilder for InlineContextBuilder {
    #[instrument(
        name = "context.build_for_implementer",
        level = "debug",
        skip_all,
        fields(
            role = "implementer",
            work_id = %work.id,
            iteration = iteration,
            history_len = history.len(),
            tool_count = tool_schemas.len(),
            results_whole = tracing::field::Empty,
            results_cut = tracing::field::Empty,
            results_left_out = tracing::field::Empty,
            history_chars = tracing::field::Empty,
            system_chars = tracing::field::Empty,
            user_chars = tracing::field::Empty,
            token_estimate = tracing::field::Empty,
        ),
        err,
    )]
    fn build_for_implementer(
        &self,
        work: &Work,
        worktree_path: &Path,
        tool_schemas: &[ToolSchema],
        history: &[TurnRecord],
        limits: HistoryLimits,
        state: &StateSummary,
        iteration: u32,
    ) -> Result<AssembledContext, ContextError> {
        let system_ctx = ImplementerSystemCtx {
            tools: tool_schemas
                .iter()
                .map(|s| ToolCtx {
                    name: s.name,
                    description: s.description,
                })
                .collect(),
        };
        let system_prompt = self.loader.render("agents/implementer/system.pmt", &system_ctx)?;

        let acceptance_criteria: Vec<AcCtx> = work
            .acceptance_criteria
            .iter()
            .map(|c| AcCtx {
                n: c.id,
                text: c.text.as_str(),
            })
            .collect();
        let shown = history::select(history, limits);
        let span = tracing::Span::current();
        span.record("results_whole", shown.whole_count);
        span.record("results_cut", shown.cut_count);
        span.record("results_left_out", shown.left_out_count());
        span.record("history_chars", shown.chars);
        info!(
            work_id = %work.id,
            iteration,
            results_whole = shown.whole_count,
            results_cut = shown.cut_count,
            results_left_out = shown.left_out_count(),
            history_chars = shown.chars,
            "context: implementer history assembled"
        );
        let user_ctx = ImplementerUserCtx {
            work_id: work.id.to_string(),
            work_title: work.title.as_str(),
            worktree_path: worktree_path.display().to_string(),
            iteration,
            brief: work.brief.as_deref().map(crate::dynamic_fence),
            acceptance_criteria,
            rejected_bundle_reason: state.rejected_bundle_reason.as_deref(),
            prior_work: state.prior_work.as_ref().map(PriorWorkCtx::from),
            prior_iterations: shown.turns,
            left_out_results: shown.left_out,
            unlisted_results: shown.unlisted,
            files: work.files.as_slice(),
        };
        let user_message = self.loader.render("agents/implementer/user.pmt", &user_ctx)?;

        let token_estimate = (system_prompt.len() + user_message.len()) / CHARS_PER_TOKEN;
        span.record("system_chars", system_prompt.len());
        span.record("user_chars", user_message.len());
        span.record("token_estimate", token_estimate);
        Ok(AssembledContext {
            system_prompt,
            messages: vec![Message::user(user_message)],
            token_estimate,
        })
    }

    #[instrument(
        name = "context.build_for_reviewer",
        level = "debug",
        skip_all,
        fields(
            role = "reviewer",
            bundle_id = %bundle.id,
            work_id = %work.id,
            diff_chars = diff.len(),
            noop_files_count = noop_files.map(|f| f.len()).unwrap_or(0),
            recorded_runs = bundle.recorded_runs.runs.len(),
            system_chars = tracing::field::Empty,
            user_chars = tracing::field::Empty,
            token_estimate = tracing::field::Empty,
        ),
        err,
    )]
    fn build_for_reviewer(
        &self,
        bundle: &Bundle,
        work: &Work,
        diff: &str,
        noop_files: Option<&[(String, String)]>,
    ) -> Result<AssembledContext, ContextError> {
        let system_prompt = self
            .loader
            .render("agents/reviewer/system.pmt", &serde_json::json!({}))?;
        let user_ctx = build_reviewer_user_ctx(bundle, work, diff, noop_files);
        let user_message = self.loader.render("agents/reviewer/user.pmt", &user_ctx)?;
        let token_estimate = (system_prompt.len() + user_message.len()) / CHARS_PER_TOKEN;
        let span = tracing::Span::current();
        span.record("system_chars", system_prompt.len());
        span.record("user_chars", user_message.len());
        span.record("token_estimate", token_estimate);
        Ok(AssembledContext {
            system_prompt,
            messages: vec![Message::user(user_message)],
            token_estimate,
        })
    }

    fn build_for_director(
        &self,
        state: &DirectorState,
        history: &[Message],
        token_budget: usize,
    ) -> Result<AssembledContext, ContextError> {
        self.director_impl(state, history, token_budget)
    }

    fn build_for_researcher(
        &self,
        query: &ResearchQuery,
        history: &[Message],
        token_budget: usize,
    ) -> Result<AssembledContext, ContextError> {
        self.researcher_impl(query, history, token_budget)
    }
}

// --- Serde context structs for director/researcher templates -----------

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
}

#[derive(Serialize)]
struct DirectorUserCtx<'a> {
    plan_id: &'a str,
    mode: &'a str,
    works: Vec<WorkLineCtx<'a>>,
    bundles: Vec<BundleLineCtx<'a>>,
    blocked_reason: Option<&'a str>,
    operator_notes: &'a [String],
    /// Operator-tunable retry budget (`max_work_attempts`). Rendered into
    /// the user message so the prompt's retry guidance tracks config
    /// instead of a hardcoded "3" baked into the cache-stable system
    /// prompt.
    max_work_attempts: u32,
}

#[derive(Serialize)]
struct ResearcherUserCtx<'a> {
    question: &'a str,
    context_hints: &'a [String],
}

// Implementation of build_for_director and build_for_researcher is
// added as inherent methods below and called from the trait impl via
// helper functions to keep the trait impl block tidy.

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
    fn director_impl(
        &self,
        state: &DirectorState,
        history: &[Message],
        token_budget: usize,
    ) -> Result<AssembledContext, ContextError> {
        let system_prompt = self
            .loader
            .render("agents/director/system.pmt", &serde_json::json!({}))?;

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
                })
                .collect(),
            blocked_reason: state.blocked_reason.as_deref(),
            operator_notes: &state.operator_notes,
            max_work_attempts: state.max_work_attempts,
        };
        let state_message = self.loader.render("agents/director/user.pmt", &user_ctx)?;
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

    #[instrument(
        name = "context.build_for_researcher",
        level = "debug",
        skip_all,
        fields(
            role = "researcher",
            history_len = history.len(),
            token_budget = token_budget,
            system_chars = tracing::field::Empty,
            token_estimate = tracing::field::Empty,
        ),
        err,
    )]
    fn researcher_impl(
        &self,
        query: &ResearchQuery,
        history: &[Message],
        token_budget: usize,
    ) -> Result<AssembledContext, ContextError> {
        let system_prompt = self
            .loader
            .render("agents/researcher/system.pmt", &serde_json::json!({}))?;

        let user_ctx = ResearcherUserCtx {
            question: &query.question,
            context_hints: &query.context_hints,
        };
        let query_message = self.loader.render("agents/researcher/user.pmt", &user_ctx)?;
        let query_msg = Message::user(query_message);

        let system_tokens = system_prompt.len() / CHARS_PER_TOKEN;
        let query_tokens = estimate_message_tokens(&query_msg);
        let history_budget = token_budget.saturating_sub(system_tokens + query_tokens);

        let mut trimmed = trim_history(history, history_budget);
        if trimmed.is_empty() && !history.is_empty() {
            warn!(
                history_len = history.len(),
                budget = token_budget,
                "build_for_researcher: history trimmed to empty; proceeding with query-only context"
            );
        }
        trimmed.push(query_msg);

        let token_estimate = system_tokens + trimmed.iter().map(estimate_message_tokens).sum::<usize>();
        if token_estimate > token_budget {
            warn!(
                token_estimate,
                token_budget,
                system_tokens,
                "build_for_researcher: assembled context exceeds token_budget (system + query alone over budget)"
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
pub(crate) mod tests;
