//! A final audit as a person reads it: the verdict first, then what blocks.

use serde::{Deserialize, Serialize};

use domain::{AuditCheck, AuditId, ProposedChange, WorkId};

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
    /// The Works that were ordered to repair what blocks, the oldest first.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub repaired_by: Vec<WorkId>,
    /// What the Director said after a repair that failed, the oldest first.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub directions: Vec<ShownDirection>,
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

/// One answer of the Director about an audit.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ShownDirection {
    /// From 1.
    pub number: usize,
    /// What it decided, and what became of that when no Work came of it.
    pub decided: String,
    /// Why the last repair has failed, in the words of the model.
    pub cause: String,
    /// What the Implementer of the next repair is told.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub guidance: Option<String>,
    /// What that repair may change beside the files of the one before.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub files: Vec<String>,
    /// What the operator has to answer.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub question: Option<String>,
    /// The new text that it gives items of the plan, whole.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub changes: Vec<ProposedChange>,
    /// What shows that the plan as it is cannot hold, whole.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub proof: Option<String>,
    /// The repair that was ordered from this answer.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub work: Option<WorkId>,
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
