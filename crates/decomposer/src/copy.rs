//! Copies the items that a Work owns into its brief and its criteria, word
//! for word. The model decides who owns an item, and never its text.

use crate::items::{Heading, ItemKind, PlanItem};
use crate::owners::{OwnedItems, one_line};
use crate::section::section_named;
use crate::tool::DecomposeChild;

/// Both agents' prompts name this heading in the rule for what binds.
const SECTION: &str = "## From the Plan";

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
    let mut section = None;
    // The entries that the next one can stand under, outermost first. The
    // number tells two parents with the same words apart.
    let mut open: Vec<(Option<usize>, &str)> = Vec::new();
    for (&number, part) in requirements {
        let item = &items[number - 1];
        let headings = headings_below_title(item, items);
        if section != Some(headings) {
            section = Some(headings);
            open.clear();
            brief.push('\n');
            if !headings.is_empty() {
                brief.push('\n');
                brief.push_str(&path(headings.iter().map(|h| h.text.as_str())));
            }
        }

        let context: Vec<(Option<usize>, &str)> = (0..item.context.len())
            .map(|depth| (parent_at(depth, item, items), item.context[depth].as_str()))
            .collect();
        let shown = open.iter().zip(&context).take_while(|(a, b)| a == b).count();
        open.truncate(shown);
        for &(parent, text) in &context[shown..] {
            // The rule of both agents calls a `(context)` line no requirement
            // of this Work. A criterion is one, and "Never change these files:"
            // is one together with what stands under it.
            let mark = match parent {
                Some(number) if owners[index].criteria.contains(&number) => format!("(criterion [{number}])"),
                Some(_) => "(context)".to_string(),
                None => "(for all below)".to_string(),
            };
            push_entry(&mut brief, open.len(), &format!("{mark} {text}"));
            open.push((parent, text));
        }

        // A block keeps its shape only when its first line stands alone.
        let gap = match item.kind {
            ItemKind::Table | ItemKind::Quote | ItemKind::Fence => "\n",
            ItemKind::Entry | ItemKind::Paragraph | ItemKind::Heading => " ",
        };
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
        if let Some(part) = part.as_deref().filter(|_| !others.is_empty()) {
            let part = one_line(part);
            entry.push_str(&format!(
                "\nThis Work's part: {}. Also given to {}.",
                part.trim_end_matches('.'),
                others.join(", ")
            ));
        }
        push_entry(&mut brief, open.len(), &entry);
        open.push((Some(number), &item.text));
    }
    brief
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
fn parent_at(depth: usize, item: &PlanItem, items: &[PlanItem]) -> Option<usize> {
    let before = items[..item.number - 1].iter().rev();
    before
        .take_while(|i| i.headings == item.headings)
        .find(|i| i.text == item.context[depth] && i.context == item.context[..depth])
        .map(|i| i.number)
}

/// The headings of `item` without the title of the plan. A heading of level 1
/// is the title only when every item is under it, and it does not name goals,
/// non-goals, decisions or acceptance criteria: without "Non-Goals" its items say the opposite.
pub(crate) fn headings_below_title<'a>(item: &'a PlanItem, items: &[PlanItem]) -> &'a [Heading] {
    match item.headings.split_first() {
        Some((first, rest))
            if first.level == 1
                && section_named(&first.text).is_none()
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
