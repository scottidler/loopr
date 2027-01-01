//! `FailureCause`: why a Work is blocked, or why one of its attempts failed.

use serde::{Deserialize, Serialize};
use strum::Display;

/// A closed set. The names in a variant are what makes two failures the same:
/// an equal cause is the same way to fail at the same limit, tool or check. The
/// text for people is beside it, in `Work.blocked_reason` or
/// `FailedAttempt.reason`.
///
/// `Display` is the name alone, in the spelling of the stored form.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Display)]
#[serde(rename_all = "kebab-case", deny_unknown_fields)]
#[strum(serialize_all = "kebab-case")]
pub enum FailureCause {
    ChangesRequested,
    Rejected,
    /// The review ended without a verdict.
    ReviewerGaveUp,
    IntegrationFailed {
        /// The name of the integration error. `None` when no record has it, so
        /// two of them are not known to be the same.
        kind: Option<String>,
        /// Whether a validation command had run for this Bundle. `None` when
        /// that is not known.
        validated: Option<bool>,
    },
    /// The implementer called `need_help`.
    AskedForHelp,
    RoundsUsedUp {
        limit: u32,
    },
    /// The model stopped several times in a row without a tool.
    NoToolUsed,
    ActionRepeated {
        tool: String,
    },
    RepliesCutOff {
        /// Its name, and its number when it has one.
        limit: String,
    },
    ToolsFailed {
        /// The last one that failed itself. One that was skipped after it is not
        /// named.
        tool: String,
    },
    ModelRefused,
    /// The commits of the attempt make no change against the base.
    NothingToPropose,
    /// The branch has commits outside of the Work's files.
    OutOfScope,
    CostCap,
    LlmError,
    GitError,
    /// Something on this machine that the attempt needs did not work.
    Environment {
        /// The check, or the part of loopr, that could not run.
        check: String,
    },
    /// The code of an agent panicked.
    Crashed,
    /// The attempt went away without an end, as after a restart.
    Interrupted,
    /// The operator stopped the attempt.
    OperatorAbort,
    /// A Work that this one needs was given up.
    DependencyGaveUp,
}

/// The kinds of a failed integration that come from git, the disk, the store or the
/// working tree of the target, as `integrator::IntegrationError::kind` names them.
const NOT_ABOUT_THE_BUNDLE: [&str; 5] = ["git", "io", "store", "update", "dirty-working-tree"];

impl FailureCause {
    pub fn environment(check: impl Into<String>) -> Self {
        Self::Environment { check: check.into() }
    }

    /// Whether it ends an attempt that belongs into `Work.failed_attempts`. An
    /// order of the operator and a dependency say nothing about the attempt.
    pub fn is_failed_attempt(&self) -> bool {
        !matches!(self, Self::OperatorAbort | Self::DependencyGaveUp)
    }

    /// Whether it says something about what the attempt did. The others come from the
    /// machine, the model, the money or the operator, and the next attempt can go well
    /// without a change of the order.
    pub fn is_about_the_attempt(&self) -> bool {
        // No wildcard: a new cause has to decide.
        match self {
            Self::ChangesRequested
            | Self::Rejected
            | Self::ReviewerGaveUp
            | Self::AskedForHelp
            | Self::RoundsUsedUp { .. }
            | Self::NoToolUsed
            | Self::ActionRepeated { .. }
            | Self::RepliesCutOff { .. }
            | Self::ToolsFailed { .. }
            | Self::NothingToPropose
            | Self::OutOfScope => true,
            // An unknown kind is from an end that was written down halfway, and it can be
            // the machine.
            Self::IntegrationFailed { kind, .. } => kind
                .as_deref()
                .is_some_and(|kind| !NOT_ABOUT_THE_BUNDLE.contains(&kind)),
            Self::ModelRefused
            | Self::CostCap
            | Self::LlmError
            | Self::GitError
            | Self::Environment { .. }
            | Self::Crashed
            | Self::Interrupted
            | Self::OperatorAbort
            | Self::DependencyGaveUp => false,
        }
    }
}

#[cfg(test)]
mod tests;
