//! What an attempt at a phase of a planning doc knows of the doc.

use domain::{DocSentence, Work};
use tools::path::is_named_in;

/// Only an attempt that has one can ask the Director for more files: in a Plan from a doc
/// one Work runs at a time, so nobody else changes the file meanwhile.
#[derive(Debug, Clone)]
pub struct PhaseContext {
    /// `agents.director.model`.
    pub director_model: String,
    /// `agents.director.max-request-chars`.
    pub max_request_chars: usize,
    /// The planning doc.
    pub doc: String,
    /// The same with `[N]` in front of each item.
    pub numbered: String,
    /// Every item. `[N]` is `sentences[N - 1]`.
    pub sentences: Vec<DocSentence>,
    /// The other phases, as they were when the attempt started.
    pub others: Vec<Work>,
}

impl PhaseContext {
    /// The items that `work` builds. Its goals, non-goals and decisions say how.
    pub(super) fn tasks_of(&self, work: &Work) -> Vec<&DocSentence> {
        let is_task = |s: &&DocSentence| !s.is_rule && work.plan_requirements.contains(&s.number);
        self.sentences.iter().filter(is_task).collect()
    }

    /// The sentences that name `path` or a folder above it, in their own words or in the
    /// headings and lead-ins that they stand under.
    pub(super) fn sentences_about(&self, path: &str) -> Vec<&DocSentence> {
        let names = |s: &&DocSentence| is_named_in(&s.text, path) || is_named_in(&s.place, path);
        self.sentences.iter().filter(names).collect()
    }
}
