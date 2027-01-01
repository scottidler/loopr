//! `IntegrationError`: the typed failure surface of `integrate`.
//!
//! Variants are grouped by pipeline position:
//! - pre-flight: NoBundles, MultiBundleNotSupported, BundleNotAccepted,
//!   WorkNotFound, PlanBundleMismatch, NotCurrentAttempt, IntegrationBranchMissing,
//!   RecordsInGit
//! - git sequence: BranchMoved, EmptyBranch, ConflictStructural, ConflictRetryable, Git
//! - commit: Store, Update, Transition
//! - wrappers: Io
//!
//! The Stage 8 wiring capstone MUST retry on `Update(Stale)` by re-
//! enqueueing the `Integrating` Bundle (see "Wiring retry contract for
//! Integrating" in docs/design/2026-04-22-integrator.md).

use std::path::PathBuf;

use domain::{BundleStatus, WorkStatus};
use store::{BundleUpdateError, StoreError};
use worktree::InGit;

#[derive(Debug, thiserror::Error)]
pub enum IntegrationError {
    #[error("no bundles supplied")]
    NoBundles,

    #[error("multi-bundle ticks not supported in first gate: received {count} bundles")]
    MultiBundleNotSupported { count: usize },

    #[error("bundle {bundle_id} is not Accepted (current: {current:?})")]
    BundleNotAccepted { bundle_id: String, current: BundleStatus },

    #[error("work {work_id} not found for bundle {bundle_id}")]
    WorkNotFound { bundle_id: String, work_id: String },

    #[error("bundle {bundle_id} belongs to plan {work_plan_id}, not plan {plan_id}")]
    PlanBundleMismatch {
        bundle_id: String,
        work_plan_id: String,
        plan_id: String,
    },

    #[error(
        "bundle {bundle_id} ({branch}) is not from the current attempt of work {work_id}, \
         which is {work_status} on attempt {attempt_count}"
    )]
    NotCurrentAttempt {
        bundle_id: String,
        branch: String,
        work_id: String,
        attempt_count: u32,
        work_status: WorkStatus,
    },

    #[error("integration branch {branch} does not exist")]
    IntegrationBranchMissing { branch: String },

    /// No merge of this call is left, and no Bundle has failed: each one is as it
    /// was, or `Integrating` when it was found right before a merge. No retry
    /// helps before git has let go of the records.
    #[error("{}", found.explain(target, "loopr merges nothing"))]
    RecordsInGit { target: PathBuf, found: InGit },

    #[error("working tree is dirty; refusing to integrate onto {branch}")]
    DirtyWorkingTree { branch: String },

    #[error("bundle branch {branch} (bundle {bundle_id}) is at {found}, and the reviewed commit is {reviewed}")]
    BranchMoved {
        bundle_id: String,
        branch: String,
        reviewed: String,
        found: String,
    },

    #[error("bundle branch {branch} (bundle {bundle_id}) has no commits beyond merge base")]
    EmptyBranch { bundle_id: String, branch: String },

    #[error(
        "structural merge conflict for bundle {bundle_id}: paths {files:?} overlap with peer bundles {peer_bundle_ids:?}"
    )]
    ConflictStructural {
        bundle_id: String,
        files: Vec<String>,
        peer_bundle_ids: Vec<String>,
    },

    #[error("retryable merge conflict for bundle {bundle_id} on branch {branch}: {stderr}")]
    ConflictRetryable {
        bundle_id: String,
        branch: String,
        stderr: String,
    },

    #[error("git operation failed: {0}")]
    Git(String),

    #[error("io error: {0}")]
    Io(#[from] std::io::Error),

    #[error("store error: {0}")]
    Store(#[from] StoreError),

    #[error("bundle update failed: {0}")]
    Update(#[from] BundleUpdateError),

    #[error("fsm transition rejected: {0}")]
    Transition(String),

    #[error("tick construction failed: {0}")]
    TickConstruction(#[from] domain::TickError),

    #[error("validation command failed: `{command}` exited {exit_code:?}\n{log}")]
    ValidationFailed {
        command: String,
        exit_code: Option<i32>,
        log: String,
    },

    #[error(
        "validation failed on already-merged (crash-recovery) content: `{command}` exited {exit_code:?}; \
         the merge commits are durable on the integration branch and were NOT rolled back, and the \
         bundles were NOT marked IntegrationFailed (that would diverge from git)\n{log}"
    )]
    ValidationFailedAfterAdopt {
        command: String,
        exit_code: Option<i32>,
        log: String,
    },
}

impl IntegrationError {
    /// The name of the variant for the records. Two failures are compared by it,
    /// because most texts contain an id. No wildcard: a new error needs a name.
    pub fn kind(&self) -> &'static str {
        match self {
            Self::NoBundles => "no-bundles",
            Self::MultiBundleNotSupported { .. } => "multi-bundle-not-supported",
            Self::BundleNotAccepted { .. } => "bundle-not-accepted",
            Self::WorkNotFound { .. } => "work-not-found",
            Self::PlanBundleMismatch { .. } => "plan-bundle-mismatch",
            Self::NotCurrentAttempt { .. } => "not-current-attempt",
            Self::IntegrationBranchMissing { .. } => "integration-branch-missing",
            Self::RecordsInGit { .. } => "records-in-git",
            Self::DirtyWorkingTree { .. } => "dirty-working-tree",
            Self::BranchMoved { .. } => "branch-moved",
            Self::EmptyBranch { .. } => "empty-branch",
            Self::ConflictStructural { .. } => "conflict-structural",
            Self::ConflictRetryable { .. } => "conflict-retryable",
            Self::Git(_) => "git",
            Self::Io(_) => "io",
            Self::Store(_) => "store",
            Self::Update(_) => "update",
            Self::Transition(_) => "transition",
            Self::TickConstruction(_) => "tick-construction",
            Self::ValidationFailed { .. } => VALIDATION_FAILED,
            Self::ValidationFailedAfterAdopt { .. } => "validation-failed-after-adopt",
        }
    }
}

/// The `kind` of a red validation, which the check runs show on their own.
pub const VALIDATION_FAILED: &str = "validation-failed";

#[cfg(test)]
mod tests;
