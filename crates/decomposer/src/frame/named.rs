//! Which phases a sentence says do something for an item: "built by Phase 2 under items
//! 35 and 43", "Phases 2-4 clean it". The words come from the model, so this reads only
//! what is plain. In doubt it names no phase: then the model is asked, as before.

use std::collections::BTreeSet;

use crate::doc::{DocPhase, split_id};

/// What stands right before a phase that does something: "owned by", "built in", "part of".
const BEFORE: &[&str] = &[
    "across",
    "at",
    "by",
    "for",
    "from",
    "in",
    "into",
    "of",
    "on",
    "through",
    "throughout",
    "to",
    "under",
    "via",
    "within",
];

/// What a phase does with an item that it owns, in its short form: "Phase 2 keeps it".
const DOES: &[&str] = &[
    "achieve",
    "add",
    "address",
    "build",
    "can",
    "carry",
    "change",
    "check",
    "clean",
    "close",
    "cover",
    "create",
    "define",
    "deliver",
    "do",
    "enforce",
    "ensure",
    "finish",
    "fix",
    "guarantee",
    "handle",
    "has",
    "have",
    "hold",
    "implement",
    "introduce",
    "keep",
    "make",
    "meet",
    "must",
    "own",
    "pin",
    "preserve",
    "prevent",
    "provide",
    "refuse",
    "remove",
    "replace",
    "satisfy",
    "show",
    "test",
    "will",
    "wire",
    "write",
];

/// A part of a sentence with one of these can say that the phase has nothing to do with
/// the item, that it only comes before or after, or that somebody would have to decide.
const DOUBT: &[&str] = &[
    "after",
    "ahead",
    "before",
    "beyond",
    "blocked",
    "cannot",
    "deferred",
    "depend",
    "depends",
    "dropped",
    "except",
    "exclude",
    "excluded",
    "excludes",
    "excluding",
    "exempt",
    "if",
    "independent",
    "instead",
    "neither",
    "never",
    "no",
    "nobody",
    "none",
    "nor",
    "not",
    "nothing",
    "once",
    "or",
    "out",
    "outside",
    "parked",
    "prior",
    "rather",
    "regardless",
    "rejected",
    "since",
    "skipped",
    "than",
    "unaffected",
    "unchanged",
    "unless",
    "unrelated",
    "until",
    "untouched",
    "waits",
    "without",
];

/// "Phase 3, which has no tests": it goes on about the same phase.
const GOES_ON: &[&str] = &["that", "where", "which", "who", "whose"];

/// The places in the doc of the phases that `text` says do something. Empty when it names
/// none, when it names one that the doc does not have or has twice, and when it deals
/// several out ("Phases 4 and 2 respectively").
pub(crate) fn phases_named(text: &str, phases: &[DocPhase]) -> BTreeSet<usize> {
    let text = text.replace(['*', '`', '"'], "").replace('\u{2019}', "'");
    let ids: Vec<Option<&str>> = phases.iter().map(DocPhase::id).collect();
    let mut named = BTreeSet::new();
    let mut before = true;
    if text.to_lowercase().contains("respectively") {
        return named;
    }
    for clause in clauses(&text) {
        let found = read(&clause.text, &ids);
        // "in Phase 4, Phase 10 and Phase 2" goes on with what was said before.
        if !found.is_only_a_list {
            before = found.is_plain;
        }
        let is_plain = found.is_plain;
        // "Item 21 (Phase 5) has the rule."
        let asides = clause.asides.iter().map(|aside| (read(aside, &ids), is_plain));
        for (found, counts) in [(found, before)].into_iter().chain(asides) {
            if found.is_only_a_list && !counts {
                continue;
            }
            if found.is_unknown {
                return BTreeSet::new();
            }
            named.extend(found.named);
        }
    }
    named
}

/// A part of a sentence, with what stands in brackets in it.
#[derive(Default)]
struct Clause {
    text: String,
    asides: Vec<String>,
}

fn clauses(text: &str) -> Vec<Clause> {
    let mut clauses = vec![Clause::default()];
    let mut depth = 0usize;
    let mut aside = String::new();
    for (at, c) in text.char_indices() {
        let rest = &text[at + c.len_utf8()..];
        match c {
            '(' => {
                depth += 1;
                if depth > 1 {
                    aside.push(' ');
                }
                continue;
            }
            ')' if depth > 0 => {
                depth -= 1;
                if depth == 0
                    && let Some(clause) = clauses.last_mut()
                {
                    let parts = split_clauses(&std::mem::take(&mut aside));
                    clause.asides.extend(parts);
                }
                continue;
            }
            _ if depth > 0 => {
                aside.push(c);
                continue;
            }
            _ => {}
        }
        match ends_a_clause(text, at, c, rest) {
            true => clauses.push(Clause::default()),
            false => clauses.last_mut().into_iter().for_each(|clause| clause.text.push(c)),
        }
    }
    // A bracket that nothing closes.
    clauses.extend(split_clauses(&aside).into_iter().map(|text| Clause {
        text,
        asides: Vec::new(),
    }));
    clauses
}

fn split_clauses(text: &str) -> Vec<String> {
    let mut parts = vec![String::new()];
    for (at, c) in text.char_indices() {
        match ends_a_clause(text, at, c, &text[at + c.len_utf8()..]) {
            true => parts.push(String::new()),
            false => parts.last_mut().into_iter().for_each(|part| part.push(c)),
        }
    }
    parts
}

fn ends_a_clause(text: &str, at: usize, c: char, rest: &str) -> bool {
    let is_spaced = || text[..at].ends_with(' ') && rest.starts_with(' ');
    match c {
        ';' | '\n' | '\u{2014}' => true,
        // A path, a version and a range have no space there.
        '.' | '!' | '?' => rest.is_empty() || rest.starts_with(char::is_whitespace),
        '-' | '\u{2013}' => is_spaced(),
        ' ' => rest.to_lowercase().starts_with("but "),
        ',' => {
            let next = after_a_word(rest.trim_start(), &["and"]).unwrap_or(rest.trim_start());
            let goes_on = word_at(next).is_some_and(|word| GOES_ON.contains(&word.to_lowercase().as_str()));
            !(split_id(next).is_some() || goes_on)
        }
        _ => false,
    }
}

#[derive(Default)]
struct Found {
    /// The phases that do something.
    named: BTreeSet<usize>,
    /// One of them is none of the doc, or the doc has it twice.
    is_unknown: bool,
    /// "Phase 4 and Phase 5" and no other word, so what stands around it decides.
    is_only_a_list: bool,
    /// Nothing in it casts a doubt.
    is_plain: bool,
}

fn read(clause: &str, ids: &[Option<&str>]) -> Found {
    let mut found = Found {
        is_only_a_list: true,
        is_plain: true,
        ..Default::default()
    };
    let mut rest = clause;
    let mut last_word = String::new();
    let mut only_listed = (BTreeSet::new(), false);
    while let Some(word) = next_word(&mut rest) {
        let is_plural = word.eq_ignore_ascii_case("phases");
        if (is_plural || word.eq_ignore_ascii_case("phase"))
            && let Some(list) = List::read(rest, is_plural, ids)
        {
            rest = list.rest;
            let has_its_own = rest.starts_with("'s") || rest.starts_with('\'');
            let next = rest.trim_start();
            let is_of_another_doc = after_a_word(next, &["of"]).is_some_and(|next| !is_about_this_doc(next));
            let does_something = BEFORE.contains(&last_word.as_str()) || has_its_own || does(next);
            only_listed.0.extend(&list.places);
            only_listed.1 |= list.is_unknown;
            if is_of_another_doc || list.is_unclear {
                found.is_plain = false;
            } else if list.is_unknown {
                found.is_unknown |= does_something;
            } else if does_something {
                found.named.extend(list.places);
            }
            last_word = String::new();
            continue;
        }
        let word = word.to_lowercase();
        if DOUBT.contains(&word.as_str()) || word.ends_with("n't") {
            found.is_plain = false;
        }
        found.is_only_a_list &= word == "and";
        if !matches!(word.as_str(), "all" | "both" | "each" | "the" | "this") {
            last_word = word;
        }
    }
    if found.is_only_a_list {
        (found.named, found.is_unknown) = only_listed;
    }
    if !found.is_plain {
        found.named.clear();
        found.is_unknown = false;
    }
    found
}

fn does(text: &str) -> bool {
    let mut words = text
        .split(|c: char| !c.is_alphanumeric() && c != '\'')
        .filter(|w| !w.is_empty());
    let is_beside =
        |word: &str| word.ends_with("ly") || matches!(word, "already" | "also" | "each" | "together" | "then");
    let Some(word) = words.find(|word| !is_beside(word)) else {
        return false;
    };
    let word = word.to_lowercase();
    let bare = |ending: &str| word.strip_suffix(ending).is_some_and(|bare| DOES.contains(&bare));
    let of_y = || {
        word.strip_suffix("ies")
            .is_some_and(|w| DOES.contains(&format!("{w}y").as_str()))
    };
    DOES.contains(&word.as_str()) || bare("s") || bare("es") || of_y()
}

fn is_about_this_doc(text: &str) -> bool {
    let text = after_a_word(text, &["the", "this"]).unwrap_or_default();
    after_a_word(text, &["doc", "plan"]).is_some()
}

/// The numbers behind "Phase" or "Phases".
struct List<'a> {
    places: BTreeSet<usize>,
    is_unknown: bool,
    /// "Phase 2 and 3 tests": three can be a phase or a count.
    is_unclear: bool,
    rest: &'a str,
}

impl<'a> List<'a> {
    fn read(text: &'a str, is_plural: bool, ids: &[Option<&str>]) -> Option<Self> {
        let mut list = Self {
            places: BTreeSet::new(),
            is_unknown: false,
            is_unclear: false,
            rest: text,
        };
        let start = text.strip_prefix(char::is_whitespace)?.trim_start();
        let mut last = list.take(start, ids)?;
        loop {
            let behind = list.rest.trim_start();
            let Some((joins_a_range, next)) = joined(behind) else {
                break;
            };
            let named = after_a_word(next, &["phase", "phases"]);
            let Some(place) = list.take(named.unwrap_or(next), ids) else {
                break;
            };
            let is_a_word = behind.starts_with(|c: char| c.is_alphabetic() || c == ',');
            list.is_unclear |= is_a_word && !is_plural && named.is_none();
            if joins_a_range {
                match (last, place) {
                    (Some(first), Some(end)) if first < end => list.places.extend(first..=end),
                    _ => list.is_unknown = true,
                }
            }
            last = place;
        }
        Some(list)
    }

    /// Takes the phase or the range at the start of `text`: `None` when none is there, and
    /// `Some(None)` when the doc does not have it.
    fn take(&mut self, text: &'a str, ids: &[Option<&str>]) -> Option<Option<usize>> {
        let (id, rest) = split_id(text).or_else(|| {
            // "C-D" is no id as a whole.
            let (first, _) = split_id(text.split_once('-')?.0)?;
            text.split_at_checked(first.len())
        })?;
        let place_of = |id: &str| {
            let is_same = |known: &&Option<&str>| known.is_some_and(|known| known.eq_ignore_ascii_case(id));
            let place = ids.iter().position(|known| is_same(&known));
            place.filter(|_| ids.iter().filter(is_same).count() == 1)
        };
        let place = place_of(id);
        // "API", "A few": only a number has to be a phase.
        if place.is_none() && !id.starts_with(|c: char| c.is_ascii_digit()) {
            return None;
        }
        self.rest = rest;
        // "2-4" is read as one id, because "9c-image" is one.
        let ends = id
            .split_once('-')
            .map(|(first, last)| (place_of(first), place_of(last)));
        let place = match (place, ends) {
            (None, Some((Some(first), Some(last)))) if first < last => {
                self.places.extend(first..=last);
                Some(last)
            }
            _ => place,
        };
        self.places.extend(place);
        self.is_unknown |= place.is_none();
        Some(place)
    }
}

/// What joins two phases at the start of `text`, whether that makes a range, and the text
/// behind it.
fn joined(text: &str) -> Option<(bool, &str)> {
    if let Some(rest) = text.strip_prefix(['-', '\u{2013}']) {
        return Some((true, rest.trim_start()));
    }
    if let Some(rest) = text.strip_prefix(['&', '/', '+']) {
        return Some((false, rest.trim_start()));
    }
    if let Some(rest) = after_a_word(text, &["to", "through"]) {
        return Some((true, rest));
    }
    let rest = text.strip_prefix(',').map(str::trim_start);
    let and = after_a_word(rest.unwrap_or(text), &["and"]);
    and.or(rest).map(|rest| (false, rest))
}

fn word_at(text: &str) -> Option<&str> {
    let end = text
        .find(|c: char| !c.is_alphanumeric() && c != '\'')
        .unwrap_or(text.len());
    (end > 0).then(|| &text[..end])
}

fn after_a_word<'a>(text: &'a str, words: &[&str]) -> Option<&'a str> {
    let word = word_at(text)?;
    let is_known = words.contains(&word.to_lowercase().as_str());
    is_known.then(|| text[word.len()..].trim_start())
}

/// Takes the next word out of `text`. "it's" and "don't" are one.
fn next_word<'a>(text: &mut &'a str) -> Option<&'a str> {
    let start = text.find(char::is_alphanumeric)?;
    let word = word_at(&text[start..])?;
    *text = &text[start + word.len()..];
    Some(word)
}

/// The labels in `text`, such as "B4", "D1" or "AC2". "B1-B3" has three.
pub(crate) fn labels(text: &str) -> BTreeSet<String> {
    let mut found = BTreeSet::new();
    let mut last: Option<(&str, u8)> = None;
    let mut rest = text;
    loop {
        let behind = rest;
        let Some(word) = next_word(&mut rest) else { break };
        let between = &behind[..behind.len() - rest.len() - word.len()];
        let label = label_of(word);
        if let Some((letters, number)) = label {
            let is_range = matches!(between.trim(), "-" | "\u{2013}");
            let first = last.filter(|(known, first)| is_range && *known == letters && *first < number);
            let numbers = first.map_or(number, |(_, first)| first)..=number;
            found.extend(numbers.map(|number| format!("{letters}{number}")));
        }
        last = label;
    }
    found
}

fn label_of(word: &str) -> Option<(&str, u8)> {
    let digits = word.find(|c: char| c.is_ascii_digit())?;
    let (letters, number) = word.split_at(digits);
    let is_short = (1..=3).contains(&letters.len()) && number.len() <= 2;
    let is_label = is_short && letters.chars().all(|c| c.is_ascii_uppercase());
    number.parse().ok().filter(|_| is_label).map(|number| (letters, number))
}

#[cfg(test)]
mod tests;
