//! Copies the items that a Work owns into its brief and its criteria, word
//! for word. The model decides who owns an item, and never its text.

use std::collections::BTreeSet;

use crate::items::{Heading, ItemKind, PlanItem};
use crate::owners::{OwnedItems, one_line};
use crate::section::{is_intent_heading, is_non_goal, section_named};
use crate::tool::DecomposeChild;

/// Both agents' prompts name this heading in the rule for what binds.
const SECTION: &str = "## From the Plan";

const NON_GOALS: &str = "\
### Non-goals of the whole plan

They hold in every phase, also where no task names them. They are limits and no tasks: nothing has to be built for \
them, and a change that breaks one is a defect.";

/// The brief of child `index`: the model's text, then the requirements that
/// this child owns. `items` are all items of the plan, `owners` has one entry
/// per child.
pub(crate) fn copy_into_brief(
    index: usize,
    children: &[DecomposeChild],
    owners: &[OwnedItems],
    items: &[PlanItem],
) -> String {
    let content = &children[index].content;
    let requirements = &owners[index].requirements;
    if requirements.is_empty() {
        return content.clone();
    }

    let mut brief = format!("{}\n\n{SECTION}", content.trim_end());
    let mark = |parent: Option<usize>| match parent {
        // The rule of both agents calls a `(context)` line no requirement
        // of this Work. A criterion is one, and "Never change these files:"
        // is one together with what stands under it.
        Some(number) if owners[index].criteria.contains(&number) => format!("(criterion [{number}]) "),
        Some(_) => "(context) ".to_string(),
        None => "(for all below) ".to_string(),
    };
    push_items(&mut brief, requirements.keys().copied(), items, mark, |item, gap| {
        let number = item.number;
        let mut entry = format!("[{number}]{gap}{}", item.text);
        let others: Vec<String> = children
            .iter()
            .zip(owners)
            .enumerate()
            .filter(|(i, (_, other))| *i != index && other.owns(number))
            .map(|(_, (child, _))| format!("\"{}\"", one_line(&child.title)))
            .collect();
        // Without another owner the whole item is this Work's job. Its part
        // would tell it to leave the rest to nobody.
        if let Some(part) = requirements[&number].as_deref().filter(|_| !others.is_empty()) {
            let part = one_line(part);
            entry.push_str(&format!(
                "\nThis Work's part: {}. Also given to {}.",
                part.trim_end_matches('.'),
                others.join(", ")
            ));
        }
        entry
    });
    brief
}

/// The non-goals among the `goals` of a planning doc, for the end of every brief. They have no
/// number: a number belongs to what the Work owns and is asked about. Empty without any.
pub(crate) fn non_goals_of_the_plan(goals: &BTreeSet<usize>, items: &[PlanItem]) -> String {
    let numbers = goals.iter().copied();
    let mut numbers = numbers
        .filter(|number| is_non_goal(&items[number - 1], items))
        .peekable();
    if numbers.peek().is_none() {
        return String::new();
    }
    let mut text = format!("\n\n{NON_GOALS}");
    let mark = |_| String::new();
    push_items(&mut text, numbers, items, mark, |item, gap| {
        format!("{}{}", gap.trim_start_matches(' '), item.text)
    });
    text
}

/// The items with these numbers as a list, each under what stands above it in the plan.
/// `mark` stands before a line that is no item of the list itself, and gets its number. `entry`
/// gives the text of an item, with the space in front of it.
fn push_items(
    list: &mut String,
    numbers: impl Iterator<Item = usize>,
    items: &[PlanItem],
    mark: impl Fn(Option<usize>) -> String,
    entry: impl Fn(&PlanItem, &str) -> String,
) {
    let mut section = None;
    // The entries that the next one can stand under, outermost first. The
    // number tells two parents with the same words apart.
    let mut open: Vec<(Option<usize>, &str)> = Vec::new();
    for number in numbers {
        let item = &items[number - 1];
        let headings = headings_below_title(item, items);
        if section != Some(headings) {
            section = Some(headings);
            open.clear();
            list.push('\n');
            if !headings.is_empty() {
                list.push('\n');
                list.push_str(&path(headings.iter().map(|h| h.text.as_str())));
            }
        }

        let context: Vec<(Option<usize>, &str)> = (0..item.context.len())
            .map(|depth| (parent_at(depth, item, items), item.context[depth].as_str()))
            .collect();
        let shown = open.iter().zip(&context).take_while(|(a, b)| a == b).count();
        open.truncate(shown);
        for &(parent, text) in &context[shown..] {
            push_entry(list, open.len(), &format!("{}{text}", mark(parent)));
            open.push((parent, text));
        }

        // A block keeps its shape only when its first line stands alone.
        let gap = match item.kind {
            ItemKind::Table | ItemKind::Quote | ItemKind::Fence => "\n",
            ItemKind::Entry | ItemKind::Paragraph | ItemKind::Heading => " ",
        };
        push_entry(list, open.len(), &entry(item, gap));
        open.push((Some(number), &item.text));
    }
}

/// `written` by the model, then the criteria that the Work owns, one line
/// each. Where both have the same words, the numbered one stays, so that every
/// item can be traced. Other spaces inside a line make another criterion: one
/// too many does less harm than one lost.
pub(crate) fn copy_into_criteria(written: Vec<String>, owned: &OwnedItems, items: &[PlanItem]) -> Vec<String> {
    let own_items = || owned.criteria.iter().map(|number| &items[number - 1]);
    let mut criteria = written;
    criteria.retain(|text| own_items().all(|item| join_lines(&item.text) != join_lines(text)));
    criteria.extend(own_items().map(|item| {
        let headings = headings_below_title(item, items).iter().map(|h| h.text.as_str());
        let place = path(headings.chain(item.context.iter().map(String::as_str)));
        let place = if place.is_empty() { place } else { format!(" ({place})") };
        format!("[{}] {}{place}", item.number, join_lines(&item.text))
    }));
    criteria
}

/// The item that `item.context[depth]` is the text of. `None` for a lead-in,
/// which is not an item.
pub(crate) fn parent_at(depth: usize, item: &PlanItem, items: &[PlanItem]) -> Option<usize> {
    let before = items[..item.number - 1].iter().rev();
    before
        .take_while(|i| i.headings == item.headings)
        .find(|i| i.text == item.context[depth] && i.context == item.context[..depth])
        .map(|i| i.number)
}

/// The headings of `item` without the title of the plan. A heading of level 1
/// is the title only when every item is under it, and it does not name goals,
/// non-goals, decisions, acceptance criteria or the intent: without "Non-Goals" its items say
/// the opposite.
pub(crate) fn headings_below_title<'a>(item: &'a PlanItem, items: &[PlanItem]) -> &'a [Heading] {
    match item.headings.split_first() {
        Some((first, rest))
            if first.level == 1
                && section_named(&first.text).is_none()
                && !is_intent_heading(&first.text)
                && items.iter().all(|i| i.headings.first() == Some(first)) =>
        {
            rest
        }
        _ => &item.headings,
    }
}

pub(crate) fn path<'a>(parts: impl Iterator<Item = &'a str>) -> String {
    parts.map(join_lines).collect::<Vec<_>>().join(" > ")
}

/// `text` on one line. The spaces inside a line stay: in a command, they count.
pub(crate) fn join_lines(text: &str) -> String {
    let lines = text.lines().map(str::trim).filter(|l| !l.is_empty());
    lines.collect::<Vec<_>>().join(" ")
}

/// A bullet on a new line, `depth` levels deep, with its further lines aligned.
fn push_entry(brief: &mut String, depth: usize, text: &str) {
    let indent = "  ".repeat(depth);
    for (index, line) in text.lines().enumerate() {
        brief.push('\n');
        if !line.is_empty() {
            let mark = if index == 0 { "- " } else { "  " };
            brief.push_str(&format!("{indent}{mark}{line}"));
        }
    }
}

#[cfg(test)]
mod tests;
