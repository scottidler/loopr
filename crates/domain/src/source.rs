//! A planning doc as the source of a Plan, and what became of the paths it names.

use serde::{Deserialize, Serialize};

/// What loopr read from the planning doc of a Plan when it was created. The text of
/// the doc is `Plan.goal`, so a file that changes afterwards has no effect.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SourceDoc {
    pub title: String,
    /// The name of the target repo: "org/name", or only the name. A phase for
    /// another repo is refused.
    pub repo: String,
    /// In the order in which they are built.
    pub phases: Vec<SourcePhase>,
    /// What a person does before the first phase.
    #[serde(default)]
    pub steps_before: Vec<String>,
    /// What a person does after the last phase.
    #[serde(default)]
    pub steps_after: Vec<String>,
}

/// A phase of the doc. It is built by the Work with this title.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SourcePhase {
    pub heading: String,
    /// The value of its `Model:` line. It is only shown and chooses no model.
    #[serde(default)]
    pub model: Option<String>,
}

/// One numbered item of a planning doc, for the question whether it speaks about a file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DocSentence {
    /// `[N]` in the numbered doc.
    pub number: usize,
    /// The headings and the lead-ins above it, outermost first.
    pub place: String,
    pub text: String,
    /// It is a goal, a non-goal or a decision.
    pub is_rule: bool,
}

/// What a Work may do with a path that its phase names.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum PathUse {
    /// It is in `Work.files`.
    Change,
    /// The Work needs it and leaves it as it is.
    Read,
    /// The doc only mentions it.
    Example,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SortedPath {
    pub path: String,
    #[serde(rename = "use")]
    pub purpose: PathUse,
}
