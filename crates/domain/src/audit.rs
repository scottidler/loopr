//! `Audit`: one round of the final audit, which compares the merged branch of a
//! Plan with its plan.

use serde::{Deserialize, Serialize};

use derive::Record;

use crate::id::{AuditId, PlanId, now_millis};

/// Persisted at `<target>/.loopr/taskstore/audits.jsonl` via the `Record`
/// derive.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Record)]
#[serde(deny_unknown_fields)]
pub struct Audit {
    pub id: AuditId,
    #[record(indexed)]
    pub plan_id: PlanId,
    pub updated_at: i64,
    pub created_at: i64,
    /// Counts from 1 within the Plan.
    pub round: u32,
    /// The commit that the Plan started from. `None` for a Plan from before
    /// `Plan.base_commit`.
    #[serde(default)]
    pub base_commit: Option<String>,
    /// The audited commit: the tip of the Plan's branch when the audit began.
    /// It is `base_commit` when no Work needed a change.
    pub head_commit: String,
    /// Why it was cut short, once per time, oldest first.
    #[serde(default)]
    pub interruptions: Vec<String>,
    /// `None` until the audit is finished.
    #[serde(default)]
    pub outcome: Option<AuditOutcome>,
    #[serde(default)]
    pub findings: Vec<AuditFinding>,
}

/// How a finished audit ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum AuditOutcome {
    /// No reviewer looked at the branch.
    Skipped,
    /// The reviewers looked at it. What they found is in `Audit.findings`.
    Reviewed,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AuditFinding {
    pub defect: String,
    /// The Plan cannot complete with it, unless it is dismissed.
    pub blocking: bool,
    /// Why the operator overruled it.
    #[serde(default)]
    pub dismissed: Option<String>,
}

impl Audit {
    pub fn new(plan_id: PlanId, round: u32, base_commit: Option<String>, head_commit: String) -> Self {
        let now = now_millis();
        Self {
            id: AuditId::new(),
            plan_id,
            updated_at: now,
            created_at: now,
            round,
            base_commit,
            head_commit,
            interruptions: Vec::new(),
            outcome: None,
            findings: Vec::new(),
        }
    }

    /// The findings that keep the Plan from completing.
    pub fn open_findings(&self) -> impl Iterator<Item = &AuditFinding> {
        self.findings.iter().filter(|f| f.blocking && f.dismissed.is_none())
    }

    /// Whether the Plan may complete with `tip` as the last commit of its
    /// branch: this audit is finished, looked at that commit, and has no open
    /// finding.
    pub fn allows_completion_at(&self, tip: &str) -> bool {
        self.outcome.is_some() && self.head_commit == tip && self.open_findings().next().is_none()
    }
}

#[cfg(test)]
mod tests;
