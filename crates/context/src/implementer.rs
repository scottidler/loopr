//! `InlineContextBuilder`: the `ContextBuilder` impl backed by the
//! disk-resident `.pmt` tree via `PromptLoader`.
//!
//! "Inline" once meant inline string literals; it now means stateless,
//! deterministic, thread-safe rendering on top of the loader (the
//! prompt source moved from Rust strings to `crates/context/prompts/`
//! `.pmt` files). Per the v5 "no coexistence migrations" rule,
//! callers don't choose between inline-string and file-loaded modes —
//! the latter is the only mode.

use std::path::Path;
use std::sync::Arc;

use serde::Serialize;
use tracing::instrument;

use domain::{Bundle, Work};

use llm::Message;
use tracing::warn;

use crate::breaks::TargetsCtx;
use crate::history::{estimate_message_tokens, trim_history};
use crate::loader::PromptLoader;
use crate::reviewer::build_reviewer_user_ctx;
use crate::{
    AssembledContext, AuditRequest, Block, BreaksRequest, CARRIED_PATHS_CAP, ContextBuilder, ContextError,
    DirectionRequest, DirectorState, FilesRequest, OpinionRequest, PriorWork, PriorWorkSource, PriorWorkState,
    ResearchQuery, StateSummary,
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
    pub(crate) loader: Arc<PromptLoader>,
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
struct AcCtx {
    n: u32,
    text: Block,
}

#[derive(Serialize)]
struct PriorWorkCtx<'a> {
    /// Reads after "The changes of".
    source: String,
    /// Empty when nothing was carried.
    carried_paths: &'a [String],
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
            carried_paths: &paths[..paths.len().min(CARRIED_PATHS_CAP)],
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
    /// `work.brief`. It holds headings and code fences of its own.
    brief: Option<Block>,
    acceptance_criteria: Vec<AcCtx>,
    /// It quotes reviews, command output and the last words of a model.
    rejected_bundle_reason: Option<Block>,
    prior_work: Option<PriorWorkCtx<'a>>,
    /// What the Director says for this attempt.
    guidance: Option<Block>,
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
        state: &StateSummary,
    ) -> Result<AssembledContext, ContextError> {
        let system_prompt = self
            .loader
            .render("agents/implementer/instructions.pmt", &serde_json::json!({}))?;

        let acceptance_criteria: Vec<AcCtx> = work
            .acceptance_criteria
            .iter()
            .map(|c| AcCtx {
                n: c.id,
                text: Block::hanging(&c.text),
            })
            .collect();
        let user_ctx = ImplementerUserCtx {
            work_id: work.id.to_string(),
            work_title: work.title.as_str(),
            worktree_path: worktree_path.display().to_string(),
            brief: work.brief.as_deref().map(Block::fenced),
            acceptance_criteria,
            rejected_bundle_reason: state.rejected_bundle_reason.as_deref().map(Block::indented),
            prior_work: state.prior_work.as_ref().map(PriorWorkCtx::from),
            guidance: work
                .guidance
                .as_ref()
                .filter(|guidance| !guidance.text.is_empty())
                .map(|guidance| Block::indented(&guidance.text)),
            files: work.files.as_slice(),
        };
        let user_message = self.loader.render("agents/implementer/assignment.pmt", &user_ctx)?;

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
            .render("agents/reviewer/rules.pmt", &serde_json::json!({}))?;
        let user_ctx = build_reviewer_user_ctx(bundle, work, diff, noop_files);
        let user_message = self.loader.render("agents/reviewer/bundle.pmt", &user_ctx)?;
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

    #[instrument(
        name = "context.build_for_breaks",
        level = "debug",
        skip_all,
        fields(
            role = "reviewer",
            tests = request.tests.len(),
            unlisted = request.unlisted.len(),
            sources = request.sources.len() + request.own_sources.len(),
            left_out = request.left_out.len(),
            rules = request.rules.len(),
            system_chars = tracing::field::Empty,
            user_chars = tracing::field::Empty,
            token_estimate = tracing::field::Empty,
        ),
        err,
    )]
    fn build_for_breaks(&self, request: &BreaksRequest<'_>) -> Result<AssembledContext, ContextError> {
        let system_ctx = serde_json::json!({ "other_sources": !request.sources.is_empty() });
        let system_prompt = self.loader.render("agents/reviewer/breaks.pmt", &system_ctx)?;
        let targets = self
            .loader
            .render("agents/reviewer/targets.pmt", &TargetsCtx::from(request))?;
        let user_message = format!("{}\n\n{targets}", request.review.trim_end());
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

    fn build_for_auditor(&self, request: &AuditRequest<'_>) -> Result<AssembledContext, ContextError> {
        self.auditor_impl(request)
    }

    fn build_for_opinion(&self, request: &OpinionRequest<'_>) -> Result<AssembledContext, ContextError> {
        self.opinion_impl(request)
    }

    fn build_for_amendment(&self, request: &crate::AmendmentRequest<'_>) -> Result<AssembledContext, ContextError> {
        self.amendment_impl(request)
    }

    fn build_for_files(&self, request: &FilesRequest<'_>) -> Result<AssembledContext, ContextError> {
        self.files_impl(request)
    }

    fn build_for_direction(&self, request: &DirectionRequest<'_>) -> Result<AssembledContext, ContextError> {
        self.direction_impl(request)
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

// --- Serde context struct for the researcher template -----------

#[derive(Serialize)]
struct ResearcherUserCtx<'a> {
    question: Block,
    context_hints: &'a [String],
}

// `build_for_researcher` is an inherent method below, called from the trait
// impl to keep that block tidy. `build_for_director` is in `director.rs`.

impl InlineContextBuilder {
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
            question: Block::indented(&query.question),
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
