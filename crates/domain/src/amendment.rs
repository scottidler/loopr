//! A change to the text of a Plan: what it changes, who wrote it, and who let it through.

use serde::{Deserialize, Serialize};

use crate::id::AuditId;

/// New words for one item, as the Director or the author gives them.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ProposedChange {
    /// The number of the item in the numbered plan.
    pub item: usize,
    /// Without the mark of a bullet and without the number of a numbered entry.
    pub text: String,
}

/// The mark that `line` begins with, without the blank behind it: of a bullet, such as "-", or
/// of a numbered entry, such as "3.".
pub fn entry_mark(line: &str) -> Option<&str> {
    let digits = line.len() - line.trim_start_matches(|c: char| c.is_ascii_digit()).len();
    match (digits, line[digits..].chars().next()?) {
        (0, '-' | '*' | '+') | (1..=9, '.' | ')') => {}
        _ => return None,
    }
    let (mark, rest) = line.split_at(digits + 1);
    (rest.is_empty() || rest.starts_with(char::is_whitespace)).then_some(mark)
}

/// The words of one item before and after a change. Both are the text of the item as the plan
/// is read, so a numbered entry has its number in them. Code copies `was` from the plan.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Change {
    pub item: usize,
    pub was: String,
    pub now: String,
}

/// Who wrote a change.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum AmendedBy {
    Director,
    Author,
}

/// Who let it through.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum AppliedBy {
    Loopr,
    Author,
}

/// What one reviewer says about a change.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ReviewerCheck {
    /// A model id, or `codex`.
    pub model: String,
    pub check: AmendmentCheck,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case", deny_unknown_fields)]
pub enum AmendmentCheck {
    /// Every protected item still holds and promises the same.
    Keeps,
    /// These protected items do not.
    Changes {
        items: Vec<usize>,
        why: String,
    },
    /// It was asked and gave no answer that counts. That is no doubt about a promise.
    NoAnswer {
        why: String,
    },
    NotAsked {
        why: String,
    },
}

/// One or more changes with one proof. They are applied together or not at all.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Amendment {
    pub changes: Vec<Change>,
    /// Why the plan is the cause, or the reason that the author gave.
    pub proof: String,
    pub by: AmendedBy,
    /// The audit and the place in `Audit.directions` that it came from. `None` for a doc of
    /// the author.
    pub audit: Option<AuditId>,
    pub direction: Option<usize>,
    /// The commit that the audit saw.
    pub tip: Option<String>,
    /// How many amendments were applied when it was written. It is about that text and about
    /// no later one.
    pub after: usize,
    /// The changed items that only the author may change.
    pub protected: Vec<usize>,
    pub checks: Vec<ReviewerCheck>,
    /// Both are `None` while it waits.
    pub applied_at: Option<i64>,
    pub applied_by: Option<AppliedBy>,
}

#[cfg(test)]
mod tests;
