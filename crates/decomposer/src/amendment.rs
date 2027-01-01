//! What a change to a plan is, and who may make it. A change gives one item new words and
//! never moves, adds or removes one, so every stored number keeps its meaning. No I/O.
//!
//! [`apply`] and [`between`] trust nothing that they wrote or got: both plans are read again
//! and compared item by item.

mod protected;

use domain::{Change, ProposedChange, SourceDoc};

use crate::copy::parent_at;
use crate::doc::{PlanDoc, Refused};
use crate::items::{ItemKind, Opening, PlanItem, begins_with_a_mark, is_closed_fence, plan_items};
use crate::section::is_observation;
use protected::Reading;

pub use protected::{goals, protected};

/// A plan with changes in it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Applied {
    pub text: String,
    /// In the order of the plan.
    pub changes: Vec<Change>,
    /// What a Plan keeps of the doc beside its text, such as the titles of the operator
    /// steps, read from the new text.
    pub doc: SourceDoc,
}

/// Why a change cannot be made. Nothing was changed then.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum Fault {
    #[error("The plan as it is cannot be read: {0}")]
    Unreadable(Refused),
    #[error("The plan with the change cannot be read: {0}")]
    NewUnreadable(Refused),
    #[error("There is no change")]
    NoChange,
    #[error("The plan has no item [{0}]")]
    UnknownItem(usize),
    #[error("[{0}] is named twice. Give it one new text")]
    NamedTwice(usize),
    #[error("The new text of [{0}] is empty. An item can get other words and cannot be removed")]
    Empty(usize),
    #[error("The new text of [{0}] is the old one")]
    SameText(usize),
    #[error("[{0}] is a heading. Headings cannot be changed")]
    Heading(usize),
    #[error("The new text of [{0}] begins with the mark of a bullet or of a numbered entry. Give the words without it")]
    Mark(usize),
    #[error("The new text of [{0}] has a control character, which can hide words")]
    ControlCharacter(usize),
    #[error("The new text of [{0}] does not close its fence")]
    OpenFence(usize),
    #[error("The new text of [{0}] opens a comment (<!--) and does not close it")]
    OpenComment(usize),
    #[error("The new text of [{0}] underlines a line with = or -, and that makes a heading of it")]
    UnderlinedHeading(usize),
    #[error("[{item}] is what [{under}] stands under. Change the items under it, or bring a new plan")]
    HasItemsUnder { item: usize, under: usize },
    #[error("[{0}] would have another number in its list")]
    OtherNumber(usize),
    #[error("The plan would have {now} items, and it has {was}. The first one that differs is [{first}]")]
    OtherCount { was: usize, now: usize, first: usize },
    #[error("[{item}] would read {text:?}")]
    OtherWords { item: usize, text: String },
    #[error("[{0}] would stand in another place, or be something else, such as a table")]
    OtherPlace(usize),
    #[error("[{0}] would be something else: a promise, a criterion, a record or a label, or none of these any more")]
    OtherRow(usize),
    #[error("The phases or the operator steps would differ")]
    OtherPhases,
}

/// The text of `plan`, a planning doc for `repo`, with all of `changes` in it. Every line
/// outside the named items stays as it is, byte by byte.
#[tracing::instrument(level = "debug", skip_all, err, fields(plan_len = plan.len(), changes = changes.len()))]
pub fn apply(plan: &str, repo: &str, changes: &[ProposedChange]) -> Result<Applied, Fault> {
    let before = Reading::of(plan, repo).map_err(Fault::Unreadable)?;
    if changes.is_empty() {
        return Err(Fault::NoChange);
    }
    let mut ordered: Vec<&ProposedChange> = changes.iter().collect();
    ordered.sort_by_key(|change| change.item);
    if let Some(twice) = ordered.windows(2).find(|pair| pair[0].item == pair[1].item) {
        return Err(Fault::NamedTwice(twice[0].item));
    }

    let lines: Vec<&str> = plan.split_inclusive('\n').collect();
    let mut text = String::new();
    let mut done = Vec::new();
    let mut copied = 0;
    for change in ordered {
        let item = change.item.checked_sub(1).and_then(|at| before.doc.items.get(at));
        let item = item.ok_or(Fault::UnknownItem(change.item))?;
        let (first, last) = (*item.lines.start() - 1, *item.lines.end());
        let opening = Opening::of(without_ending(lines[first]));
        let words = new_words(change, item, &opening, &before.doc.items)?;
        text.extend(lines[copied..first].iter().copied());
        text.push_str(&written(&words, &opening, ending(lines[0])));
        text.push_str(ending(lines[last - 1]));
        copied = last;
        done.push(Change {
            item: item.number,
            was: item.text.clone(),
            now: format!("{}{words}", opening.number),
        });
    }
    text.extend(lines[copied..].iter().copied());

    // Before the new plan is read: with another number of items, the count says more than
    // what is wrong with such a plan.
    has_as_many(&before.doc.items, &plan_items(&text))?;
    let after = Reading::of(&text, repo).map_err(Fault::NewUnreadable)?;
    differs_only_in(&done, &before, &after)?;
    tracing::debug!(changes = done.len(), "decomposer: amendment applied");
    Ok(Applied {
        doc: after.doc.source(repo),
        text,
        changes: done,
    })
}

/// The changes that make `new` out of `old`, both planning docs for `repo`, for [`apply`].
/// Blank lines, indentation and checkboxes are no words, and are not compared.
#[tracing::instrument(level = "debug", skip_all, err, fields(old_len = old.len(), new_len = new.len()))]
pub fn between(old: &str, new: &str, repo: &str) -> Result<Vec<ProposedChange>, Fault> {
    let before = Reading::of(old, repo).map_err(Fault::Unreadable)?;
    has_as_many(&before.doc.items, &plan_items(new))?;
    let after = Reading::of(new, repo).map_err(Fault::NewUnreadable)?;
    let mut done = Vec::new();
    let mut proposed = Vec::new();
    for (was, now) in before.doc.items.iter().zip(&after.doc.items) {
        let number = number_in(old, was);
        if number != number_in(new, now) {
            return Err(Fault::OtherNumber(was.number));
        }
        if was.text != now.text {
            proposed.push(ProposedChange {
                item: was.number,
                text: now.text[number.len()..].to_string(),
            });
            done.push(Change {
                item: was.number,
                was: was.text.clone(),
                now: now.text.clone(),
            });
        }
    }
    differs_only_in(&done, &before, &after)?;
    if proposed.is_empty() {
        return Err(Fault::NoChange);
    }
    tracing::debug!(changes = proposed.len(), "decomposer: amendment between ok");
    Ok(proposed)
}

/// The words of `change` for `item`, as the plan is going to be read, without a number.
fn new_words(
    change: &ProposedChange,
    item: &PlanItem,
    opening: &Opening<'_>,
    items: &[PlanItem],
) -> Result<String, Fault> {
    let number = item.number;
    if item.kind == ItemKind::Heading {
        return Err(Fault::Heading(number));
    }
    // In a fence, blanks at the end of a line are a part of it.
    let keep = item.kind == ItemKind::Fence;
    let lines = change.text.trim().lines();
    let lines: Vec<&str> = lines.map(|line| if keep { line } else { line.trim_end() }).collect();
    let words = lines.join("\n");
    if words.is_empty() {
        return Err(Fault::Empty(number));
    }
    if words.chars().any(hides_something) {
        return Err(Fault::ControlCharacter(number));
    }
    if begins_with_a_mark(&words) {
        return Err(Fault::Mark(number));
    }
    if keep && !is_closed_fence(&words) {
        return Err(Fault::OpenFence(number));
    }
    // What follows would be commented out, such as the goals.
    if !keep && leaves_a_comment_open(&words) && !leaves_a_comment_open(&item.text) {
        return Err(Fault::OpenComment(number));
    }
    if !keep && underlined(&words) > underlined(&item.text) {
        return Err(Fault::UnderlinedHeading(number));
    }
    if item.text.strip_prefix(opening.number) == Some(&words) {
        return Err(Fault::SameText(number));
    }
    // An observation is a record about its criterion and does not need its words.
    match items_under(number, items).find(|under| !is_observation(&under.text)) {
        Some(under) => Err(Fault::HasItemsUnder {
            item: number,
            under: under.number,
        }),
        None => Ok(words),
    }
}

/// `words` with the indentation and the mark of the item, without an ending of the last line.
fn written(words: &str, opening: &Opening<'_>, ending: &str) -> String {
    let indent = " ".repeat(opening.indent);
    let mut text = opening.before.to_string();
    for (index, line) in words.lines().enumerate() {
        if index > 0 {
            text.push_str(if ending.is_empty() { "\n" } else { ending });
            if !line.is_empty() {
                text.push_str(&indent);
            }
        }
        text.push_str(line);
    }
    text
}

/// A lone carriage return is a line break to Markdown and none to loopr. The others are
/// invisible, or turn the direction of the text around them.
fn hides_something(c: char) -> bool {
    (c.is_control() && !matches!(c, '\n' | '\t'))
        || matches!(c, '\u{2028}' | '\u{2029}' | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
}

fn leaves_a_comment_open(text: &str) -> bool {
    text.rsplit_once("<!--").is_some_and(|(_, rest)| !rest.contains("-->"))
}

/// How many lines of `text` Markdown reads as the underline of a heading. Loopr reads them as
/// words of the paragraph.
fn underlined(text: &str) -> usize {
    let lines = text.lines().map(|line| line.trim_start_matches(['>', ' ']).trim_end());
    let is_one = |line: &str| !line.is_empty() && ['=', '-'].iter().any(|mark| line.chars().all(|c| c == *mark));
    lines.skip(1).filter(|line| is_one(line)).count()
}

/// Every item that has the text of item `number` in its context.
fn items_under(number: usize, items: &[PlanItem]) -> impl Iterator<Item = &PlanItem> {
    let is_under = move |item: &&PlanItem| (0..item.context.len()).any(|at| parent_at(at, item, items) == Some(number));
    items[number..].iter().filter(is_under)
}

fn has_as_many(was: &[PlanItem], now: &[PlanItem]) -> Result<(), Fault> {
    if was.len() == now.len() {
        return Ok(());
    }
    let is_same = |(a, b): &(&PlanItem, &PlanItem)| {
        (a.kind, &a.text, &a.headings, &a.context) == (b.kind, &b.text, &b.headings, &b.context)
    };
    Err(Fault::OtherCount {
        was: was.len(),
        now: now.len(),
        first: was.iter().zip(now).take_while(is_same).count() + 1,
    })
}

/// Whether `after` is `before` with these changes and nothing else.
fn differs_only_in(changes: &[Change], before: &Reading, after: &Reading) -> Result<(), Fault> {
    let items = &before.doc.items;
    let now_of = |number: usize| changes.iter().find(|c| c.item == number).map(|c| &c.now);
    for (was, now) in items.iter().zip(&after.doc.items) {
        let number = was.number;
        if was.kind != now.kind || was.headings != now.headings {
            return Err(Fault::OtherPlace(number));
        }
        if now.text != *now_of(number).unwrap_or(&was.text) {
            return Err(Fault::OtherWords {
                item: number,
                text: now.text.clone(),
            });
        }
        let parents = was.context.iter().enumerate();
        let context = parents.map(|(at, text)| parent_at(at, was, items).and_then(now_of).unwrap_or(text));
        if !context.eq(&now.context) {
            return Err(Fault::OtherPlace(number));
        }
        if before.standing_of(was) != after.standing_of(now) {
            return Err(Fault::OtherRow(number));
        }
    }
    if parts_of(&before.doc) != parts_of(&after.doc) {
        return Err(Fault::OtherPhases);
    }
    Ok(())
}

/// The phases and the operator steps, without what can only differ by a line number.
fn parts_of(doc: &PlanDoc) -> impl PartialEq {
    let phases = doc.phases.iter().cloned().map(|mut phase| {
        phase.line = 0;
        phase
    });
    let steps = doc.operator_steps.iter().map(|step| (step.items.clone(), step.place));
    (phases.collect::<Vec<_>>(), steps.collect::<Vec<_>>())
}

/// "3. " of a numbered entry, and nothing for any other item.
fn number_in<'a>(plan: &'a str, item: &PlanItem) -> &'a str {
    let line = plan.lines().nth(*item.lines.start() - 1).unwrap_or_default();
    if item.kind == ItemKind::Heading { "" } else { Opening::of(line).number }
}

fn ending(line: &str) -> &str {
    &line[without_ending(line).len()..]
}

fn without_ending(line: &str) -> &str {
    let text = line.strip_suffix('\n').unwrap_or(line);
    if text.len() == line.len() {
        text
    } else {
        text.strip_suffix('\r').unwrap_or(text)
    }
}

#[cfg(test)]
mod tests;
