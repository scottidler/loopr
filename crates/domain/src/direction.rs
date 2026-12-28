//! What the Director says after a repair of the final audit that failed.

use serde::{Deserialize, Serialize};

use crate::audit::{AuditCheck, CheckKind};

/// One answer of the Director about an audit. `Work.direction` says whether a repair was
/// ordered from it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Direction {
    /// The numbers of the findings that were open. They count from 1, as in
    /// `Audit::numbered_open_findings`.
    pub findings: Vec<usize>,
    /// The checks that were red.
    pub red_checks: Vec<RedCheck>,
    /// Why the last repair failed.
    pub cause: String,
    pub answer: DirectionAnswer,
}

/// A configured check, without what it printed.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RedCheck {
    pub kind: CheckKind,
    pub command: String,
}

impl From<&AuditCheck> for RedCheck {
    fn from(check: &AuditCheck) -> Self {
        Self {
            kind: check.kind,
            command: check.command.clone(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case", deny_unknown_fields)]
pub enum DirectionAnswer {
    /// One more repair.
    Repair {
        /// For its Implementer.
        guidance: String,
        /// What it may change beside the files of the last repair.
        files: Vec<String>,
    },
    /// The plan itself is the cause, and the operator has to answer this.
    Design { question: String },
    /// No repair and no question would help.
    GiveUp,
}
