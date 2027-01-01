//! Ralph Wiggum loops per role. Stage 7 ships the Implementer
//! subset; Stage 8 adds the Reviewer. Researcher / Director land in
//! later stages.

mod action;
mod attempt;
pub mod auditor;
mod changes;
mod check;
mod config;
pub mod conversation;
mod director;
mod dispatch;
mod evidence;
mod implementer;
mod lifeguard;
mod parse;
pub mod proof;
mod reply;
mod retry;
mod reviewer;
pub mod scope;
mod shutdown;

pub use action::AgentAction;
pub use attempt::{AttemptEnd, AttemptFiles, KeptAttempt, finish_attempt};
pub use check::{CheckOutcome, CheckRunner, ProductionCheckRunner, record as record_check};
pub use config::{AgentsConfig, ConfigError, DirectorConfig, ImplementerConfig, ReviewerConfig};
pub use director::{
    ActionFingerprint, DirectorAction, DirectorDeps, DirectorError, DirectorMode, DirectorPatternTracker,
    DirectorStatusMap, DirectorStatusSnapshot, DirectorStore, PatternConfig, PatternObservation, WorkSpawner,
    build_director_state, compute_state_hash, director_accept_bundle, next_mode, parse_director_actions,
    reconcile_director, restart_backoff, run_director, waits_for_an_answer,
};
pub use dispatch::{ActionResult, CommitContext, DispatchError, RealTools, ToolExecutor, dispatch_action};
pub use implementer::{
    AttemptStore, AttemptStoreError, Deps, ImplementerError, PhaseContext, THE_STORE, list_paths, run_implementer,
};
pub use lifeguard::{Decision, Lifeguard, ParseFailures, canonical_hash};
pub use parse::{DropReport, Parsed};
pub use retry::{RETRY_BASE_DELAY_MS, RETRY_MAX_ATTEMPTS, RETRY_MAX_DELAY_MS, RetryPolicy, with_llm_retry};
pub use reviewer::breaks;
pub use reviewer::{
    ParseError as ReviewerParseError, REJECTION_REASONS_CAP, ReviewerDeps, ReviewerError, VERIFICATION_CAP, git_show,
    parse_verdict, read_file_contents, render_issue_summary, render_review_feedback, run_reviewer, strip_commit_header,
    tests_asked_back, truncate_diff,
};
pub use shutdown::Shutdown;
// `BundleUpdateSink` / `BundleUpdateError` were relocated to `store` per
// docs/design/2026-04-22-integrator.md (Phase 1c cross-doc reconciliation).
// Consumers should import from `store` directly: `use store::{BundleUpdateSink,
// BundleUpdateError}`. The Reviewer continues to function at the same trait
// shape under the new module path.
