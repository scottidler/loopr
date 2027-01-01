//! What in a planning doc is for no Work, whatever a model says about it.

use std::collections::BTreeMap;

use crate::copy::headings_below_title;
use crate::items::{ItemKind, PlanItem};
use crate::label::label_value;
use crate::section::{Section, first_word, is_an_alternative, is_intent, is_observed, section_named, section_of};

use super::heading::{Mark, mark_of};
use super::{Place, PlanDoc, wording};

const OBSERVED: &str = "it says what was observed, and nothing has to be built for it";

const INTENT: &str = "it says what the plan is for, and nothing has to be built for it";

const ABOUT_THE_DOC: &[&str] = &[
    "author",
    "authors",
    "branch",
    "closes",
    "companion to",
    "crates touched",
    "created",
    "date",
    "design doc",
    "implementation notes",
    "implemented in",
    "jira",
    "owner",
    "panel rounds",
    "parent",
    "parent plan",
    "related",
    "repo",
    "repos",
    "review",
    "review panel",
    "review passes",
    "review passes completed",
    "reviewed",
    "reviewer",
    "reviewers",
    "session",
    "shipped in",
    "sibling",
    "status",
    "superseded by",
    "supersedes",
    "target",
    "ticket",
    "tracking",
    "updated",
    "version",
];

impl PlanDoc {
    /// The items that no Work gets, with the reason: the operator steps, the notes of
    /// the phases, what was observed, the Intent, alternatives, references and the head of the doc.
    pub(crate) fn background(&self) -> BTreeMap<usize, String> {
        let mut background = BTreeMap::new();
        for step in &self.operator_steps {
            let when = match step.place {
                Place::BeforeTheFirstPhase => "before the first phase",
                Place::AfterTheLastPhase => "after the last phase",
            };
            let reason = format!("a person does it {when}: {}", step.title);
            background.extend(step.items.iter().map(|number| (*number, reason.clone())));
        }
        for number in self.phases.iter().flat_map(|phase| &phase.notes) {
            let item = &self.items[number - 1];
            let reason = if is_observed(item) {
                OBSERVED
            } else if wording::before_the_approval(&item.text).is_some() {
                "a yes that the author has given"
            } else {
                "it says something about the phase, and nothing has to be built for it"
            };
            background.insert(*number, reason.to_string());
        }
        let in_a_phase = |number: &usize| self.phases.iter().any(|phase| phase.holds(*number));
        for item in &self.items {
            if !background.contains_key(&item.number)
                && !in_a_phase(&item.number)
                && let Some(reason) = self.reason_of(item)
            {
                background.insert(item.number, reason.to_string());
            }
        }
        background
    }

    /// For an item about the whole doc.
    fn reason_of(&self, item: &PlanItem) -> Option<&'static str> {
        let headings = headings_below_title(item, &self.items);
        // An empty section is a heading and nothing else.
        let own = (item.kind == ItemKind::Heading).then_some(&item.text);
        let above = || headings.iter().map(|h| &h.text).chain(own);
        let under = |is_meant: fn(&str) -> bool| above().any(|text| is_meant(text));
        if is_observed(item) {
            Some(OBSERVED)
        } else if is_intent(item, &self.items) {
            Some(INTENT)
        } else if matches!(
            section_of(item, &self.items),
            Some((Section::Rules | Section::Decisions, _))
        ) {
            None
        } else if under(|heading| matches!(mark_of(heading), Some(Mark::Step(_)))) {
            Some("it is about the operator steps")
        } else if under(is_an_alternative) {
            Some("an alternative that was not chosen")
        } else if under(names_references) {
            Some("a reference")
        } else if under(wording::names_open_questions) {
            Some("there is no open question")
        } else if own.is_some_and(|heading| section_named(heading).is_some()) {
            Some("a heading without a text")
        } else if headings.is_empty() && item.text.lines().all(is_about_the_doc) {
            Some("it is about the doc itself")
        } else {
            None
        }
    }
}

fn names_references(heading: &str) -> bool {
    first_word(heading).is_some_and(|word| matches!(word.as_str(), "reference" | "references"))
}

/// "status": a label that the head of a doc can have.
pub(crate) fn is_doc_label(label: &str) -> bool {
    ABOUT_THE_DOC.contains(&label)
}

/// "**Status:** Draft" at the top of the doc. With another label the line can ask for
/// something: "**Goal:** Never log secrets".
fn is_about_the_doc(line: &str) -> bool {
    let label = label_value(line).filter(|_| line.starts_with("**"));
    label.is_some_and(|(label, _)| is_doc_label(&label))
}
