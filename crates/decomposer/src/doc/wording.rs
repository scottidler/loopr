//! What the words of a planning doc say, where no heading and no label does.

mod approved;

use crate::section::words;

/// "Zero code" is how a planning doc calls a spike. A plain "no code" can also
/// stand in a phase that changes only a config file.
const NO_CODE: &[&str] = &[
    "builds nothing",
    "no repo code",
    "nothing committed",
    "nothing is committed",
    "nothing to build",
    "zero code",
    "zero commits",
    "zero repo code",
    "zero source code",
];
/// After "this phase", less is enough.
const NO_CODE_OF_A_PHASE: &[&str] = &["changes nothing", "has no code", "no code changes", "writes no code"];

/// Words between a person and the yes: "on the author's explicit yes".
const FILLERS: &[&str] = &["a", "an", "explicit", "prior", "recorded", "the", "written"];
const PRONOUNS: &[&str] = &["her", "his", "my", "their", "your"];
const PERSONS: &[&str] = &["author", "operator", "owner"];
/// "Needs approval", "gated on approval".
const WAITING: &[&str] = &[
    "after", "awaiting", "awaits", "for", "need", "needs", "on", "pending", "require", "requires", "until", "without",
];

/// The words that say that a phase builds nothing. They have to be a statement of
/// their own, or one about "this phase": "the zero-code phase" is not.
pub(super) fn says_no_code(text: &str) -> Option<String> {
    let text = text.replace(['*', '`', '_'], "");
    let clauses = text.split(['.', ',', ';', ':', '(', ')', '\n', '\u{2013}', '\u{2014}']);
    clauses.map(str::trim).find_map(|clause| {
        let lower = clause.to_lowercase();
        let of_phase = lower.strip_prefix("this phase ");
        if of_phase.is_some_and(|said| {
            NO_CODE
                .iter()
                .chain(NO_CODE_OF_A_PHASE)
                .any(|known| said.ends_with(known))
        }) {
            return Some(clause.to_string());
        }
        let known = NO_CODE.iter().find(|known| {
            let begins = lower.strip_prefix(*known);
            begins.is_some_and(|rest| rest.is_empty() || rest.starts_with(" in "))
                || lower.ends_with(&format!(" with {known}"))
                || lower.ends_with(&format!("- {known}"))
        });
        known.map(|_| clause.to_string())
    })
}

/// The words that say that a step waits for the yes of a person. `author` is the
/// first name of the author of the doc.
pub(super) fn waits_for_a_yes(text: &str, author: Option<&str>) -> Option<String> {
    let raw: Vec<&str> = text.split_whitespace().collect();
    let words: Vec<String> = raw
        .iter()
        .map(|w| w.trim_matches(|c: char| !c.is_alphanumeric()))
        .map(|w| w.to_lowercase().replace('\u{2019}', "'"))
        .collect();
    let is_person = |word: &str| PERSONS.contains(&word) || Some(word) == author;
    let waits = |at: usize| {
        let word = words[at].as_str();
        let before = words[..at].iter().rfind(|w| !FILLERS.contains(&w.as_str()));
        let before = before.map(String::as_str).unwrap_or_default();
        let of_person = PRONOUNS.contains(&before) || before.strip_suffix("'s").is_some_and(is_person);
        match word {
            "yes" | "ok" => of_person,
            "approval" | "go-ahead" | "sign-off" | "signoff" => {
                let mut after = words[at + 1..].iter().map(String::as_str).filter(|w| *w != "is");
                let is_wanted = after
                    .next()
                    .is_some_and(|w| matches!(w, "needed" | "pending" | "required"));
                is_wanted || of_person || before.ends_with("'s") || is_person(before) || WAITING.contains(&before)
            }
            "approves" | "signs" => is_person(before),
            // What an operator confirms can be a dialog of the program.
            "confirms" => before == "author" || Some(before) == author,
            "names" => before == "author",
            _ => false,
        }
    };
    let found = (0..words.len()).find(|at| waits(*at));
    let at = found.or_else(|| approved::waits_for_a_verb(text, author))?;
    Some(raw[at.saturating_sub(4)..(at + 3).min(raw.len())].join(" "))
}

/// "Approved by author: one paid run (2026-12-26)" at the start of a line, and what stands
/// before that line. In the middle of one, or in backticks, the words are only quoted.
pub(super) fn before_the_approval(text: &str) -> Option<&str> {
    let ends = text.char_indices().filter(|(_, c)| *c == '\n').map(|(at, _)| at + 1);
    let start = [0].into_iter().chain(ends).find(|at| is_an_approval(&text[*at..]))?;
    Some(&text[..start])
}

fn is_an_approval(text: &str) -> bool {
    let is_date = |inner: &str| {
        let inner = inner.as_bytes();
        inner.len() == 10
            && inner.iter().enumerate().all(|(at, c)| match at {
                4 | 7 => *c == b'-',
                _ => c.is_ascii_digit(),
            })
    };
    let text = text.trim_start_matches(['*', '_', ' ']);
    text.strip_prefix("Approved by author:").is_some_and(|record| {
        let mut parts = record.split('(');
        let what = parts.next().unwrap_or_default();
        !what.trim_matches(|c: char| !c.is_alphanumeric()).is_empty()
            && parts.filter_map(|p| p.split(')').next()).any(is_date)
    })
}

pub(super) fn names_open_questions(heading: &str) -> bool {
    let words = words(heading);
    let mut words = words.iter().map(String::as_str);
    let first = words.find(|w| !w.chars().all(|c| c.is_ascii_digit()));
    first == Some("open") && matches!(words.next(), Some("question" | "questions"))
}

/// "None.", "(none)", "n/a", or only a comment of the template.
pub(super) fn is_none(text: &str) -> bool {
    let mut rest = text;
    let mut shown = String::new();
    while let Some((before, comment)) = rest.split_once("<!--") {
        shown.push_str(before);
        rest = comment.split_once("-->").map_or("", |(_, after)| after);
    }
    shown.push_str(rest);
    matches!(words(&shown).join(" ").as_str(), "" | "none" | "n a")
}

/// Whether the first sentence of a status says implemented or superseded, and not
/// "not implemented yet".
pub(super) fn is_finished(status: &str) -> bool {
    let sentence = status.split(['.', ';', '(']).next().unwrap_or_default();
    let words = words(sentence);
    let finished = words.iter().position(|w| w == "implemented" || w == "superseded");
    finished.is_some_and(|at| {
        !words[..at]
            .iter()
            .any(|w| matches!(w.as_str(), "be" | "never" | "not" | "yet"))
    })
}

#[cfg(test)]
mod tests;
