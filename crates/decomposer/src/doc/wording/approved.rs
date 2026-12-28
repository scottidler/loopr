//! "Do not start until approved by the author": a sentence that waits for a person with a
//! verb. "Approved" also says what a program does and what has happened, so the verb alone
//! says nothing: the sentence has to make something wait for it, and for whom.

use super::{FILLERS, PERSONS, PRONOUNS};

/// What follows has to be true first.
const CUES: &[&str] = &["after", "before", "if", "once", "unless", "until", "when", "without"];
/// The ones that hold something up.
const HOLDING_CUES: &[&str] = &["before", "unless", "until", "without"];
/// A sentence that begins with one of these is an order to wait: "Do not start until ...".
const ORDERS_TO_WAIT: &[&str] = &[
    "blocked", "do", "don't", "hold", "never", "no", "not", "nothing", "pause", "stop", "wait",
];
/// Between "until" and the verb: "until the whole list has been approved".
const REACH: usize = 6;
const ADVERBS: &[&str] = &["all", "also", "both", "explicitly", "finally", "first", "personally"];
const BE: &[&str] = &["are", "be", "been", "being", "get", "gets", "is", "was", "were"];
const HAVE: &[&str] = &["had", "has", "have"];
const OBLIGED: &[&str] = &["must", "shall", "should"];
/// "has to", "needs to".
const OBLIGED_WITH_TO: &[&str] = &["has", "have", "need", "needs"];
const RELATIVE: &[&str] = &["that", "which", "who", "whose"];
const SPEAKERS: &[&str] = &["he", "i", "she", "you"];

struct Word<'a> {
    raw: &'a str,
    lower: String,
}

impl Word<'_> {
    fn is_in(&self, words: &[&str]) -> bool {
        words.contains(&self.lower.as_str())
    }

    /// "Anna", and neither "GitHub" nor "CI". The caller knows whether an article is before it.
    fn is_a_name(&self) -> bool {
        let mut letters = self.raw.trim_matches(|c: char| !c.is_alphanumeric()).chars();
        letters.next().is_some_and(char::is_uppercase)
            && letters.next().is_some_and(char::is_lowercase)
            && letters.all(|c| c.is_lowercase() || c == '-')
    }
}

/// The place of the verb in the words of `text`.
pub(super) fn waits_for_a_verb(text: &str, author: Option<&str>) -> Option<usize> {
    let words: Vec<Word> = text
        .split_whitespace()
        .map(|raw| {
            let lower = raw.trim_matches(|c: char| !c.is_alphanumeric()).to_lowercase();
            Word {
                raw,
                lower: lower.replace('\u{2019}', "'"),
            }
        })
        .collect();
    let mut begin = 0;
    for part in words.split_inclusive(|word| ends_a_sentence(word.raw)) {
        let sentence = Sentence { words: part, author };
        if let Some(at) = (0..part.len()).find(|at| sentence.waits_at(*at)) {
            return Some(begin + at);
        }
        begin += part.len();
    }
    None
}

fn ends_a_sentence(raw: &str) -> bool {
    let end = raw.trim_end_matches(['*', '_', '`', '"', '\'', ')']);
    end.ends_with(['.', ';', ':', '?', '!'])
}

struct Sentence<'a> {
    words: &'a [Word<'a>],
    author: Option<&'a str>,
}

enum Verb {
    /// "approved", which can be the passive.
    Participle {
        len: usize,
    },
    Finite,
}

impl Sentence<'_> {
    fn waits_at(&self, at: usize) -> bool {
        match self.verb(at) {
            Some(Verb::Participle { len }) => self.is_passive(at, at + len) || self.is_active(at, true),
            Some(Verb::Finite) => self.is_active(at, false),
            None => false,
        }
    }

    fn verb(&self, at: usize) -> Option<Verb> {
        let next = self.words.get(at + 1);
        let is_off = next.is_some_and(|word| word.lower == "off");
        // In backticks it is the value of a field.
        let word = &self.words[at];
        if word.raw.contains('`') {
            return None;
        }
        match word.lower.as_str() {
            "approved" | "signed-off" => Some(Verb::Participle { len: 1 }),
            "signed" if is_off => Some(Verb::Participle { len: 2 }),
            "approve" | "approves" => Some(Verb::Finite),
            "sign" | "signs" if is_off => Some(Verb::Finite),
            "say" | "says" | "said" | "give" | "gives" | "gave" | "given" => {
                let mut said = self.words[at + 1..].iter();
                let said = said.find(|word| !word.is_in(FILLERS) && !word.is_in(PRONOUNS))?;
                let is_yes = said.is_in(&["approval", "go", "go-ahead", "ok", "okay", "sign-off", "yes"]);
                is_yes.then_some(Verb::Finite)
            }
            _ => None,
        }
    }

    /// "until it has been approved by Anna". `end` is behind the verb.
    fn is_passive(&self, at: usize, end: usize) -> bool {
        let before = self.back_over(at, ADVERBS);
        let front = self.back_over(before, BE);
        let front = self.back_over(front, HAVE);
        let has_be = front < before;
        let last = self.word_before(front);
        let is_obliged = has_be && (last.is_some_and(|w| w.is_in(OBLIGED)) || self.ends_in_has_to(front));
        let cue = match has_be {
            true => self.cue_before(front),
            false => last.filter(|w| w.is_in(CUES)),
        };
        if self.names_a_person_after(end) {
            let is_whole = has_be || before == 0;
            let is_due_before = is_whole && self.words[end..].iter().any(|w| w.lower == "before");
            return is_obliged || cue.is_some() || is_due_before;
        }
        // Without a person it can be about the program, unless it orders to wait.
        cue.is_some_and(|w| w.is_in(HOLDING_CUES)) && self.orders_to_wait()
    }

    /// "until the author has approved it".
    fn is_active(&self, at: usize, is_participle: bool) -> bool {
        let before = self.back_over(at, ADVERBS);
        if self.ends_in_has_to(before) {
            return self.person_before(before - 2).is_some();
        }
        if self.word_before(before).is_some_and(|w| w.is_in(OBLIGED)) {
            return self.person_before(before - 1).is_some();
        }
        let subject = self.back_over(before, HAVE);
        if let Some(front) = self.person_before(subject) {
            return self.word_before(front).is_some_and(|w| w.is_in(CUES));
        }
        let is_a_speaker = self.word_before(subject).is_some_and(|w| w.is_in(SPEAKERS));
        if is_a_speaker {
            return self.word_before(subject - 1).is_some_and(|w| w.is_in(HOLDING_CUES));
        }
        let cue = self.cue_before(subject).is_some_and(|w| w.is_in(HOLDING_CUES));
        is_participle && subject < before && cue && self.orders_to_wait()
    }

    fn orders_to_wait(&self) -> bool {
        let first = self.words.iter().find(|word| !word.lower.is_empty());
        first.is_some_and(|word| word.is_in(ORDERS_TO_WAIT))
    }

    fn word_before(&self, at: usize) -> Option<&Word<'_>> {
        at.checked_sub(1).map(|at| &self.words[at])
    }

    /// The place in front of all `words` that end at `at`.
    fn back_over(&self, at: usize, words: &[&str]) -> usize {
        let others = self.words[..at].iter().rposition(|word| !word.is_in(words));
        others.map_or(0, |other| other + 1)
    }

    fn ends_in_has_to(&self, at: usize) -> bool {
        at >= 2 && self.words[at - 1].lower == "to" && self.words[at - 2].is_in(OBLIGED_WITH_TO)
    }

    /// "until the whole list" before `at`, but not the list "that" is approved.
    fn cue_before(&self, at: usize) -> Option<&Word<'_>> {
        let near = self.words[at.saturating_sub(REACH)..at].iter().rev();
        let mut near = near.take_while(|word| !word.is_in(RELATIVE));
        near.find(|word| word.is_in(CUES))
    }

    /// Where the person that ends at `at` begins: "the author", "Anna Smith".
    fn person_before(&self, at: usize) -> Option<usize> {
        let last = self.word_before(at)?;
        if self.is_known(last) {
            return Some(self.back_over(at - 1, FILLERS));
        }
        let others = self.words[..at].iter().rposition(|word| !word.is_a_name());
        let begin = others.map_or(0, |other| other + 1);
        let has_an_article = self.word_before(begin).is_some_and(|word| word.is_in(FILLERS));
        (begin < at && !has_an_article).then_some(begin)
    }

    fn names_a_person_after(&self, end: usize) -> bool {
        let rest = &self.words[end..];
        let Some(by) = rest.iter().take(3).position(|word| word.lower == "by") else {
            return false;
        };
        let mut after = rest[by + 1..].iter().skip_while(|word| word.is_in(FILLERS));
        let has_an_article = rest.get(by + 1).is_some_and(|word| word.is_in(FILLERS));
        let person = after.next();
        person.is_some_and(|word| self.is_known(word) || word.lower == "me" || (!has_an_article && word.is_a_name()))
    }

    fn is_known(&self, word: &Word) -> bool {
        word.is_in(PERSONS) || Some(word.lower.as_str()) == self.author
    }
}
