//! A change to the text of a Plan as a person reads it.

use serde::{Deserialize, Serialize};

use domain::Change;

/// One change to the plan. Somebody decides about these words, so all of them are there.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ShownAmendment {
    /// Counts from 1 over all changes of the Plan, the oldest first.
    pub number: usize,
    /// Whether it is applied, waits or is void, and why.
    pub state: String,
    /// Who wrote it.
    pub by: String,
    /// The old and the new words of each item.
    pub changes: Vec<Change>,
    /// What shows that the plan could not stay, or the reason of the author.
    pub proof: String,
    /// What each reviewer of it has said, one line each. Empty when nobody was asked.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub checks: Vec<String>,
}
