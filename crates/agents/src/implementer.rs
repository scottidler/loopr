//! `run_implementer`: the Stage-7 Ralph loop for Implementer role.
//!
//! Takes a ready Work + a Worktree + a Deps bundle, runs up to
//! `max_iterations` LLM turns with self-correction on parse/tool
//! failures, and returns a persisted Bundle or an EscalationNeeded.
//!
//! Invariants (enforced by tests):
//! - `Lifeguard::reset_parse_failures` is called ONLY on a
//!   successful parse (`Ok(actions)` branch), NEVER unconditionally.
//! - Force-propose guard escalates (returns Err(EscalationNeeded))
//!   rather than persisting a zombie Bundle with empty head_commit.
//! - `loc_changed` is computed against the worktree's sha at
//!   ProposeBundle time; the dispatcher does that already.
//! - Per-iteration message history is local; cross-iteration context
//!   travels only via `TurnLog`, which `context` renders within the
//!   `HistoryLimits` of the config.

pub(crate) mod turns;

use std::path::Path;
use std::time::Instant;

use tokio::process::Command;
use tracing::{debug, info, instrument, warn};

use context::{ContextBuilder, StateSummary};
use domain::{Bundle, BundleId, Work};
use llm::{CallContext, LlmClient, Message};
use telemetry::transcript::{TranscriptIteration, append_iteration, implementer_path};
use worktree::Worktree;

use self::turns::TurnLog;
use crate::action::AgentAction;
use crate::attempt::AttemptFiles;
use crate::config::ImplementerConfig;
use crate::dispatch::{ActionResult, CommitContext, DispatchError, ToolExecutor, dispatch_action};
use crate::evidence::{RunLog, ScopeSnapshot};
use crate::lifeguard::{Decision, Lifeguard};
use crate::parse::{DropReport, parse_actions, parse_one};
use crate::retry::{RetryPolicy, with_llm_retry};

/// Render a multi-line LLM-visible note when the partition filter
/// dropped paths from a commit / propose. The note restates the Work's
/// scope so the agent can decide whether to re-edit in scope or emit
/// `need_help`. Empty `dropped` is the no-op caller's responsibility:
/// this returns a non-empty string only when there's something to say.
/// Micro-dollars per U.S. dollar: the fixed-point scale the per-Work cost
/// counters accumulate in (`work_cost_micros`). Named so the dollar<->micros
/// conversion isn't a bare `1e6` literal at every arithmetic site.
const MICROS_PER_USD: f64 = 1_000_000.0;

/// If a per-Work cost cap is configured and `spent_micros` has reached
/// it, return the escalation reason; otherwise `None`. The per-Work
/// budget brake (vision Budgets): an implementer that has spent more than
/// its Work's cost cap across iterations escalates the Work rather than
/// continuing to burn tokens against it.
fn over_work_budget(cap_usd: Option<f64>, spent_micros: u64) -> Option<String> {
    let cap = cap_usd?;
    // Guard the float->int cast. `ImplementerConfig::validate` rejects a
    // negative/NaN cap at config load, but the cast itself is a footgun:
    // `(-1.0 * 1e6) as u64` and `(NAN * 1e6) as u64` both saturate to 0,
    // which would make EVERY Work look instantly over budget and escalate
    // on its first LLM call. If a bad value ever slips past validation,
    // fail closed against the false-positive: treat it as "no cap".
    if !cap.is_finite() || cap < 0.0 {
        warn!(cap, "invalid per-Work cost cap reached over_work_budget; ignoring");
        return None;
    }
    let cap_micros = (cap * MICROS_PER_USD).round() as u64;
    (spent_micros >= cap_micros).then(|| {
        format!(
            "per-Work cost cap ${cap:.2} exceeded (spent ${:.2})",
            spent_micros as f64 / MICROS_PER_USD
        )
    })
}

fn format_dropped_note(action_label: &str, dropped: &[String], scope: &[String]) -> String {
    if dropped.is_empty() {
        return String::new();
    }
    format!(
        "note: {n} out-of-scope path(s) were dropped from {action_label} \
because they are not in the Work's `files` scope: {listed}\n\
The Work's scope is: {scope:?}\n\
If you need to edit those files, emit `need_help` with the reason.",
        n = dropped.len(),
        listed = list_paths(dropped),
    )
}

/// Maximum paths that a message to the agent names; the rest are counted. Notes
/// stay in every later prompt and no limit cuts them.
const LISTED_PATHS_CAP: usize = 20;

fn list_paths(paths: &[String]) -> String {
    let listed = &paths[..paths.len().min(LISTED_PATHS_CAP)];
    match paths.len() - listed.len() {
        0 => format!("{listed:?}"),
        rest => format!("{listed:?} and {rest} more"),
    }
}

/// For a correction request, which repeats the turn's prompt: the files whose
/// text is in it and no longer true. Empty when there are none.
fn format_old_text_note(changed: &[String]) -> String {
    if changed.is_empty() {
        return String::new();
    }
    format!(
        "These files have changed since you read them, so their text above is old: {}. \
         If you need the text of one now, return a `read` of it. ",
        list_paths(changed)
    )
}

/// Tell the model which of its actions were ignored. Carries facts only:
/// the one-array rule itself lives in the system prompt, because the
/// prompt declares "Prior Iterations" text to be data, not instructions.
fn format_drop_note(dropped: &DropReport) -> String {
    format!(
        "note: your reply held {} action arrays; only the first was taken. \
{} action(s) in later arrays were NOT executed: {}",
        dropped.arrays + 1,
        dropped.actions,
        dropped.kinds.join(", "),
    )
}

/// Append one iteration's transcript block. Best-effort: failures emit
/// a warn and continue. Capturing this in a helper lets every return
/// path inside `run_implementer` write the transcript cheaply.
fn write_implementer_transcript(
    target: &Path,
    work_id: &str,
    iteration: u32,
    system_prompt: &str,
    user_prompt: &str,
    raw_response: &str,
    parsed_actions: &[AgentAction],
    dispatcher_outcomes: &[String],
    lifeguard_decision: Option<String>,
) {
    let mut iter = TranscriptIteration::new_single_turn(String::new(), String::new());
    iter.iteration = iteration;
    iter.system_prompt = system_prompt.to_string();
    iter.user_prompt = user_prompt.to_string();
    iter.response = raw_response.to_string();
    iter.parsed_actions = parsed_actions.iter().map(|a| a.kind().to_string()).collect();
    iter.dispatcher_outcomes = dispatcher_outcomes.to_vec();
    iter.lifeguard_decision = lifeguard_decision;
    let path = implementer_path(target, work_id);
    if let Err(e) = append_iteration(&path, &iter) {
        warn!(error = %e, path = %path.display(), "implementer transcript append failed");
    }
}

/// Minimal store-write interface. Abstracting just the
/// `Bundle`-create surface (not the full `Store`) keeps the
/// Implementer's test fakes tiny.
#[trait_variant::make(Send)]
pub trait BundleSink: Send + Sync {
    async fn persist(&self, bundle: Bundle) -> Result<BundleId, BundleSinkError>;
}

#[derive(Debug, thiserror::Error)]
pub enum BundleSinkError {
    #[error("bundle persistence failed: {0}")]
    Persist(String),
}

/// Real `BundleSink` backed by `store::Store`. Lives in `agents`
/// (not `store`) because the trait is defined here; the impl does
/// not require any change to the `store` crate.
impl BundleSink for store::Store {
    async fn persist(&self, bundle: Bundle) -> Result<BundleId, BundleSinkError> {
        self.bundles()
            .create(bundle)
            .await
            .map_err(|e| BundleSinkError::Persist(e.to_string()))
    }
}

/// Forwarding `BundleSink` for any reference to a `BundleSink`. Lets the
/// daemon build `Deps { bundles: &self.store, .. }` without cloning the
/// Store (which isn't `Clone`) or wrapping it in `Arc` (which would
/// conflict with the Store shutdown contract requiring unique ownership
/// at `Arc::try_unwrap` time).
impl<B: BundleSink + ?Sized> BundleSink for &B {
    async fn persist(&self, bundle: Bundle) -> Result<BundleId, BundleSinkError> {
        (*self).persist(bundle).await
    }
}

/// Forwarding `BundleSink` for `Arc<B>`. Phase 6 of the Tier-1
/// cleanup wraps `Store` in `Arc<Store>` so the daemon's
/// `SummaryFanout` decorator can clone it; this impl lets the
/// implementer take `bundles: &*self.store` (where `self.store:
/// Arc<Store>`) without unwrapping.
impl<B: BundleSink + ?Sized> BundleSink for std::sync::Arc<B> {
    async fn persist(&self, bundle: Bundle) -> Result<BundleId, BundleSinkError> {
        (**self).persist(bundle).await
    }
}

#[derive(Debug, thiserror::Error)]
pub enum ImplementerError {
    #[error("escalation needed: {0}")]
    EscalationNeeded(String),
    #[error("llm error: {0}")]
    Llm(#[from] llm::LlmError),
    #[error("bundle sink error: {0}")]
    Sink(#[from] BundleSinkError),
    #[error("context error: {0}")]
    Context(#[from] context::ContextError),
    #[error("dispatch error: {0}")]
    Dispatch(#[from] DispatchError),
    #[error("io error: {0}")]
    Io(#[from] std::io::Error),
}

/// Dependencies injected into `run_implementer`. Generic over the
/// four trait parameters per the crate's DI rule: one generic flows
/// through the function signature; concrete trait bounds live here.
pub struct Deps<L, T, S, C>
where
    L: LlmClient,
    T: ToolExecutor,
    S: BundleSink,
    C: ContextBuilder,
{
    pub llm: L,
    pub tools: T,
    pub bundles: S,
    pub context: C,
    pub config: ImplementerConfig,
    /// Tool schemas rendered into the system prompt. Snapshot at
    /// loop start; tool registry changes mid-run don't affect an
    /// in-flight loop.
    pub tool_schemas: Vec<tools::ToolSchema>,
    /// Optional state summary (e.g. rejected-bundle reason on a
    /// retry). `None` on first attempts.
    pub state: StateSummary,
    /// Per-OS-process run id (telemetry `ProcessId`) for the
    /// `Loopr-Run` commit trailer. `None` in tests / when no run scope.
    pub run_id: Option<String>,
}

/// Identity and signing posture for every agent commit of one attempt.
pub(crate) fn commit_context<L, T, S, C>(work: &Work, deps: &Deps<L, T, S, C>) -> CommitContext
where
    L: LlmClient,
    T: ToolExecutor,
    S: BundleSink,
    C: ContextBuilder,
{
    CommitContext {
        run_id: deps.run_id.clone(),
        plan_id: work.parent_id.to_string(),
        work_id: work.id.to_string(),
        role: "implementer".to_string(),
        model: Some(deps.llm.model().to_string()),
        gpg_sign: deps.config.gpg_sign,
    }
}

/// Run one attempt. What it does to files goes to `files`, which the caller
/// keeps, so that it can finish the attempt after a panic too: see
/// `finish_attempt`.
#[instrument(
    level = "info",
    skip_all,
    fields(
        work_id = %work.id,
        worktree_path = %worktree.path().display(),
        branch = worktree.branch(),
        max_iterations = deps.config.max_iterations,
    ),
    err,
)]
pub async fn run_implementer<L, T, S, C>(
    work: &Work,
    worktree: &Worktree,
    deps: &Deps<L, T, S, C>,
    files: &mut AttemptFiles,
) -> Result<Bundle, ImplementerError>
where
    L: LlmClient,
    T: ToolExecutor,
    S: BundleSink,
    C: ContextBuilder,
{
    let result = run_turns(work, worktree, deps, files).await;
    files.end_turn().await;
    result
}

async fn run_turns<L, T, S, C>(
    work: &Work,
    worktree: &Worktree,
    deps: &Deps<L, T, S, C>,
    files: &mut AttemptFiles,
) -> Result<Bundle, ImplementerError>
where
    L: LlmClient,
    T: ToolExecutor,
    S: BundleSink,
    C: ContextBuilder,
{
    let limits = deps.config.history_limits();
    let mut log = TurnLog::new(worktree.path(), limits);
    let mut lifeguard = Lifeguard::new(deps.config.max_repeat_action, deps.config.max_parse_failures);

    let commit_ctx = commit_context(work, deps);

    // Concrete model the provider echoed on the most recent LLM call.
    // Stamped onto the produced Bundle at propose/done time so records
    // carry the model that actually ran (the model-pinning detector,
    // Phase 6 finding 1). Stays `None` for stub-backed runs.
    let mut last_response_model: Option<String> = None;

    // Per-Work LLM usage accumulators (Phase 6 finding 3). Summed across
    // every iteration's calls; `work_cost_micros` gates the per-Work cost
    // cap, the token totals give a running per-Work usage signal.
    let mut work_input_tokens: u64 = 0;
    let mut work_output_tokens: u64 = 0;
    let mut work_cost_micros: u64 = 0;

    let mut run_log = RunLog::default();

    for iteration in 1..=deps.config.max_iterations {
        files.end_turn().await;
        CallContext::begin_iteration(iteration);
        files.begin_turn();
        info!(iteration, work_id = %work.id, "implementer iteration start");

        let assembled = deps.context.build_for_implementer(
            work,
            worktree.path(),
            &deps.tool_schemas,
            log.current_turns().await,
            limits,
            &deps.state,
            iteration,
        )?;
        log.begin(iteration);

        // Track the last raw LLM response of this iteration. The parse-
        // retry sub-loop overwrites it on each call; whichever was
        // last is what the iteration's transcript records. The empty
        // initial assignment is overwritten on the first LLM call
        // below.
        #[allow(unused_assignments)]
        let mut last_raw = String::new();

        // Self-correction sub-loop: parse failures append to this
        // vec and re-prompt; reset_parse_failures ONLY on Ok.
        let mut messages = assembled.messages.clone();
        // Explicit per-iteration requery counter. Deriving the budget
        // from `messages.len()` is fragile (it conflates the assembled
        // base length, which can include rendered context turns, with
        // this iteration's retries). A dedicated counter, reset each
        // outer iteration, counts exactly THIS iteration's parse retries.
        let mut requeries_used: u32 = 0;
        let (actions, dropped) = loop {
            let (raw, usage) = with_llm_retry(&RetryPolicy::default(), || {
                deps.llm
                    .complete_free(&assembled.system_prompt, &messages, Some(deps.config.model.as_str()))
            })
            .await?;
            if usage.model.is_some() {
                last_response_model = usage.model.clone();
            }
            work_input_tokens = work_input_tokens.saturating_add(usage.input_tokens);
            work_output_tokens = work_output_tokens.saturating_add(usage.output_tokens);
            work_cost_micros = work_cost_micros.saturating_add(telemetry::digest::cost::cost_micros(
                last_response_model.as_deref().unwrap_or("unknown"),
                usage.input_tokens,
                usage.output_tokens,
                usage.cache_creation_input_tokens,
                usage.cache_read_input_tokens,
            ));
            tracing::debug!(
                work_id = %work.id,
                iteration,
                work_input_tokens,
                work_output_tokens,
                work_cost_usd = work_cost_micros as f64 / 1_000_000.0,
                "implementer: per-work usage"
            );
            if let Some(reason) = over_work_budget(deps.config.per_work_cost_cap_usd, work_cost_micros) {
                warn!(work_id = %work.id, iteration, %reason, "per-work budget exceeded; escalating");
                return Err(ImplementerError::EscalationNeeded(reason));
            }
            last_raw = raw.clone();
            match parse_actions(&raw) {
                Ok(parsed) => {
                    lifeguard.reset_parse_failures();
                    if !parsed.dropped.is_empty() {
                        warn!(
                            iteration,
                            dropped_arrays = parsed.dropped.arrays,
                            dropped_actions = parsed.dropped.actions,
                            dropped_kinds = ?parsed.dropped.kinds,
                            "implementer: later action arrays in reply were not executed"
                        );
                    }
                    break (parsed.actions, parsed.dropped);
                }
                Err(e) => {
                    warn!(iteration, error = %e, "parse failure in sub-loop");
                    messages.push(Message::assistant(raw));
                    messages.push(Message::user(format!(
                        "parse failed: {e}. Return one JSON array of actions."
                    )));
                    requeries_used += 1;
                    if requeries_used >= deps.config.max_requeries {
                        if let Decision::Escalate(reason) = lifeguard.record_parse_failure() {
                            write_implementer_transcript(
                                worktree.repo_path(),
                                work.id.as_ref(),
                                iteration,
                                &assembled.system_prompt,
                                assembled.first_user_text().unwrap_or_default(),
                                &last_raw,
                                &[],
                                &[],
                                Some(format!("Escalate (parse-failures): {reason}")),
                            );
                            return Err(ImplementerError::EscalationNeeded(reason));
                        }
                        break (Vec::new(), DropReport::default());
                    }
                }
            }
        };

        if actions.is_empty() {
            log.note("(all parse attempts failed this iteration)".to_string());
            write_implementer_transcript(
                worktree.repo_path(),
                work.id.as_ref(),
                iteration,
                &assembled.system_prompt,
                assembled.first_user_text().unwrap_or_default(),
                &last_raw,
                &[],
                log.outcomes(),
                None,
            );
            continue;
        }

        // Action loop. Correctable tool errors re-prompt once via
        // parse_one against the same local messages vec.
        if !dropped.is_empty() {
            log.note(format_drop_note(&dropped));
        }
        let mut broke_loop = false;
        let parsed_actions_snapshot = actions.clone();
        for action in actions {
            if let Decision::Escalate(reason) = lifeguard.check_action(&action) {
                write_implementer_transcript(
                    worktree.repo_path(),
                    work.id.as_ref(),
                    iteration,
                    &assembled.system_prompt,
                    assembled.first_user_text().unwrap_or_default(),
                    &last_raw,
                    &parsed_actions_snapshot,
                    log.outcomes(),
                    Some(format!("Escalate (lifeguard): {reason}")),
                );
                return Err(ImplementerError::EscalationNeeded(reason));
            }
            let result =
                dispatch_observed(&action, work, worktree, &deps.tools, &commit_ctx, &mut run_log, files).await?;
            match result {
                ActionResult::BundleCreated { mut bundle, dropped } => {
                    bundle.model = last_response_model.clone();
                    bundle.recorded_runs = run_log.into_recorded();
                    log.note("propose_bundle (id pending persistence)".to_string());
                    let note = format_dropped_note("propose_bundle", &dropped, &work.files);
                    if !note.is_empty() {
                        log.note(note);
                    }
                    write_implementer_transcript(
                        worktree.repo_path(),
                        work.id.as_ref(),
                        iteration,
                        &assembled.system_prompt,
                        assembled.first_user_text().unwrap_or_default(),
                        &last_raw,
                        &parsed_actions_snapshot,
                        log.outcomes(),
                        None,
                    );
                    let id = deps.bundles.persist(bundle.clone()).await?;
                    bundle.id = id;
                    return Ok(bundle);
                }
                ActionResult::Done(mut bundle) => {
                    bundle.model = last_response_model.clone();
                    bundle.recorded_runs = run_log.into_recorded();
                    log.note("done".to_string());
                    write_implementer_transcript(
                        worktree.repo_path(),
                        work.id.as_ref(),
                        iteration,
                        &assembled.system_prompt,
                        assembled.first_user_text().unwrap_or_default(),
                        &last_raw,
                        &parsed_actions_snapshot,
                        log.outcomes(),
                        None,
                    );
                    let id = deps.bundles.persist(bundle.clone()).await?;
                    bundle.id = id;
                    return Ok(bundle);
                }
                ActionResult::NeedHelp(reason) => {
                    log.note(format!("need_help: {reason}"));
                    write_implementer_transcript(
                        worktree.repo_path(),
                        work.id.as_ref(),
                        iteration,
                        &assembled.system_prompt,
                        assembled.first_user_text().unwrap_or_default(),
                        &last_raw,
                        &parsed_actions_snapshot,
                        log.outcomes(),
                        Some(format!("Escalate (need_help): {reason}")),
                    );
                    return Err(ImplementerError::EscalationNeeded(reason));
                }
                ActionResult::Committed { sha, dropped } => {
                    log.note(format!("committed {sha}"));
                    let note = format_dropped_note("this commit", &dropped, &work.files);
                    if !note.is_empty() {
                        log.note(note);
                    }
                }
                ActionResult::NothingToCommit { dropped } => {
                    if dropped.is_empty() {
                        log.note("commit_changes: nothing to commit".to_string());
                    } else {
                        log.note("commit_changes: nothing to commit (all dirty paths were out of scope)".to_string());
                        let note = format_dropped_note("this commit", &dropped, &work.files);
                        log.note(note);
                    }
                }
                ActionResult::ToolOutput(out) => {
                    log.ran(&action, out).await;
                }
                ActionResult::Error(err_msg) => {
                    warn!(iteration, error = %err_msg, "correctable tool error; re-prompting");
                    let old_text_note = format_old_text_note(&log.outdated_in_prompt().await);
                    messages.push(Message::assistant(
                        serde_json::to_string(&action).unwrap_or_else(|_| "{}".into()),
                    ));
                    messages.push(Message::user(format!(
                        "action failed: {err_msg}. {old_text_note}Return one corrected JSON action (single object, not array)."
                    )));
                    let (corrected_raw, usage) = with_llm_retry(&RetryPolicy::default(), || {
                        deps.llm
                            .complete_free(&assembled.system_prompt, &messages, Some(deps.config.model.as_str()))
                    })
                    .await?;
                    if usage.model.is_some() {
                        last_response_model = usage.model.clone();
                    }
                    work_input_tokens = work_input_tokens.saturating_add(usage.input_tokens);
                    work_output_tokens = work_output_tokens.saturating_add(usage.output_tokens);
                    work_cost_micros = work_cost_micros.saturating_add(telemetry::digest::cost::cost_micros(
                        last_response_model.as_deref().unwrap_or("unknown"),
                        usage.input_tokens,
                        usage.output_tokens,
                        usage.cache_creation_input_tokens,
                        usage.cache_read_input_tokens,
                    ));
                    if let Some(reason) = over_work_budget(deps.config.per_work_cost_cap_usd, work_cost_micros) {
                        warn!(work_id = %work.id, iteration, %reason, "per-work budget exceeded; escalating");
                        return Err(ImplementerError::EscalationNeeded(reason));
                    }
                    match parse_one(&corrected_raw) {
                        Ok(corrected) => {
                            let corrected_result = dispatch_observed(
                                &corrected,
                                work,
                                worktree,
                                &deps.tools,
                                &commit_ctx,
                                &mut run_log,
                                files,
                            )
                            .await?;
                            match corrected_result {
                                ActionResult::BundleCreated { mut bundle, dropped } => {
                                    bundle.model = last_response_model.clone();
                                    bundle.recorded_runs = run_log.into_recorded();
                                    log.note("corrected -> propose_bundle".to_string());
                                    let note = format_dropped_note("propose_bundle", &dropped, &work.files);
                                    if !note.is_empty() {
                                        log.note(note);
                                    }
                                    write_implementer_transcript(
                                        worktree.repo_path(),
                                        work.id.as_ref(),
                                        iteration,
                                        &assembled.system_prompt,
                                        assembled.first_user_text().unwrap_or_default(),
                                        &last_raw,
                                        &parsed_actions_snapshot,
                                        log.outcomes(),
                                        None,
                                    );
                                    let id = deps.bundles.persist(bundle.clone()).await?;
                                    bundle.id = id;
                                    return Ok(bundle);
                                }
                                ActionResult::Done(mut bundle) => {
                                    bundle.model = last_response_model.clone();
                                    bundle.recorded_runs = run_log.into_recorded();
                                    log.note("corrected -> done".to_string());
                                    write_implementer_transcript(
                                        worktree.repo_path(),
                                        work.id.as_ref(),
                                        iteration,
                                        &assembled.system_prompt,
                                        assembled.first_user_text().unwrap_or_default(),
                                        &last_raw,
                                        &parsed_actions_snapshot,
                                        log.outcomes(),
                                        None,
                                    );
                                    let id = deps.bundles.persist(bundle.clone()).await?;
                                    bundle.id = id;
                                    return Ok(bundle);
                                }
                                ActionResult::NeedHelp(reason) => {
                                    log.note(format!("corrected -> need_help: {reason}"));
                                    write_implementer_transcript(
                                        worktree.repo_path(),
                                        work.id.as_ref(),
                                        iteration,
                                        &assembled.system_prompt,
                                        assembled.first_user_text().unwrap_or_default(),
                                        &last_raw,
                                        &parsed_actions_snapshot,
                                        log.outcomes(),
                                        Some(format!("Escalate (corrected -> need_help): {reason}")),
                                    );
                                    return Err(ImplementerError::EscalationNeeded(reason));
                                }
                                ActionResult::ToolOutput(out) => {
                                    log.ran(&corrected, out).await;
                                }
                                ActionResult::Committed { sha, dropped } => {
                                    log.note(format!("corrected commit {sha}"));
                                    let note = format_dropped_note("this commit", &dropped, &work.files);
                                    if !note.is_empty() {
                                        log.note(note);
                                    }
                                }
                                ActionResult::NothingToCommit { dropped } => {
                                    if dropped.is_empty() {
                                        log.note("corrected commit_changes: nothing".to_string());
                                    } else {
                                        log.note(
                                            "corrected commit_changes: nothing (all dirty paths were out of scope)"
                                                .to_string(),
                                        );
                                        log.note(format_dropped_note("this commit", &dropped, &work.files));
                                    }
                                }
                                ActionResult::Error(e2) => {
                                    log.failed(&corrected, format!("corrected action also errored: {e2}"))
                                        .await;
                                    broke_loop = true;
                                    break;
                                }
                            }
                        }
                        Err(e) => {
                            log.failed(&action, format!("corrected action unparseable: {e}")).await;
                            broke_loop = true;
                            break;
                        }
                    }
                }
            }
        }

        // Iteration completes naturally (continuing to next iteration).
        // Write a transcript covering this iteration's full story.
        write_implementer_transcript(
            worktree.repo_path(),
            work.id.as_ref(),
            iteration,
            &assembled.system_prompt,
            assembled.first_user_text().unwrap_or_default(),
            &last_raw,
            &parsed_actions_snapshot,
            log.outcomes(),
            None,
        );

        if broke_loop {
            debug!(iteration, "action loop broke out; continuing outer loop");
        }
    }

    // Iteration cap: force-propose path.
    files.end_turn().await;
    let started = Instant::now();
    let result = force_propose(work, worktree, deps, &commit_ctx, run_log).await;
    files.force_proposed(&result, started.elapsed());
    result
}

/// `dispatch_action` plus the trace and the run log. A `bash` call is bracketed
/// by hashes of the in-scope files, because it can change one without `write`
/// or `edit`.
async fn dispatch_observed<T: ToolExecutor>(
    action: &AgentAction,
    work: &Work,
    worktree: &Worktree,
    tools: &T,
    commit_ctx: &CommitContext,
    run_log: &mut RunLog,
    files: &mut AttemptFiles,
) -> Result<ActionResult, DispatchError> {
    let is_bash = matches!(action, AgentAction::RunTool { tool, .. } if tool == "bash");
    let before = if is_bash {
        Some(ScopeSnapshot::take(worktree.path(), &work.files).await)
    } else {
        None
    };
    let started = Instant::now();
    let result = dispatch_action(action.clone(), work, worktree, tools, commit_ctx).await;
    files.ran(action, &result, started.elapsed());
    let result = result?;
    let changed_files = match before {
        Some(before) => ScopeSnapshot::take(worktree.path(), &work.files)
            .await
            .changed_since(&before),
        None => false,
    };
    run_log.observe(action, &result, changed_files);
    Ok(result)
}

/// Why `in_scope` is too much for a commit that the agent did not ask for.
/// Without a scope, such a commit could take in build output.
pub(crate) async fn over_commit_limit(
    worktree: &Path,
    in_scope: &[String],
    config: &ImplementerConfig,
) -> Option<String> {
    if in_scope.len() as u32 > config.max_force_propose_files {
        return Some(format!(
            "{} in-scope files exceeds max {}",
            in_scope.len(),
            config.max_force_propose_files
        ));
    }
    for file in in_scope {
        if let Ok(meta) = tokio::fs::metadata(worktree.join(file)).await
            && meta.len() > config.max_force_propose_file_size_bytes
        {
            return Some(format!(
                "{} is {} bytes (max {})",
                file,
                meta.len(),
                config.max_force_propose_file_size_bytes
            ));
        }
    }
    None
}

/// Force-propose path: the LLM produced parseable actions but never
/// emitted `propose_bundle`. Commit any tracked modifications and
/// return a Bundle with `force_proposed: true`. Guard: if the
/// modified-file count or any staged-file size exceeds the configured
/// limits, escalate instead of committing. An empty net diff against the
/// base escalates too: an empty Bundle would become the Work's newest one
/// and hide the work of an earlier attempt from the next retry.
#[instrument(
    level = "info",
    skip_all,
    fields(
        work_id = %work.id,
        worktree_path = %worktree.path().display(),
        max_force_propose_files = deps.config.max_force_propose_files,
        max_force_propose_file_size_bytes = deps.config.max_force_propose_file_size_bytes,
    ),
    err,
)]
async fn force_propose<L, T, S, C>(
    work: &Work,
    worktree: &Worktree,
    deps: &Deps<L, T, S, C>,
    commit_ctx: &CommitContext,
    run_log: RunLog,
) -> Result<Bundle, ImplementerError>
where
    L: LlmClient,
    T: ToolExecutor,
    S: BundleSink,
    C: ContextBuilder,
{
    // Finding 2: route force-propose through the same
    // `git_status_porcelain` -> `partition_by_scope` -> `git commit
    // --only` pipeline as `commit_changes`. The old `git add -u` + plain
    // commit folded in any pre-staged junk (the `.venv`-class index leak
    // scoped staging was built to kill) and was invisible to the
    // file-count / size guard. The guard now runs against the in-scope
    // set that actually gets committed.
    let dirty = crate::dispatch::git_status_porcelain(worktree.path()).await?;
    let (in_scope, out_of_scope) = crate::scope::partition_by_scope(&dirty, &work.files);
    if !out_of_scope.is_empty() {
        warn!(out_of_scope = ?out_of_scope, "force_propose: dropping out-of-scope dirty paths");
    }
    if let Some(excess) = over_commit_limit(worktree.path(), &in_scope, &deps.config).await {
        return Err(ImplementerError::EscalationNeeded(format!(
            "force-propose guard tripped: {excess}"
        )));
    }

    let head_before = rev_parse_head(worktree.path()).await.ok();

    if !in_scope.is_empty() {
        let mut add_args: Vec<&str> = vec!["add", "--"];
        add_args.extend(in_scope.iter().map(String::as_str));
        run_git(worktree.path(), &add_args).await?;
        let mut commit_args: Vec<String> = vec![
            "commit".into(),
            "--only".into(),
            "--message".into(),
            "force-propose: iteration cap reached".into(),
        ];
        commit_args.extend(commit_ctx.commit_args());
        commit_args.push("--".into());
        commit_args.extend(in_scope.iter().cloned());
        let arg_refs: Vec<&str> = commit_args.iter().map(String::as_str).collect();
        run_git(worktree.path(), &arg_refs).await?;
    }

    if !worktree.sha().is_empty() && !crate::dispatch::has_net_diff(worktree.path(), worktree.sha()).await? {
        warn!(out_of_scope = ?out_of_scope, "force_propose: empty net diff; escalating without a Bundle");
        return Err(ImplementerError::EscalationNeeded(format!(
            "iteration cap reached with no in-scope change against the base (out-of-scope paths left behind: {out_of_scope:?})"
        )));
    }

    let head_after = rev_parse_head(worktree.path()).await.ok();
    let loc_changed = if !worktree.sha().is_empty() {
        compute_loc_changed(worktree.path(), worktree.sha()).await.ok()
    } else {
        None
    };
    // Finding 3: populate bundle.paths from the full branch-vs-base diff
    // so the reviewer's diff filter and the integrator's collision
    // detector see every path this force-proposed bundle touches - the
    // bundle class that most deserves the scrutiny.
    let branch_paths = if worktree.sha().is_empty() {
        Vec::new()
    } else {
        crate::dispatch::git_diff_name_only(worktree.path(), worktree.sha())
            .await
            .unwrap_or_default()
    };

    let mut bundle = Bundle::new(
        work.id.clone(),
        worktree.branch().to_string(),
        vec!["force_proposed: iteration cap reached without propose_bundle".to_string()],
    );
    bundle.force_proposed = true;
    bundle.recorded_runs = run_log.into_recorded();
    bundle.head_commit = head_after.or(head_before);
    bundle.base_commit = if worktree.sha().is_empty() { None } else { Some(worktree.sha().to_string()) };
    bundle.paths = branch_paths;
    bundle.dropped_paths = crate::scope::recorded_dropped_paths(&out_of_scope);
    bundle.loc_changed = loc_changed;
    let id = deps.bundles.persist(bundle.clone()).await?;
    bundle.id = id;
    Ok(bundle)
}

#[instrument(level = "trace", skip_all, fields(path = %path.display()), err)]
async fn rev_parse_head(path: &Path) -> Result<String, DispatchError> {
    let output = Command::new("git")
        .arg("-C")
        .arg(path)
        .args(["rev-parse", "HEAD"])
        .output()
        .await?;
    if !output.status.success() {
        return Err(DispatchError::Git(format!(
            "git rev-parse HEAD failed: {}",
            String::from_utf8_lossy(&output.stderr)
        )));
    }
    Ok(String::from_utf8_lossy(&output.stdout).trim().to_string())
}

#[instrument(level = "trace", skip_all, fields(path = %path.display(), base_sha = sha), err)]
async fn compute_loc_changed(path: &Path, sha: &str) -> Result<u32, DispatchError> {
    let spec = format!("{sha}..HEAD");
    let output = Command::new("git")
        .arg("-C")
        .arg(path)
        .args(["diff", "--numstat", &spec])
        .output()
        .await?;
    if !output.status.success() {
        return Err(DispatchError::Git(format!(
            "git diff --numstat failed: {}",
            String::from_utf8_lossy(&output.stderr)
        )));
    }
    Ok(parse_numstat(&String::from_utf8_lossy(&output.stdout)))
}

fn parse_numstat(s: &str) -> u32 {
    let mut total: u32 = 0;
    for line in s.lines() {
        let mut parts = line.split('\t');
        let insertions = parts.next().unwrap_or("0");
        let deletions = parts.next().unwrap_or("0");
        if insertions == "-" || deletions == "-" {
            continue;
        }
        let ins = insertions.parse::<u32>().unwrap_or(0);
        let del = deletions.parse::<u32>().unwrap_or(0);
        total = total.saturating_add(ins).saturating_add(del);
    }
    total
}

#[instrument(level = "trace", skip_all, fields(path = %path.display(), git_args = ?args), err)]
async fn run_git(path: &Path, args: &[&str]) -> Result<(), DispatchError> {
    let output = Command::new("git").arg("-C").arg(path).args(args).output().await?;
    if !output.status.success() {
        return Err(DispatchError::Git(format!(
            "git {:?} failed: {}",
            args,
            String::from_utf8_lossy(&output.stderr)
        )));
    }
    Ok(())
}

#[cfg(test)]
mod tests;
