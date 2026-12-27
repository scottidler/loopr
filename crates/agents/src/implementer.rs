//! `run_implementer`: one attempt of the Implementer at a Work.
//!
//! An attempt is one conversation with the model (`rounds.rs`), over the tools
//! of `request.rs`. It returns a persisted Bundle or the reason why there is
//! none. When the model does not end it, loopr proposes what is in the worktree
//! (`forced.rs`).

mod forced;
mod request;
mod rounds;
mod spend;

use std::path::Path;

use tracing::{instrument, warn};

use context::{ContextBuilder, StateSummary};
use domain::{Bundle, BundleId, FailureCause, Work};
use llm::LlmClient;
use worktree::Worktree;

use crate::attempt::AttemptFiles;
use crate::config::ImplementerConfig;
use crate::dispatch::{CommitContext, DispatchError, ToolExecutor};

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

/// What the model is told when the partition filter dropped paths from a commit
/// or a Bundle. It names the Work's scope, so that the model can decide whether
/// to make its edit in scope or to call `need_help`. Empty when nothing was
/// dropped.
pub(crate) fn format_dropped_note(action_label: &str, dropped: &[String], scope: &[String]) -> String {
    if dropped.is_empty() {
        return String::new();
    }
    format!(
        "note: {n} out-of-scope path(s) were dropped from {action_label} \
because they are not in the Work's `files` scope: {listed}\n\
The Work's scope is: {scope:?}\n\
If you need to edit those files, call `need_help` with the reason.",
        n = dropped.len(),
        listed = list_paths(dropped),
    )
}

/// Maximum paths that a message to the agent names; the rest are counted.
const LISTED_PATHS_CAP: usize = 20;

/// `paths` as one line, escaped.
pub fn list_paths(paths: &[String]) -> String {
    let listed = &paths[..paths.len().min(LISTED_PATHS_CAP)];
    match paths.len() - listed.len() {
        0 => format!("{listed:?}"),
        rest => format!("{listed:?} and {rest} more"),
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
    /// The attempt ended by a rule of the loop, or by the model.
    #[error("escalation needed: {reason}")]
    EscalationNeeded { cause: FailureCause, reason: String },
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

impl ImplementerError {
    pub(crate) fn ended(cause: FailureCause, reason: impl Into<String>) -> Self {
        Self::EscalationNeeded {
            cause,
            reason: reason.into(),
        }
    }

    /// Why the attempt failed. No wildcard: a new way to end one needs a cause.
    pub fn cause(&self) -> FailureCause {
        match self {
            Self::EscalationNeeded { cause, .. } => cause.clone(),
            Self::Llm(_) => FailureCause::LlmError,
            Self::Sink(_) => FailureCause::environment(THE_STORE),
            Self::Context(_) => FailureCause::environment("the prompt of the implementer"),
            Self::Dispatch(DispatchError::Git(_) | DispatchError::Io(_)) => FailureCause::GitError,
            // `dispatch_action` turns it into a result for the model.
            Self::Dispatch(DispatchError::Tool(_)) => FailureCause::ToolsFailed {
                tool: "not named".to_string(),
            },
            Self::Io(_) => FailureCause::environment("the files of the worktree"),
        }
    }
}

/// `FailureCause::Environment.check` when records cannot be read or saved.
pub const THE_STORE: &str = "the store";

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
    /// The work tools that the model is offered, next to the four of
    /// `request.rs`.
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
    // Boxed, because the futures below are nested so deep that rustc reaches its
    // recursion limit when it computes the layout of a caller.
    let result = Box::pin(rounds::run(work, worktree, deps, files)).await;
    files.end_turn().await;
    result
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

#[cfg(test)]
mod tests;
