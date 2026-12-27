//! Requests for a file that is not on the list of a Work, and their answers.

use serde::{Deserialize, Serialize};

use crate::scope::scope_allows;
use crate::work::Work;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum FileAnswer {
    Allow,
    Refuse,
    /// The operator has to say it. See [`Work::open_questions`].
    Ask,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum AnsweredBy {
    /// Without a model: the path is one that no answer can allow.
    Code,
    Director,
    Operator,
}

/// What the Director says about a goal, a non-goal or a decision that names the file.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FileSentence {
    /// Its number in the planning doc.
    pub number: usize,
    /// The words of the doc.
    pub text: String,
    /// It speaks against a change of the file. Then the answer is no `allow`.
    pub forbids: bool,
    pub why: String,
}

/// One file of a request, with its answer. On `Work.file_requests`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FileRequest {
    /// The attempt that asked, or the last one before the operator's word.
    pub attempt: u32,
    /// The number of the call of the tool on this Work, from 1. Entries of one call share
    /// it. `None` for a file that the operator added.
    #[serde(default)]
    pub call: Option<u32>,
    pub path: String,
    /// What the Implementer needs the file for. `None` when it did not ask.
    #[serde(default)]
    pub reason: Option<String>,
    /// What fails or stays undone without the file, says the Implementer.
    #[serde(default)]
    pub without_it: Option<String>,
    pub answer: FileAnswer,
    /// The reason of an `allow`, the guidance of a `refuse`, the question of an `ask`.
    pub answer_text: String,
    pub answered_by: AnsweredBy,
    /// Unix time in milliseconds.
    pub answered_at: i64,
    /// The task or the criterion of the phase that an `allow` of the Director serves.
    #[serde(default)]
    pub serves: Option<String>,
    /// Each goal, non-goal and decision that names the file or a folder above it. Empty
    /// when the Director was not asked.
    #[serde(default)]
    pub sentences: Vec<FileSentence>,
    /// Other words of the doc that speak against the change, as the Director quotes them.
    #[serde(default)]
    pub against: Option<String>,
}

impl Work {
    /// The files that were added after the decomposition, with who said so and why.
    pub fn added_files(&self) -> impl Iterator<Item = &FileRequest> {
        let allowed = |request: &&FileRequest| request.answer == FileAnswer::Allow;
        self.file_requests.iter().filter(allowed)
    }

    /// The questions of the current attempt that the operator has not answered. Another
    /// attempt closes them all, and a file that is allowed by now closes its own.
    pub fn open_questions(&self) -> impl Iterator<Item = &FileRequest> {
        self.file_requests.iter().filter(|request| {
            request.answer == FileAnswer::Ask
                && request.attempt == self.attempt_count
                && !scope_allows(&self.files, &request.path)
        })
    }

    /// The open questions as one text, a line per file.
    pub fn open_question(&self) -> Option<String> {
        let lines: Vec<String> = self
            .open_questions()
            .map(|request| format!("`{}`: {}", request.path, request.answer_text))
            .collect();
        (!lines.is_empty()).then(|| lines.join("\n"))
    }
}

#[cfg(test)]
mod tests;
