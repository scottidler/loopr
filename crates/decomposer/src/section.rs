//! Which items of the plan bind, by the heading or lead-in above them: goals and
//! non-goals, decisions, and the acceptance criteria of the whole plan. What stands
//! under an Intent heading says what the plan is for, and never binds.

use crate::copy::{headings_below_title, path};
use crate::doc::names_a_plan;
use crate::items::{ItemKind, PlanItem};

const GOAL_WORDS: &[&str] = &["goal", "goals", "nongoal", "nongoals"];
const DECISION_WORDS: &[&str] = &["decision", "decisions"];
const CRITERION_WORDS: &[&str] = &["criterion", "criteria"];
const INTENT_WORD: &str = "intent";

/// Any other word can turn the meaning around: "Alternatives to this decision",
/// "Open decisions". Such a heading does not count.
const QUALIFIERS: &[&str] = &[
    "and",
    "architectural",
    "architecture",
    "design",
    "explicit",
    "final",
    "important",
    "key",
    "log",
    "made",
    "main",
    "non",
    "of",
    "or",
    "our",
    "out",
    "phase",
    "plan",
    "primary",
    "product",
    "project",
    "record",
    "records",
    "resolved",
    "scope",
    "secondary",
    "taken",
    "technical",
    "the",
    "this",
];

/// "After the install", "after release": what a branch cannot show.
const AFTER_THE_BRANCH: &[&str] = &[
    "deploy",
    "deploying",
    "deployment",
    "install",
    "installation",
    "installing",
    "merge",
    "merging",
    "release",
    "releasing",
    "rollout",
    "shipping",
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Section {
    /// Goals and non-goals.
    Rules,
    Decisions,
    AcceptanceCriteria,
}

/// What a heading or lead-in says about the items under it.
pub(crate) fn section_named(heading: &str) -> Option<Section> {
    let words = words(heading);
    let has = |known: &[&str]| words.iter().any(|w| known.contains(&w.as_str()));
    let names_criteria = has(&["acceptance"]) && has(CRITERION_WORDS);
    let is_known = |word: &String| {
        let word = word.as_str();
        [GOAL_WORDS, DECISION_WORDS, QUALIFIERS]
            .iter()
            .any(|known| known.contains(&word))
            || word.chars().all(|c| c.is_ascii_digit())
            || (names_criteria && (word == "acceptance" || CRITERION_WORDS.contains(&word)))
    };
    if !words.iter().all(is_known) {
        return None;
    }
    if has(GOAL_WORDS) {
        Some(Section::Rules)
    } else if has(DECISION_WORDS) {
        Some(Section::Decisions)
    } else {
        names_criteria.then_some(Section::AcceptanceCriteria)
    }
}

/// "Intent", "The Intent of this plan": that word, and otherwise only qualifiers.
pub(crate) fn is_intent_heading(heading: &str) -> bool {
    let words = words(heading);
    let is_known = |word: &String| {
        word == INTENT_WORD || QUALIFIERS.contains(&word.as_str()) || word.chars().all(|c| c.is_ascii_digit())
    };
    words.iter().any(|w| w == INTENT_WORD) && words.iter().all(is_known)
}

/// "Intent and Goals": such a heading does not say which of both its items are.
pub(crate) fn is_mixed_intent(heading: &str) -> bool {
    let words = words(heading);
    let names_another = words.iter().any(|word| {
        [GOAL_WORDS, DECISION_WORDS, CRITERION_WORDS]
            .iter()
            .any(|known| known.contains(&word.as_str()))
    });
    names_another && words.iter().any(|w| w == INTENT_WORD)
}

/// Whether `item` stands under an Intent heading, or is an Intent heading without a text.
/// As in [`section_of`], the innermost lead-in or heading that says something decides: goals
/// under an Intent are goals. A heading of the implementation plan ends the Intent too, also
/// when it stands one level too deep: the tasks under it are to be built.
pub(crate) fn is_intent(item: &PlanItem, items: &[PlanItem]) -> bool {
    if item.context.iter().any(|text| section_named(text).is_some()) {
        return false;
    }
    let own = (item.kind == ItemKind::Heading).then_some(item.text.as_str());
    let above = headings_below_title(item, items).iter().map(|h| h.text.as_str());
    let innermost_first = own.into_iter().chain(above.rev());
    let says = |heading: &str| {
        if is_intent_heading(heading) {
            Some(true)
        } else {
            (section_named(heading).is_some() || names_a_plan(heading)).then_some(false)
        }
    };
    innermost_first.filter_map(says).next().unwrap_or(false)
}

/// The section of `item`, with its name and what stands below that: the
/// innermost heading or lead-in decides. The title of the plan does not count. At the
/// head of the plan, with nothing above it, "**Goal:** ..." says it itself. What was
/// observed binds nobody, wherever it stands, and neither does what is under an Intent
/// heading, or an alternative under "Resolved Decisions".
pub(crate) fn section_of(item: &PlanItem, items: &[PlanItem]) -> Option<(Section, String)> {
    let headings = headings_below_title(item, items);
    if is_observed(item) || is_intent(item, items) {
        return None;
    }
    let depth = headings.len();
    let headings = headings.iter().map(|h| h.text.as_str());
    let mut above: Vec<&str> = headings.chain(item.context.iter().map(String::as_str)).collect();
    if above.is_empty() && item.text.starts_with("**") {
        above.extend(item.text.split_once(':').map(|(label, _)| label.trim_matches('*')));
    }
    let is_named = |(at, text): &(usize, &&str)| !(*at < depth && is_an_alternative(text));
    let sections = above.iter().enumerate().rev().take_while(is_named);
    let (at, section) = sections
        .filter_map(|(at, text)| Some((at, section_named(text)?)))
        .next()?;
    Some((section, path(above[at..].iter().copied())))
}

/// Whether `item` says what stays as it is, or what nobody builds. "Goals and Non-Goals" does
/// not say which of both its items are.
pub(crate) fn is_non_goal(item: &PlanItem, items: &[PlanItem]) -> bool {
    let Some((Section::Rules, place)) = section_of(item, items) else {
        return false;
    };
    let words = words(place.split(" > ").next().unwrap_or_default());
    let is_goal = |word: &str| matches!(word, "goal" | "goals");
    let mut goals = words
        .iter()
        .enumerate()
        .filter(|(_, word)| GOAL_WORDS.contains(&word.as_str()));
    let is_negated = |(at, word): (usize, &String)| !is_goal(word) || (at > 0 && words[at - 1] == "non");
    goals.all(is_negated)
}

/// "Alternative 2: Buy one", "3. Alternatives Considered".
pub(crate) fn is_an_alternative(heading: &str) -> bool {
    first_word(heading).is_some_and(|word| matches!(word.as_str(), "alternative" | "alternatives"))
}

/// Whether an item under acceptance criteria may be background: it says what was
/// seen before the work, or what only a person or time can show, after the
/// branch is done. What stands below such an item may too.
pub(crate) fn is_beyond_a_work(criterion: &PlanItem) -> bool {
    criterion
        .context
        .iter()
        .chain([&criterion.text])
        .any(|text| is_observation(text) || is_for_later(text) || is_about_an_operator_step(text))
}

/// "Operator steps 1, 2 and 4 pass", "All operator steps pass". A criterion of
/// the program can have the words too: "It refuses an operator step in between".
fn is_about_an_operator_step(text: &str) -> bool {
    let words = words(text);
    let mut words = words.iter().map(String::as_str);
    let first = words.find(|word| !matches!(*word, "all" | "each" | "every" | "of" | "the"));
    let (step, next) = (words.next(), words.next());
    first == Some("operator")
        && matches!(step, Some("step" | "steps"))
        && next.is_some_and(|word| word.starts_with(|c: char| c.is_ascii_digit()) || matches!(word, "pass" | "passes"))
}

/// Whether `item`, or something it stands under, says what was seen before the
/// work. Nobody has to build or to check that.
pub(crate) fn is_observed(item: &PlanItem) -> bool {
    item.context.iter().chain([&item.text]).any(|text| is_observation(text))
}

/// "Observed on main: 3 tests fail.", also with a place or a date before the
/// colon: "Observed on main (2026-12-26): ...", "Observed after Phase 3: ...".
pub(crate) fn is_observation(text: &str) -> bool {
    let Some(label) = text.split_once(':').map(|(label, _)| words(label)) else {
        return false;
    };
    label.first().is_some_and(|word| word == "observed")
        && label.get(1).is_none_or(|word| {
            word.starts_with(|c: char| c.is_ascii_digit())
                || matches!(word.as_str(), "after" | "at" | "before" | "in" | "live" | "now" | "on")
        })
}

fn is_for_later(text: &str) -> bool {
    let words = words(text);
    let comes_after = |at: usize| {
        let mut rest = words[at + 1..].iter().map(String::as_str);
        let next = rest.next().filter(|w| !matches!(*w, "a" | "an" | "each" | "the"));
        next.or_else(|| rest.next())
            .is_some_and(|w| AFTER_THE_BRANCH.contains(&w))
    };
    (0..words.len()).any(|at| words[at] == "after" && comes_after(at))
}

/// The first word that is no number.
pub(crate) fn first_word(text: &str) -> Option<String> {
    let mut words = words(text).into_iter();
    words.find(|w| !w.chars().all(|c| c.is_ascii_digit()))
}

pub(crate) fn words(text: &str) -> Vec<String> {
    let text = text.to_lowercase();
    let words = text.split(|c: char| !c.is_alphanumeric());
    words.filter(|w| !w.is_empty()).map(str::to_string).collect()
}

#[cfg(test)]
mod tests;
