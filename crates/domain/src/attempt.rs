//! What a Work remembers of an attempt that ended without a Bundle, so that
//! the next attempt can go on from it.

use serde::{Deserialize, Serialize};

/// The last attempt of a Work that ended without a Bundle. A Bundle of a later
/// attempt does not clear it: the attempt number in the branch names says which
/// of the two is newer.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct UnfinishedAttempt {
    /// The branch of that attempt.
    pub branch_name: String,
    /// Why it ended, as the next attempt reads it: capped, and with foreign
    /// text indented.
    pub reason: String,
    /// The newest changes that an attempt without a Bundle made. They can be
    /// older than this attempt, so they have a branch name of their own. `None`
    /// when no such attempt changed anything that could be kept.
    pub changes: Option<UnfinishedChanges>,
}

/// The changes of one attempt that ended without a Bundle, committed as
/// `base_commit..head_commit`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct UnfinishedChanges {
    /// The branch of the attempt that made them.
    pub branch_name: String,
    pub base_commit: String,
    /// `None` when that attempt put everything back to the base.
    pub head_commit: Option<String>,
}
