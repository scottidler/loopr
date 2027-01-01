//! Splits a plan into numbered items, so that each one can get an owner.
//!
//! Two passes: `read_blocks` groups lines, `plan_items` numbers the blocks and
//! gives each one its context. A doubtful line becomes an item of its own: one
//! item too many costs a line of text, a dropped one costs a requirement.

use std::iter::successors;
use std::ops::RangeInclusive;

use crate::label::label_value;
use crate::section::is_observation;

/// A block belongs to a list entry when it is indented this much deeper than
/// the mark of the entry. Markdown asks for the width of the mark; people
/// write two spaces under `1.` as well.
const NESTED_INDENT: usize = 2;
/// Deeper than this, `# x` is code or a comment, not a heading.
const HEADING_MAX_INDENT: usize = 3;
const TAB_WIDTH: usize = 4;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ItemKind {
    /// A bullet or a numbered entry. A label such as "Success criteria:" with
    /// bullets under it is no item: it is in their context.
    Entry,
    Paragraph,
    Table,
    Quote,
    Fence,
    /// A heading with nothing under it.
    Heading,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Heading {
    pub level: usize,
    pub text: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlanItem {
    /// Counts from 1 over the whole plan. Not a line number.
    pub number: usize,
    pub kind: ItemKind,
    /// The plan's own words, without bullet mark, checkbox and outer
    /// indentation. Line breaks are kept.
    pub text: String,
    /// Where it stands in the plan. Lines count from 1.
    pub lines: RangeInclusive<usize>,
    /// The headings above it, outermost first.
    pub headings: Vec<Heading>,
    /// The lead-ins and parent bullets that it needs to be understood,
    /// outermost first.
    pub context: Vec<String>,
}

/// Split `plan` into its items. A horizontal rule and a mark with nothing
/// behind it are dropped, since they have no words. Every other line that is not blank is in an item, in the context of
/// one, or in its headings.
#[tracing::instrument(level = "debug", skip_all, fields(plan_len = plan.len()))]
pub fn plan_items(plan: &str) -> Vec<PlanItem> {
    let blocks = read_blocks(plan);
    let mut items: Vec<PlanItem> = Vec::new();
    let mut headings: Vec<Heading> = Vec::new();
    let mut lists: Vec<List> = Vec::new();
    let mut intro: Option<Intro> = None;

    for (index, block) in blocks.iter().enumerate() {
        let next = blocks[index + 1..].iter().find(|b| !b.text.is_empty());

        if let BlockKind::Heading(level) = block.kind {
            lists.clear();
            intro = None;
            headings.retain(|h| h.level < level);
            let is_empty = next.is_none_or(|n| matches!(n.kind, BlockKind::Heading(l) if l <= level));
            if is_empty {
                push_item(&mut items, ItemKind::Heading, block, &headings, Vec::new());
            }
            headings.push(Heading {
                level,
                text: block.text.clone(),
            });
            continue;
        }

        let closed = close_lists(&mut lists, block.indent);
        let mut context = lists.last().map(List::context_of_children).unwrap_or_default();
        if block.in_list {
            context = match closed {
                Some(list) => list.context,
                None => {
                    // The list after what was observed is not a part of that.
                    let intro = intro.as_ref().filter(|i| i.is_lead_in || !is_observation(&i.text));
                    context.extend(intro.map(|i| i.text.clone()));
                    context
                }
            };
            lists.push(List {
                indent: block.indent,
                context: context.clone(),
                entry: block.text.clone(),
            });
        } else if block.kind != BlockKind::Item(ItemKind::Paragraph) {
            context.extend(intro.as_ref().filter(|i| i.is_lead_in).map(|i| i.text.clone()));
        }
        // An empty bullet uses up nothing, so a lead-in waits for real words.
        if block.text.is_empty() {
            continue;
        }

        intro = None;
        let BlockKind::Item(kind) = block.kind else { continue };
        if kind == ItemKind::Entry && is_label(&block.text) {
            // An empty bullet beside the label ends what is under it.
            let mut under = blocks[index + 1..]
                .iter()
                .take_while(|b| lists.last().is_some_and(|l| l.holds(b.indent)));
            if under.find(|b| !b.text.is_empty()).is_some_and(|b| b.in_list) {
                continue;
            }
        }
        if kind == ItemKind::Paragraph {
            let is_lead_in = ends_in_colon(&block.text)
                && next.is_some_and(|n| n.can_follow_a_lead_in() && lists.last().is_none_or(|l| l.holds(n.indent)));
            intro = Some(Intro {
                text: block.text.clone(),
                is_lead_in,
            });
            if is_lead_in {
                continue;
            }
        }
        push_item(&mut items, kind, block, &headings, context);
    }

    tracing::debug!(item_count = items.len(), "decomposer: plan_items ok");
    items
}

/// The plan with `[N]` in front of each item, in its place.
pub(crate) fn number_items(plan: &str, items: &[PlanItem]) -> String {
    let mut starts = items.iter().peekable();
    let lines = plan.lines().enumerate().map(|(index, line)| {
        let Some(item) = starts.next_if(|i| *i.lines.start() == index + 1) else {
            return line.to_string();
        };
        let content = line.trim_start();
        let indent = &line[..line.len() - content.len()];
        format!("{indent}[{}] {content}", item.number)
    });
    lines.collect::<Vec<_>>().join("\n")
}

/// Every heading of `plan` with its line, which counts from 1.
pub(crate) fn plan_headings(plan: &str) -> Vec<(usize, Heading)> {
    let headings = read_blocks(plan).into_iter().filter_map(|block| match block.kind {
        BlockKind::Heading(level) => Some((
            block.first_line,
            Heading {
                level,
                text: block.text,
            },
        )),
        BlockKind::Item(_) => None,
    });
    headings.collect()
}

/// Every paragraph of `plan` that is in no list mark, also a lead-in, with its line.
pub(crate) fn plan_paragraphs(plan: &str) -> Vec<(usize, String)> {
    let is_paragraph = |block: &Block| block.kind == BlockKind::Item(ItemKind::Paragraph);
    let paragraphs = read_blocks(plan).into_iter().filter(is_paragraph);
    paragraphs.map(|block| (block.first_line, block.text)).collect()
}

/// What stands before the words of an item in its first line.
pub(crate) struct Opening<'a> {
    /// Indentation, mark and checkbox, as written.
    pub before: &'a str,
    /// The number of a numbered entry, as the text of the item has it, such as "3. ".
    pub number: &'a str,
    /// Columns of indentation that its further lines need.
    pub indent: usize,
}

impl<'a> Opening<'a> {
    pub fn of(line: &'a str) -> Self {
        let (indent, content) = split_indent(line);
        match read_entry(content) {
            Some(entry) => Self {
                before: &line[..line.len() - entry.text.len()],
                number: entry.label,
                indent: indent + entry.text_column,
            },
            None => Self {
                before: &line[..line.len() - content.len()],
                number: "",
                indent,
            },
        }
    }
}

/// Whether `text` begins with the mark of a bullet or of a numbered entry.
pub(crate) fn begins_with_a_mark(text: &str) -> bool {
    read_entry(text.trim_start()).is_some()
}

/// Whether the last line of a fenced block ends it. An open one would take in what follows.
pub(crate) fn is_closed_fence(text: &str) -> bool {
    let lines: Vec<&str> = text.lines().collect();
    let mark = lines.first().and_then(|first| FenceMark::read(first));
    let last = lines.iter().skip(1).last();
    // Markdown reads a mark that stands deeper as code.
    mark.zip(last).is_some_and(|(mark, last)| {
        let (indent, content) = split_indent(last);
        indent <= HEADING_MAX_INDENT && mark.is_closed_by(content)
    })
}

fn push_item(items: &mut Vec<PlanItem>, kind: ItemKind, block: &Block, headings: &[Heading], context: Vec<String>) {
    items.push(PlanItem {
        number: items.len() + 1,
        kind,
        text: block.text.clone(),
        lines: block.first_line..=block.last_line,
        headings: headings.to_vec(),
        context,
    });
}

/// The last paragraph, while the next block can still need it.
struct Intro {
    text: String,
    is_lead_in: bool,
}

/// An open list, at its current entry.
struct List {
    indent: usize,
    /// What each entry of this list has as context.
    context: Vec<String>,
    entry: String,
}

impl List {
    fn holds(&self, indent: usize) -> bool {
        indent >= self.indent + NESTED_INDENT
    }

    fn context_of_children(&self) -> Vec<String> {
        let entry = Some(&self.entry).filter(|e| !e.is_empty());
        self.context.iter().chain(entry).cloned().collect()
    }
}

/// Close every list that a block at `indent` is not inside of. The outermost
/// one of them is the list that an entry at `indent` continues.
fn close_lists(lists: &mut Vec<List>, indent: usize) -> Option<List> {
    let kept = lists.iter().take_while(|l| l.holds(indent)).count();
    lists.drain(kept..).next()
}

fn ends_in_colon(text: &str) -> bool {
    text.trim_end_matches(['*', '_']).ends_with(':')
}

/// Whether an entry only announces what is under it, such as "Ship order:". One
/// with a finished sentence before the colon asks for something by itself.
fn is_label(entry: &str) -> bool {
    let words = entry.trim_start_matches(|c: char| c.is_ascii_digit() || matches!(c, '.' | ')'));
    let ends_a_sentence = |word: &str| word.trim_end_matches(['*', '_', ')', '"']).ends_with(['.', '!', '?']);
    ends_in_colon(words) && !words.split_whitespace().any(ends_a_sentence)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum BlockKind {
    Heading(usize),
    Item(ItemKind),
}

/// Lines that belong together, before anything is known about their context.
struct Block {
    kind: BlockKind,
    /// It stands behind a bullet or a number. Its kind can still be a fence.
    in_list: bool,
    indent: usize,
    /// Columns of indentation that its further lines lose.
    outer_indent: usize,
    first_line: usize,
    last_line: usize,
    text: String,
}

impl Block {
    fn can_follow_a_lead_in(&self) -> bool {
        self.in_list
            || matches!(
                self.kind,
                BlockKind::Item(ItemKind::Table | ItemKind::Quote | ItemKind::Fence)
            )
    }

    fn append(&mut self, line_number: usize, line: &str) {
        if !self.text.is_empty() {
            self.text.push('\n');
        }
        self.text.push_str(line);
        self.last_line = line_number;
    }

    /// Whether a numbered line at `indent` is a wrapped line of this block,
    /// such as "in the year / 2026. After that". As in Markdown, only a list
    /// that starts at 1 can cut into running text.
    fn wraps_number(&self, number: usize, indent: usize) -> bool {
        number != 1
            && match self.kind {
                BlockKind::Item(ItemKind::Paragraph) => true,
                BlockKind::Item(ItemKind::Entry) => indent >= self.indent + NESTED_INDENT,
                _ => false,
            }
    }
}

fn read_blocks(plan: &str) -> Vec<Block> {
    let mut blocks: Vec<Block> = Vec::new();
    // Whether the last block still takes lines.
    let mut is_open = false;
    let mut fence: Option<FenceMark> = None;

    for (index, raw) in plan.lines().enumerate() {
        let line_number = index + 1;
        let (indent, content) = split_indent(raw);

        if let (Some(mark), Some(block)) = (fence, blocks.last_mut()) {
            block.append(line_number, &strip_indent(raw, block.outer_indent));
            if mark.is_closed_by(content) {
                fence = None;
                is_open = false;
            }
            continue;
        }
        if content.is_empty() || is_rule(content) {
            is_open = false;
            continue;
        }
        if let Some((level, text)) = read_heading(content).filter(|_| indent <= HEADING_MAX_INDENT) {
            is_open = false;
            if text.is_empty() {
                continue;
            }
            blocks.push(Block {
                kind: BlockKind::Heading(level),
                in_list: false,
                indent,
                outer_indent: 0,
                first_line: line_number,
                last_line: line_number,
                text: text.to_string(),
            });
            continue;
        }

        let open = blocks.last_mut().filter(|_| is_open);
        let entry = read_entry(content).filter(|e| {
            let number = e.number.unwrap_or(1);
            !open.as_ref().is_some_and(|b| b.wraps_number(number, indent))
        });
        let kind = kind_of(entry.as_ref().map_or(content, |e| e.text));
        if entry.is_none()
            && !starts_an_observation(content)
            && !starts_the_criteria(content)
            && let Some(block) = open
            && (kind == ItemKind::Paragraph || block.kind == BlockKind::Item(kind))
        {
            block.append(line_number, strip_indent(raw, block.outer_indent).trim_end());
            continue;
        }

        is_open = true;
        if kind == ItemKind::Fence {
            fence = FenceMark::read(entry.as_ref().map_or(content, |e| e.text));
        }
        blocks.push(match entry {
            Some(entry) => Block {
                kind: BlockKind::Item(if kind == ItemKind::Paragraph { ItemKind::Entry } else { kind }),
                in_list: true,
                indent,
                outer_indent: indent + entry.text_column,
                first_line: line_number,
                last_line: line_number,
                text: format!("{}{}", entry.label, entry.text).trim_end().to_string(),
            },
            None => Block {
                kind: BlockKind::Item(kind),
                in_list: false,
                indent,
                outer_indent: indent,
                first_line: line_number,
                last_line: line_number,
                text: content.trim_end().to_string(),
            },
        });
    }
    blocks
}

/// "Observed on main: ..." right under a criterion says what was seen before the
/// work. It is an item of its own, so that nobody has to build it. A wrapped line
/// that only has the word is part of its sentence.
fn starts_an_observation(content: &str) -> bool {
    content.trim_start_matches(['*', '_', '`']).starts_with("Observed") && is_observation(content)
}

/// "**Success criteria:** ..." right under a task is no part of the task.
fn starts_the_criteria(content: &str) -> bool {
    const LABELS: [&str; 2] = ["Success criteri", "Acceptance criteri"];
    let words = content.trim_start_matches(['*', '_']);
    LABELS.iter().any(|label| words.starts_with(label)) && label_value(content).is_some()
}

fn kind_of(content: &str) -> ItemKind {
    if FenceMark::read(content).is_some() {
        ItemKind::Fence
    } else if content.starts_with('>') {
        ItemKind::Quote
    } else if content.starts_with('|') {
        ItemKind::Table
    } else {
        ItemKind::Paragraph
    }
}

#[derive(Clone, Copy)]
struct FenceMark {
    mark: char,
    length: usize,
}

impl FenceMark {
    fn read(content: &str) -> Option<Self> {
        let mark = content.chars().next().filter(|c| matches!(c, '`' | '~'))?;
        let rest = content.trim_start_matches(mark);
        let length = content.len() - rest.len();
        // "```x``` does y" is code inside a sentence.
        let is_inline = mark == '`' && rest.contains('`');
        (length >= 3 && !is_inline).then_some(Self { mark, length })
    }

    fn is_closed_by(self, content: &str) -> bool {
        let rest = content.trim_start_matches(self.mark);
        rest.trim().is_empty() && content.len() - rest.len() >= self.length
    }
}

struct Entry<'a> {
    number: Option<usize>,
    /// The number as written, such as "3. ". Empty for a bullet.
    label: &'a str,
    text: &'a str,
    /// Columns from the mark to the text.
    text_column: usize,
}

fn read_entry(content: &str) -> Option<Entry<'_>> {
    let digits = content.len() - content.trim_start_matches(|c: char| c.is_ascii_digit()).len();
    let mark_end = digits + 1;
    let mark = content[digits..].chars().next()?;
    let number = match (digits, mark) {
        (0, '-' | '*' | '+') => None,
        (1..=9, '.' | ')') => Some(content[..digits].parse().ok()?),
        _ => return None,
    };
    let after = &content[mark_end..];
    let text = after.trim_start();
    if !after.is_empty() && text.len() == after.len() {
        return None;
    }
    let text_start = content.len() - text.len();
    let words = strip_checkbox(text);
    let has_label = number.is_some() && !words.is_empty();
    Some(Entry {
        number,
        label: if has_label { &content[..text_start] } else { "" },
        text: words,
        text_column: text_start,
    })
}

fn strip_checkbox(text: &str) -> &str {
    ["[ ]", "[x]", "[X]"]
        .iter()
        .find_map(|b| text.strip_prefix(b))
        .filter(|rest| rest.is_empty() || rest.starts_with([' ', '\t']))
        .map_or(text, str::trim_start)
}

fn read_heading(content: &str) -> Option<(usize, &str)> {
    let rest = content.trim_start_matches('#');
    let level = content.len() - rest.len();
    if !(1..=6).contains(&level) || !(rest.is_empty() || rest.starts_with([' ', '\t'])) {
        return None;
    }
    let text = rest.trim();
    // "## Goals ##" loses the second mark, "## Written in C#" does not.
    let open = text.trim_end_matches('#');
    let is_closed = open.is_empty() || open.ends_with([' ', '\t']);
    Some((level, if is_closed { open.trim_end() } else { text }))
}

fn is_rule(content: &str) -> bool {
    let mut marks = content.chars().filter(|c| !c.is_whitespace());
    let Some(first) = marks.next().filter(|c| matches!(c, '-' | '*' | '_')) else {
        return false;
    };
    let rest: Vec<char> = marks.collect();
    rest.len() >= 2 && rest.iter().all(|c| *c == first)
}

/// The indentation of a line in columns, and the rest of it.
fn split_indent(line: &str) -> (usize, &str) {
    let content = line.trim_start();
    let columns = line[..line.len() - content.len()].chars().fold(0, next_column);
    (columns, content)
}

fn next_column(column: usize, c: char) -> usize {
    if c == '\t' { (column / TAB_WIDTH + 1) * TAB_WIDTH } else { column + 1 }
}

/// Remove up to `columns` of indentation. A tab that reaches further leaves
/// spaces for the rest of its width.
fn strip_indent(line: &str, columns: usize) -> String {
    let (indent, content) = split_indent(line);
    if indent <= columns {
        return content.to_string();
    }
    let ends = successors(Some((0, line)), |(column, rest)| {
        let c = rest.chars().next()?;
        Some((next_column(*column, c), &rest[c.len_utf8()..]))
    });
    ends.into_iter()
        .find(|(column, _)| *column >= columns)
        .map(|(column, rest)| format!("{}{rest}", " ".repeat(column - columns)))
        .unwrap_or_default()
}

#[cfg(test)]
mod tests;
