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

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RuleStatus {
    /// The reviewer names a test that protects it.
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
    /// `None` when the reviewer gave no answer. `Untested` also when it named a
    /// test and `proof` is `Weak`.
    #[serde(default)]
    pub status: Option<RuleStatus>,
    /// The reviewer's reason.
    #[serde(default)]
    pub why: String,
    /// The edit that violates the rule, which the named test has to notice.
    #[serde(default)]
    pub proof: Option<BreakResult>,
}
