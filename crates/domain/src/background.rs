use serde::{Deserialize, Serialize};

/// An item of the plan that no Work owns.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BackgroundItem {
    /// Counts from 1 over the whole plan. Not a line number.
    pub number: usize,
    /// The plan's own words.
    pub text: String,
    /// The headings above it, outermost first, without the title of the plan.
    pub headings: Vec<String>,
    /// The lead-ins and parent bullets above it, outermost first. "a cache"
    /// says nothing without its "Never build these:".
    #[serde(default)]
    pub context: Vec<String>,
    /// Why the decomposer gave it to no Work.
    pub reason: String,
    /// It binds the whole plan: an acceptance criterion, or a goal, a non-goal or a
    /// decision of a planning doc that asks for no work. No review of a Work checks it.
    #[serde(default)]
    pub checked_by_no_work: bool,
}
