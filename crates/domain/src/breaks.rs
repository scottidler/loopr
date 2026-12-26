//! What a review records of the breaks it applied: edits that each remove the
//! behaviour one new test is about.

use serde::{Deserialize, Serialize};

/// One break, and what came of it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BreakResult {
    /// With its modules, classes or suites.
    pub test: String,
    /// `None` when loopr cannot read the tests of that language, so that the
    /// name is only what the reviewer says.
    #[serde(default)]
    pub test_file: Option<String>,
    /// What the test is there to protect. Empty when no break was named.
    #[serde(default)]
    pub behaviour: String,
    /// The file that was broken.
    #[serde(default)]
    pub file: String,
    #[serde(default)]
    pub old: String,
    #[serde(default)]
    pub new: String,
    pub outcome: BreakOutcome,
    /// Why the outcome is `Unclear`, or why a `Weak` was not run again.
    #[serde(default)]
    pub reason: Option<String>,
    /// Why the reviewer withdrew it: no test can catch this edit, because the
    /// code that it removes does nothing. Only a `Weak` one has it.
    #[serde(default)]
    pub withdrawn: Option<String>,
    /// Whether this break turned the accept into `ChangeRequested`. A `Weak`
    /// one does not when it was withdrawn, or was green for the first time in
    /// the last attempt. `None` on a row from before the field: read it with
    /// `Review::blocked`.
    #[serde(default)]
    pub blocking: Option<bool>,
    /// Empty when nothing ran.
    #[serde(default)]
    pub checks: Vec<BreakCheck>,
    /// Of the first check that failed, or of the last one when none did.
    #[serde(default)]
    pub output_tail: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum BreakOutcome {
    /// A check failed in the named test.
    Caught,
    /// Every check passed without the behaviour.
    Weak,
    /// The break says nothing about the test.
    Unclear,
}

/// A configured check that ran on the broken code. Not a `CheckRun`: the accept
/// gate reads a nonzero one of those as a failure, and here it is wanted.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BreakCheck {
    pub command: String,
    /// `None` when the check gave no verdict.
    pub exit_code: Option<i32>,
}
