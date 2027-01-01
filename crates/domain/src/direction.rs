//! What the Director says after a repair of the final audit that failed.

use serde::{Deserialize, Serialize};

use crate::amendment::ProposedChange;
use crate::audit::{Audit, AuditCheck, CheckKind};
use crate::work::Work;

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

impl Direction {
    /// Whether what is open in `audit` is still what this answer is about. An answer that
    /// is not is void, while nothing has come of it.
    pub fn is_about_what_is_open(&self, audit: &Audit) -> bool {
        let findings = audit.numbered_open_findings().map(|(number, _)| number);
        let red: Vec<RedCheck> = audit.red_checks().map(RedCheck::from).collect();
        // The config can have them in another order now.
        let same_checks = red.len() == self.red_checks.len() && red.iter().all(|c| self.red_checks.contains(c));
        findings.eq(self.findings.iter().copied()) && same_checks
    }
}

/// The Works of a Plan that repair one of `audits`, merged or given up, in the order in which
/// they were ordered: by the round of the audit, then by the answer that ordered them. The
/// store lists Works by their last change.
pub fn repairs<'a>(audits: &[Audit], works: &'a [Work]) -> Vec<&'a Work> {
    let round = |work: &Work| audits.iter().find(|a| Some(&a.id) == work.fixes_audit.as_ref());
    let mut repairs: Vec<&Work> = works.iter().filter(|w| w.fixes_audit.is_some()).collect();
    repairs.sort_by_key(|work| (round(work).map(|audit| audit.round), work.direction));
    repairs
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
    /// The plan itself is the cause.
    Design {
        /// What has to be decided.
        question: String,
        /// The new text of items of the plan. Empty in an answer from before them, and when
        /// no new text of the items that are there removes the cause.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        changes: Vec<ProposedChange>,
        /// What shows that the plan as it is cannot hold. Empty without a change.
        #[serde(default, skip_serializing_if = "String::is_empty")]
        proof: String,
    },
    /// No repair and no question would help.
    GiveUp,
}

#[cfg(test)]
mod tests;
