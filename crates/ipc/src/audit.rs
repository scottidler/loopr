//! A final audit as a person reads it: the verdict first, then what blocks.

use serde::{Deserialize, Serialize};

use domain::{AuditCheck, AuditId, WorkId};

/// One round of the final audit of a Plan. An empty list is left out.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ShownAudit {
    /// Whether it passed, whether it was a full one, and what is in the way.
    pub verdict: String,
    pub audit_id: AuditId,
    pub round: u32,
    /// The audited commit.
    pub commit: String,
    /// Why it is worth less than a full audit.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub degraded: Vec<String>,
    /// The findings that keep the Plan from completing.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub blocking: Vec<ShownFinding>,
    /// Nobody can overrule them.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub red_checks: Vec<AuditCheck>,
    /// Proven, but nobody has said yet whether the plan demands them.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub unanswered: Vec<ShownFinding>,
    /// The Work that repairs what blocks.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub repaired_by: Option<WorkId>,
    /// Found in an earlier round. Their proofs hold now.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub repaired: Vec<ShownFinding>,
    /// Overruled by the operator.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub dismissed: Vec<ShownFinding>,
    /// They do not block.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub only_recorded: Vec<ShownFinding>,
    /// The sentences of the plan that nobody looked at, one line each.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub not_looked_at: Vec<String>,
    /// Who did what, how it ended and what it cost, one line each.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub reviewers: Vec<String>,
    /// The configured checks that passed.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub green_checks: Vec<String>,
    /// What a configured check said before it ran again, or before the config changed.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub earlier_checks: Vec<String>,
    /// Why it was cut short, once per time.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub interruptions: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ShownFinding {
    /// `loopr audit dismiss` takes it, together with `audit_id`.
    pub number: usize,
    pub defect: String,
    /// The sentence of the plan that it breaks, with its number.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub breaks: Option<String>,
    /// Why it is where it stands.
    pub why: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub found_by: Option<String>,
    /// The files that its reviewer wants to see changed.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub files: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub proof: Option<ShownProof>,
    /// The command that overrules it, when that is possible.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dismiss: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ShownProof {
    /// What it said on the code from before the Plan.
    pub old: String,
    /// The same on the merged branch.
    pub new: String,
    pub start_command: String,
    /// A long one has a gap, which says so.
    pub script: String,
    /// What the first run on the merged branch printed.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub output: String,
}
