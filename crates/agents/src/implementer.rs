//! `run_implementer`: one attempt of the Implementer at a Work.
//!
//! An attempt is one conversation with the model (`rounds.rs`), over the tools
//! of `request.rs`. It returns a persisted Bundle or the reason why there is
//! none. When the model does not end it, loopr proposes what is in the worktree
//! (`forced.rs`).

mod ask;
mod create;
mod files;
mod forced;
mod phase;
mod request;
mod rounds;
mod spend;

pub use phase::PhaseContext;

use std::path::Path;

use tracing::{instrument, warn};

use context::{ContextBuilder, StateSummary};
use domain::{Bundle, BundleId, FailureCause, Role, TargetKind, Work, WorkId};
use llm::LlmClient;
use store::{WorkUpdateError, WorkUpdateSink};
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
/// to make its edit in scope or to ask for the file. Empty when nothing was
/// dropped. `adds_new_files` is for a phase of a planning doc.
pub(crate) fn format_dropped_note(
    action_label: &str,
    dropped: &[String],
    scope: &[String],
    adds_new_files: bool,
) -> String {
    if dropped.is_empty() {
        return String::new();
    }
    let new_files = if adds_new_files {
        "\nA new file among them that has to be in the commit: remove it, and create it with `write`. That adds it to \
         the scope, and needs no request."
    } else {
        ""
    };
    format!(
        "note: {n} out-of-scope path(s) were dropped from {action_label} \
because they are not in the Work's `files` scope: {listed}\n\
The Work's scope is: {scope:?}\n\
If you need to change those files, ask for them with `request_files`. Without that tool, call `need_help` with the \
reason.{new_files}",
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

/// What an attempt reads and writes in the store. Just that and not the full
/// `Store` keeps the Implementer's test fakes tiny.
#[trait_variant::make(Send)]
pub trait AttemptStore: Send + Sync {
    async fn persist(&self, bundle: Bundle) -> Result<BundleId, AttemptStoreError>;

    /// The Work as it is now, after every write that has begun.
    async fn current_work(&self, id: &WorkId) -> Result<Work, AttemptStoreError>;

    /// Save `work` when the stored one still has the version `expected`. The result is
    /// the new version.
    async fn save_work(&self, work: Work, expected: i64) -> Result<i64, WorkUpdateError>;
}

#[derive(Debug, thiserror::Error)]
pub enum AttemptStoreError {
    #[error("bundle persistence failed: {0}")]
    Persist(String),
    #[error("the Work could not be read or saved: {0}")]
    Work(String),
}

/// Lives in `agents` (not `store`) because the trait is defined here.
impl AttemptStore for store::Store {
    async fn persist(&self, bundle: Bundle) -> Result<BundleId, AttemptStoreError> {
        self.bundles()
            .create(bundle)
            .await
            .map_err(|e| AttemptStoreError::Persist(e.to_string()))
    }

    async fn current_work(&self, id: &WorkId) -> Result<Work, AttemptStoreError> {
        let work = self.works().get_settled(id).await;
        work.map_err(|e| AttemptStoreError::Work(e.to_string()))
    }

    async fn save_work(&self, work: Work, expected: i64) -> Result<i64, WorkUpdateError> {
        WorkUpdateSink::update(self, work, expected, Role::Implementer, TargetKind::Normal).await
    }
}

/// So that `Deps` can borrow the store.
impl<S: AttemptStore + ?Sized> AttemptStore for &S {
    async fn persist(&self, bundle: Bundle) -> Result<BundleId, AttemptStoreError> {
        (*self).persist(bundle).await
    }

    async fn current_work(&self, id: &WorkId) -> Result<Work, AttemptStoreError> {
        (*self).current_work(id).await
    }

    async fn save_work(&self, work: Work, expected: i64) -> Result<i64, WorkUpdateError> {
        (*self).save_work(work, expected).await
    }
}

#[derive(Debug, thiserror::Error)]
pub enum ImplementerError {
    /// The attempt ended by a rule of the loop, or by the model.
    #[error("escalation needed: {reason}")]
    EscalationNeeded { cause: FailureCause, reason: String },
    #[error("llm error: {0}")]
    Llm(#[from] llm::LlmError),
    #[error("store error: {0}")]
    Store(#[from] AttemptStoreError),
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
            Self::Store(_) => FailureCause::environment(THE_STORE),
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
    S: AttemptStore,
    C: ContextBuilder,
{
    pub llm: L,
    pub tools: T,
    pub store: S,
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
    /// The paths that the file tools refuse. No Work gets a file with one of them.
    pub path_deny_patterns: Vec<String>,
    /// Set for a phase of a planning doc. Without it the model has no `request_files`.
    pub phase: Option<PhaseContext>,
}

/// Identity and signing posture for every agent commit of one attempt.
pub(crate) fn commit_context<L, T, S, C>(work: &Work, deps: &Deps<L, T, S, C>) -> CommitContext
where
    L: LlmClient,
    T: ToolExecutor,
    S: AttemptStore,
    C: ContextBuilder,
{
    CommitContext {
        run_id: deps.run_id.clone(),
        plan_id: work.parent_id.to_string(),
        work_id: work.id.to_string(),
        role: "implementer".to_string(),
        model: Some(deps.llm.model().to_string()),
        gpg_sign: deps.config.gpg_sign,
        adds_new_files: deps.phase.is_some(),
    }
}

/// Run one attempt. `work` is the one copy of the Work: the attempt can add files to it,
/// and the caller ends the attempt with it, also after an error or a panic. So it has to
/// be the same variable. What the attempt does to files goes to `files`,
/// which the caller keeps for the same reason: see `finish_attempt`.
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
    work: &mut Work,
    worktree: &Worktree,
    deps: &Deps<L, T, S, C>,
    files: &mut AttemptFiles,
) -> Result<Bundle, ImplementerError>
where
    L: LlmClient,
    T: ToolExecutor,
    S: AttemptStore,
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
