//! Which headings begin a phase or an operator step.

use crate::section::{first_word, is_an_alternative, is_intent_heading, section_named, words};

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Mark {
    /// "Phase 3: ...", with the "3".
    Phase(String),
    /// "Operator step 2: ...", "Operator steps". The number can be missing.
    Step(Option<String>),
}

/// The first word of a section that only talks about phases. Its text still
/// belongs to the doc as a whole.
const WITHOUT_PHASES: &[&str] = &[
    "alternative",
    "alternatives",
    "appendix",
    "background",
    "open",
    "reference",
    "references",
    "rejected",
    "risk",
    "risks",
    "testing",
];

const PLAN_WORDS: &[&str] = &["implementation", "phases"];

/// Whether the phases under these headings, outermost first, are only talked
/// about. The innermost heading that says something about it decides:
/// "Implementation Plan" can stand one level too deep, under the goals.
pub(super) fn holds_no_phases<'a>(headings: impl DoubleEndedIterator<Item = &'a str>) -> bool {
    let says = |heading: &str| {
        if first_word(heading).is_some_and(|w| WITHOUT_PHASES.contains(&w.as_str()))
            || section_named(heading).is_some()
            || is_intent_heading(heading)
        {
            return Some(true);
        }
        names_a_plan(heading).then_some(false)
    };
    headings.rev().find_map(says).unwrap_or(false)
}

/// "Implementation Plan", "Phases".
pub(crate) fn names_a_plan(heading: &str) -> bool {
    words(heading).iter().any(|w| PLAN_WORDS.contains(&w.as_str()))
}

/// Whether what stands under this heading was only considered, or is told somewhere else.
pub(super) fn is_not_chosen(heading: &str) -> bool {
    let is_known = |word: String| matches!(word.as_str(), "appendix" | "reference" | "references" | "rejected");
    is_an_alternative(heading) || first_word(heading).is_some_and(is_known)
}

/// "Operator steps", the heading over all of them.
pub(super) fn names_the_steps(heading: &str) -> bool {
    let heading = plain(heading);
    after_word(&heading, &["operator"]).is_some_and(|rest| after_word(rest, &["steps"]).is_some())
}

/// What `text`, a heading or the text of an item, begins. The number has to be
/// followed by a mark such as ":" or by nothing: "Phase 0 results" is no phase.
pub(super) fn mark_of(text: &str) -> Option<Mark> {
    let text = plain(text);
    if let Some(rest) = after_word(&text, &["phase"]) {
        let (id, rest) = split_id(rest)?;
        return ends_a_name(rest).then(|| Mark::Phase(id.to_string()));
    }
    let rest = after_word(&text, &["operator"])?;
    let rest = after_word(rest, &["steps", "step"])?;
    let (id, rest) = match split_id(rest) {
        Some((id, rest)) => (Some(id.to_string()), rest),
        None => (None, rest),
    };
    let goes_on = after_word(rest, &["after", "before"]).is_some();
    (goes_on || ends_a_name(rest)).then_some(Mark::Step(id))
}

/// "Phase 1 and 2: ...", "Phase 5 + Phase 6: ...", "Phases 12 to 30: ...".
pub(super) fn names_several_phases(heading: &str) -> bool {
    let heading = plain(heading);
    if after_word(&heading, &["phases"]).is_some_and(|rest| split_id(rest).is_some()) {
        return true;
    }
    let next = after_word(&heading, &["phase"]).and_then(split_id);
    next.is_some_and(|(_, rest)| {
        let word = rest.split_whitespace().next().unwrap_or_default();
        matches!(word, "&" | "+" | "/" | "and" | "to")
    })
}

/// Without the marks of Markdown and a number in front: "3.2 **Phase 1:** x".
fn plain(text: &str) -> String {
    let text = text.replace(['*', '`'], "");
    text.trim_start_matches(|c: char| !c.is_alphabetic()).to_string()
}

fn after_word<'a>(text: &'a str, words: &[&str]) -> Option<&'a str> {
    let end = text.find(|c: char| !c.is_alphanumeric()).unwrap_or(text.len());
    let word = text[..end].to_lowercase();
    words.contains(&word.as_str()).then(|| text[end..].trim_start())
}

/// "3", "0b", "5.1", "9c-image", "A", "B2" or "IV" at the start of `text`.
pub(crate) fn split_id(text: &str) -> Option<(&str, &str)> {
    let goes_on = |rest: &str| {
        let mut chars = rest.chars();
        match chars.next() {
            Some('.' | '-') => chars.next().is_some_and(char::is_alphanumeric),
            Some(c) => c.is_alphanumeric(),
            None => false,
        }
    };
    let ends = text.char_indices().map(|(at, _)| at).chain([text.len()]);
    let end = ends.into_iter().find(|at| !goes_on(&text[*at..]))?;
    let (id, rest) = text.split_at(end);
    let letters = id.chars().take_while(char::is_ascii_uppercase).count();
    let is_lettered = (1..=3).contains(&letters) && id[letters..].chars().all(|c| c.is_ascii_digit());
    (id.starts_with(|c: char| c.is_ascii_digit()) || is_lettered).then_some((id, rest))
}

/// Whether a name can end before `rest`: ": title", "- title", "(a remark)".
fn ends_a_name(rest: &str) -> bool {
    let rest = rest.trim_start();
    rest.is_empty() || rest.starts_with([':', '.', ',', '-', '\u{2013}', '\u{2014}', '('])
}

#[cfg(test)]
mod tests;
