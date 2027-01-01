//! When the Director may order no further attempt of a Blocked Work. The
//! operator still can. And when loopr gives up the repair of an audit.

use std::fmt;

use crate::attempt::FailedAttempt;
use crate::cause::FailureCause;
use crate::work::{Work, WorkStatus};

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

/// Why loopr gives up the repair of an audit instead of another attempt. The Director is
/// asked on the audit then, with all findings and all earlier repairs. `Display` is the
/// reason for people.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum GivenUp {
    /// So many that the limit is reached.
    AttemptsUsedUp(u32),
    /// The numbers of the last two attempts that failed.
    SameFailure {
        first: u32,
        second: u32,
    },
    ImplementerAskedForHelp,
    /// The Director that runs while the Plan is built, with its words.
    DirectorAskedForHelp(String),
}

impl fmt::Display for GivenUp {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::AttemptsUsedUp(1) => f.write_str("its only attempt is used up"),
            Self::AttemptsUsedUp(attempts) => write!(f, "its {attempts} attempts are used up"),
            Self::SameFailure { first, second } => write!(f, "attempts {first} and {second} failed the same way"),
            Self::ImplementerAskedForHelp => f.write_str("its Implementer asked for help"),
            Self::DirectorAskedForHelp(why) => {
                write!(f, "it was the only open Work, and the Director asked for help: {why}")
            }
        }
    }
}

impl GivenUp {
    /// The repair that a call for help of the running Director gives up: the only open
    /// Work of the Plan, when it waits for its next attempt.
    pub fn by_the_director(works: &[Work], reason: &str) -> Option<(Work, Self)> {
        let mut open = works.iter().filter(|w| !w.status.is_terminal());
        let (only, None) = (open.next()?, open.next()) else {
            return None;
        };
        only.is_a_failed_repair()
            .then(|| (only.clone(), Self::DirectorAskedForHelp(reason.to_string())))
    }
}

impl Work {
    /// It repairs an audit and is `Blocked`, for a reason that is about the attempt.
    fn is_a_failed_repair(&self) -> bool {
        let is_about_the_attempt = self
            .blocked_cause
            .as_ref()
            .is_none_or(FailureCause::is_about_the_attempt);
        self.fixes_audit.is_some() && self.status == WorkStatus::Blocked && is_about_the_attempt
    }

    /// Why loopr gives this repair up now. `None` for every other Work, and for a repair
    /// whose last attempt failed for a reason that says nothing about it, also when that
    /// was the last allowed one.
    pub fn given_up(&self, max_attempts: u32) -> Option<GivenUp> {
        if !self.is_a_failed_repair() {
            return None;
        }
        if self.attempt_count >= max_attempts {
            return Some(GivenUp::AttemptsUsedUp(self.attempt_count));
        }
        match self.no_retry() {
            Some(NoRetry::SameFailure { first, second }) => Some(GivenUp::SameFailure { first, second }),
            _ if self.blocked_cause == Some(FailureCause::AskedForHelp) => Some(GivenUp::ImplementerAskedForHelp),
            _ => None,
        }
    }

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
