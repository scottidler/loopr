//! What a Work remembers of its attempts: every one that failed, for the
//! Director, and the last one that ended without a Bundle, so that the next
//! attempt can go on from it.

use serde::{Deserialize, Serialize};

use crate::cause::FailureCause;
use crate::id::BundleId;

/// One attempt of a Work that failed. Entries are added and never changed.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FailedAttempt {
    /// `Work.attempt_count` of that attempt.
    pub attempt: u32,
    /// The Bundle, when there was one.
    pub bundle_id: Option<BundleId>,
    /// The daemon process that its Implementer ran in. `None` when that is not
    /// recorded.
    pub implementer_run: Option<String>,
    pub cause: FailureCause,
    /// For people and for the Director. Capped.
    pub reason: String,
    pub changed_files: ChangedFiles,
    /// What the Director had said for this attempt.
    pub guidance: Option<Guidance>,
}

impl FailedAttempt {
    /// The changed files whose content is not what the attempt `before` left.
    /// `None` when that is not known.
    pub fn differs_from(&self, before: &Self) -> Option<Vec<&str>> {
        let (ChangedFiles::Known { files, .. }, ChangedFiles::Known { files: earlier, more }) =
            (&self.changed_files, &before.changed_files)
        else {
            return None;
        };
        let mut differing = Vec::new();
        for file in files {
            let state = match earlier.iter().find(|f| f.path == file.path) {
                Some(earlier) => &earlier.state,
                None if *more > 0 => return None,
                None => &FileState::AsInBase,
            };
            if *state != file.state {
                differing.push(file.path.as_str());
            }
        }
        Some(differing)
    }
}

/// The Work's allowed files that an attempt left different from its base, or
/// that it edited.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case", deny_unknown_fields)]
pub enum ChangedFiles {
    /// Nobody could tell. Never the same as "no edit".
    #[default]
    Unknown,
    Known {
        /// The ones that this attempt edited itself come first.
        files: Vec<ChangedFile>,
        /// How many more there were.
        more: u32,
    },
}

impl ChangedFiles {
    /// Nothing changed, and that is certain.
    pub fn none() -> Self {
        Self::Known {
            files: Vec::new(),
            more: 0,
        }
    }

    /// Whether the attempt edited an allowed file itself. Code that was carried
    /// into it does not count. `None` when that is not known.
    pub fn own_edit(&self) -> Option<bool> {
        match self {
            Self::Unknown => None,
            Self::Known { files, .. } => Some(files.iter().any(|f| f.own_edit)),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ChangedFile {
    pub path: String,
    /// Lines against the base. `None` for a file without lines, and when git
    /// could not count them.
    pub added: Option<u32>,
    pub removed: Option<u32>,
    pub state: FileState,
    /// This attempt changed it. `false` for code that was only carried into it.
    pub own_edit: bool,
}

/// What an attempt left at a path.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum FileState {
    AsInBase,
    Gone,
    /// A hash of the content and the mode.
    Content(String),
}

/// What the Director said for one attempt.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Guidance {
    pub start: RetryStart,
    pub text: String,
}

/// What an attempt starts from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum RetryStart {
    /// The code of the earlier attempts.
    Continue,
    /// The branch of the Plan alone.
    Clean,
}

/// The last attempt of a Work that ended without a Bundle. A Bundle of a later
/// attempt does not clear it: the attempt number in the branch names says which
/// of the two is newer.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct UnfinishedAttempt {
    /// The branch of that attempt.
    pub branch_name: String,
    /// Why it ended, as the next attempt reads it: capped, and with foreign
    /// text indented.
    pub reason: String,
    /// The newest changes that an attempt without a Bundle made. They can be
    /// older than this attempt, so they have a branch name of their own. `None`
    /// when no such attempt changed anything that could be kept.
    pub changes: Option<UnfinishedChanges>,
}

/// The changes of one attempt that ended without a Bundle, committed as
/// `base_commit..head_commit`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct UnfinishedChanges {
    /// The branch of the attempt that made them.
    pub branch_name: String,
    pub base_commit: String,
    /// `None` when that attempt put everything back to the base.
    pub head_commit: Option<String>,
}

#[cfg(test)]
mod tests;
