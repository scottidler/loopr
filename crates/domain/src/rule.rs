//! The goals and non-goals of the plan, and what a review says about their
//! tests.

use serde::{Deserialize, Serialize};

use crate::BreakResult;

/// A goal or non-goal of the plan that a Work owns.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PlanRule {
    /// The number of the plan item. Counts from 1 over the whole plan.
    pub number: usize,
    /// The plan's own words, on one line.
    pub text: String,
    /// The heading or lead-in that makes it a goal or a non-goal, then the ones
    /// below it: "Non-Goals", "Non-Goals > Never build these:".
    pub heading: String,
}

/// Why a phase of a planning doc owns a goal or a non-goal.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RuleItems {
    /// [`PlanRule::number`].
    pub rule: usize,
    /// The tasks and success criteria of the phase that do something for it, or that could
    /// break it. The model named them, and code checked that they are of this phase.
    pub items: Vec<PhaseItem>,
}

/// A task or a success criterion of a phase.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PhaseItem {
    /// The number of the plan item.
    pub number: usize,
    /// The plan's own words, on one line.
    pub text: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RuleStatus {
    /// The named test failed when an edit violated the rule. What the reviewer
    /// only says is no `Tested`.
    Tested,
    /// The program could violate it, and no test would notice.
    Untested,
    /// No test of this Work can show it.
    NotTestable,
}

/// What one review found out about a rule. It never decides the verdict.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RuleResult {
    pub rule: PlanRule,
    /// `None` when nothing is shown: `why` or `proof` says what is missing.
    /// `Untested` also when the reviewer named a test and `proof` is `Weak`.
    #[serde(default)]
    pub status: Option<RuleStatus>,
    /// The reviewer's reason, or why there is no status.
    #[serde(default)]
    pub why: String,
    /// The edit that violates the rule, which the named test has to notice.
    #[serde(default)]
    pub proof: Option<BreakResult>,
}
