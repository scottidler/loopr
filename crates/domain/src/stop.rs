//! When the Director may order no further attempt of a Blocked Work. The
//! operator still can.

use std::fmt;

use crate::attempt::FailedAttempt;
use crate::cause::FailureCause;
use crate::work::Work;

/// Why another attempt would not help. `Display` is the reason for people.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NoRetry {
    /// The numbers of the last two attempts that failed.
    SameFailure {
        first: u32,
        second: u32,
    },
    OperatorAbort,
    DependencyGaveUp,
    /// Whether the Work may change a file. Only the operator closes it: `Work::open_questions`.
    OpenQuestion(String),
}

impl fmt::Display for NoRetry {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::SameFailure { first, second } => write!(f, "attempts {first} and {second} failed the same way"),
            Self::OperatorAbort => f.write_str("the operator stopped this Work"),
            Self::DependencyGaveUp => f.write_str("a Work that this one needs was given up"),
            Self::OpenQuestion(question) => write!(f, "the operator has not answered this yet: {question}"),
        }
    }
}

impl Work {
    /// Why the Director may not order another attempt. It says something only
    /// while the Work is `Blocked`.
    ///
    /// An `interrupted` attempt is passed over: a restart says nothing about it.
    pub fn no_retry(&self) -> Option<NoRetry> {
        if let Some(question) = self.open_question() {
            return Some(NoRetry::OpenQuestion(question));
        }
        match self.blocked_cause {
            Some(FailureCause::OperatorAbort) => return Some(NoRetry::OperatorAbort),
            Some(FailureCause::DependencyGaveUp) => return Some(NoRetry::DependencyGaveUp),
            _ => {}
        }
        let mut newest = self
            .failed_attempts
            .iter()
            .rev()
            .filter(|a| a.cause != FailureCause::Interrupted);
        let (last, before) = (newest.next()?, newest.next()?);
        last.failed_like(before).then_some(NoRetry::SameFailure {
            first: before.attempt,
            second: last.attempt,
        })
    }
}

impl FailedAttempt {
    /// Whether another attempt after these two would only fail like them. Texts
    /// are not compared: most contain an id. Two rejections never count, because
    /// a red check twice can be progress.
    fn failed_like(&self, other: &Self) -> bool {
        let no_edit = |a: &Self| a.changed_files.own_edit() == Some(false);
        // No wildcard: a new cause has to decide.
        self.cause == other.cause
            && match &self.cause {
                FailureCause::AskedForHelp
                | FailureCause::RoundsUsedUp { .. }
                | FailureCause::NoToolUsed
                | FailureCause::ActionRepeated { .. }
                | FailureCause::RepliesCutOff { .. }
                | FailureCause::ToolsFailed { .. }
                | FailureCause::ModelRefused
                | FailureCause::NothingToPropose => no_edit(self) && no_edit(other),
                // An unknown kind is equal to another unknown one, and says nothing.
                FailureCause::IntegrationFailed { kind, validated } => kind.is_some() && *validated == Some(false),
                FailureCause::Environment { .. } => true,
                FailureCause::ChangesRequested
                | FailureCause::Rejected
                | FailureCause::ReviewerGaveUp
                | FailureCause::OutOfScope
                | FailureCause::CostCap
                | FailureCause::LlmError
                | FailureCause::GitError
                | FailureCause::Crashed
                | FailureCause::Interrupted
                | FailureCause::OperatorAbort
                | FailureCause::DependencyGaveUp => false,
            }
    }
}

#[cfg(test)]
mod tests;
