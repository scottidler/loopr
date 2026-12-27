//! Checks that every item of the plan has an owner: a Work, or the background
//! with a reason. Whether it is the right one is not checked here, except where a
//! heading says it. Goals, non-goals and decisions are never background, apart from
//! those of a planning doc that the model puts there again after it was asked. A fenced
//! block of the proposed solution is never background. An acceptance criterion of
//! the whole plan is background only when no Work can meet it. The success
//! criteria of a phase have to go to a Work that builds it, and nothing in a phase that some
//! Work builds is background.

use std::collections::{BTreeMap, BTreeSet};
use std::ops::RangeInclusive;

use crate::copy::headings_below_title;
use crate::error::DecomposerError;
use crate::items::{Heading, ItemKind, PlanItem};
use crate::label::{is_about_the_phase, is_short_note};
use crate::prompt::RETRY_ERROR_MAX_BYTES;
use crate::section::{Section, is_beyond_a_work, is_observed, section_of};
use crate::tool::DecomposeResponse;

/// How much of a missing item the error quotes.
const QUOTE_MAX_CHARS: usize = 100;

/// The part of a Work that has to build the whole item, in the words of the prompt.
const WHOLE: &str = "all of it";

/// Who owns what, by item number.
#[derive(Debug, Default, PartialEq, Eq)]
pub(crate) struct Owners {
    /// One per child, in the order of the reply.
    pub works: Vec<OwnedItems>,
    /// Item number to the reason why no Work owns it.
    pub background: BTreeMap<usize, String>,
}

#[derive(Debug, Default, PartialEq, Eq)]
pub(crate) struct OwnedItems {
    /// Item number to the part that this Work builds. `None` is the whole item,
    /// and then no other Work owns it. A sole owner can have a part too, and has
    /// to build the whole item all the same.
    pub requirements: BTreeMap<usize, Option<String>>,
    /// Never in `requirements` as well.
    pub criteria: BTreeSet<usize>,
    /// By the number of a goal or a non-goal, the items of this phase that do something for
    /// it or could break it. Empty for a goal whose owners nobody has proved.
    pub proofs: BTreeMap<usize, BTreeSet<usize>>,
}

impl OwnedItems {
    pub fn owns(&self, number: usize) -> bool {
        self.requirements.contains_key(&number) || self.criteria.contains(&number)
    }
}

/// Read who owns the items. The error names every fault of the reply at once,
/// because the model gets only a few tries.
pub(crate) fn assign_items(items: &[PlanItem], response: &DecomposeResponse) -> Result<Owners, DecomposerError> {
    assign(items, response, None).map_err(|refused| DecomposerError::PlanItems(refused.why))
}

/// The items of a planning doc that the model assigns, and what it was asked about them.
pub(crate) struct OpenItems<'a> {
    pub open: &'a BTreeSet<usize>,
    /// The goals, non-goals and decisions that may be background: a decision because the
    /// model was asked once whether it asks for no work, and a goal because it is asked
    /// about in a call of its own. `None`: none ever may.
    pub asked: Option<&'a BTreeSet<usize>>,
}

/// A reply with faults in its owners.
#[derive(Debug)]
pub(crate) struct Refused {
    pub why: String,
    /// The goals, non-goals and decisions that `why` asks about.
    pub asks_about: BTreeSet<usize>,
    /// Who owns what, as far as the reply says it.
    pub owners: Owners,
    /// The items with a wrong answer. A missing one has none, and is not among them.
    pub faulty: BTreeSet<usize>,
}

/// The same for a planning doc, whose phases are the Works. Only the open items
/// were assigned by the model, so only they can be in the wrong place. An acceptance
/// criterion of the whole doc may be background: the phases are fixed, and it can be
/// that none of them alone can meet it. An item that a Work owns is no background,
/// whatever else the reply says.
pub(crate) fn assign_open_items(
    items: &[PlanItem],
    response: &DecomposeResponse,
    of_doc: &OpenItems,
) -> Result<Owners, Refused> {
    assign(items, response, Some(of_doc))
}

#[tracing::instrument(level = "debug", skip_all, fields(item_count = items.len(), open = of_doc.map(|doc| doc.open.len())))]
fn assign(items: &[PlanItem], response: &DecomposeResponse, of_doc: Option<&OpenItems>) -> Result<Owners, Refused> {
    let open = of_doc.map(|doc| doc.open);
    let asked = of_doc.and_then(|doc| doc.asked);
    let mut entries = EntryReader::new(items.len());
    let mut owners = Owners::default();
    let mut without_reason = BTreeSet::new();
    let mut as_criteria = BTreeSet::new();

    for child in &response.children {
        let listed = entries.read(&child.plan_criteria);
        as_criteria.extend(listed.iter().copied());
        let (blocks, criteria): (BTreeSet<usize>, BTreeSet<usize>) =
            listed.into_iter().partition(|number| is_block(&items[number - 1]));
        let mut owned = OwnedItems {
            criteria,
            ..Default::default()
        };
        for entry in &child.plan_requirements {
            let part = entry.part.as_deref().and_then(not_blank);
            for number in entries.read(&entry.items) {
                if owned.criteria.contains(&number) {
                    continue;
                }
                let known = owned.requirements.entry(number).or_default();
                *known = [known.as_deref(), part]
                    .into_iter()
                    .flatten()
                    .map(str::to_string)
                    .reduce(join);
            }
        }
        // The reply says who owns a block. Only its list is wrong, and a retry
        // for that got the same list again.
        if !blocks.is_empty() {
            tracing::debug!(child = %child.title, items = %as_ranges(&blocks), "decomposer: blocks moved from plan_criteria to the requirements");
        }
        for number in blocks {
            let part = owned.requirements.entry(number).or_default();
            part.get_or_insert_with(|| WHOLE.to_string());
        }
        owners.works.push(owned);
    }
    for entry in &response.background {
        let numbers = entries.read(&entry.items);
        let Some(reason) = not_blank(&entry.reason) else {
            without_reason.extend(numbers);
            continue;
        };
        for number in numbers {
            let reason = reason.to_string();
            let known = owners.background.remove(&number);
            owners.background.insert(
                number,
                known.into_iter().chain([reason]).reduce(join).unwrap_or_default(),
            );
        }
    }

    let is_owned = |number: usize| owners.works.iter().any(|w| w.owns(number));
    if of_doc.is_some() {
        owners.background.retain(|number, _| !is_owned(*number));
        without_reason.retain(|number| !is_owned(*number));
    }
    let is_background = |number: usize| owners.background.contains_key(&number) || without_reason.contains(&number);
    let numbers_of = |is_faulty: &dyn Fn(usize) -> bool| -> BTreeSet<usize> {
        items.iter().map(|i| i.number).filter(|n| is_faulty(*n)).collect()
    };
    let missing = numbers_of(&|n| !is_owned(n) && !is_background(n));
    let doubled = numbers_of(&|n| is_owned(n) && is_background(n));
    let (mut wrongly_background, mut dropped_criteria) = (BTreeSet::new(), BTreeSet::new());
    // A criterion has no `part`, so each owner would answer for all of a shared rule.
    let mut shared_criteria = BTreeSet::new();
    for number in items.iter().map(|item| item.number) {
        let is_rule = || {
            let section = section_of(&items[number - 1], items);
            matches!(section, Some((Section::Rules | Section::Decisions, _)))
        };
        let is_shared = owners.works.iter().filter(|w| w.owns(number)).count() > 1;
        if is_shared && as_criteria.contains(&number) && is_rule() {
            shared_criteria.insert(number);
        }
    }
    let is_open = |number: usize| open.is_none_or(|open| open.contains(&number));
    for item in items.iter().filter(|i| is_background(i.number) && is_open(i.number)) {
        match section_of(item, items) {
            Some((Section::Rules | Section::Decisions, _)) => {
                if asked.is_none_or(|asked| !asked.contains(&item.number)) {
                    wrongly_background.insert(item.number);
                }
            }
            // The criteria of a phase are in `faults_of_phases`.
            Some((Section::AcceptanceCriteria, _))
                if open.is_none() && phase_of(item, items).is_none() && !is_beyond_a_work(item) =>
            {
                dropped_criteria.insert(item.number);
            }
            _ => {}
        }
    }

    // The missing numbers come first: the end of a long error is cut off.
    let mut faults: Vec<String> = Vec::new();
    let add = |faults: &mut Vec<String>, numbers: &BTreeSet<usize>, text: &str| {
        if !numbers.is_empty() {
            faults.push(format!("{text}: {}.", as_ranges(numbers)));
        }
    };
    add(
        &mut faults,
        &missing,
        "Items with neither a Work nor a `background` entry",
    );
    let (what, advice) = match asked {
        None => (
            "Goals, non-goals and decisions in `background`, which belong to a Work",
            // Without this the model moved all of them into its last Work.
            " Decide for each one: it goes to the Works that change the code it is about.",
        ),
        Some(_) => (
            "Decisions in `background`, to look at once more",
            " Decide for each one. When a phase does something for it or has to know it, or a change could break it, it goes \
             to those phases. When it really asks for no work, leave it in `background`, and say in the reason why: \
             then it is accepted.",
        ),
    };
    add(&mut faults, &wrongly_background, what);
    if let Some(fault) = faults.last_mut().filter(|_| !wrongly_background.is_empty()) {
        fault.push_str(advice);
    }
    add(
        &mut faults,
        &dropped_criteria,
        "Acceptance criteria of the whole Plan in `background`, which belong to the Works whose files can make them fail",
    );
    add(
        &mut faults,
        &shared_criteria,
        "Goals, non-goals and decisions with several owners in `plan_criteria`, which belong in `plan_requirements` with a `part` for each",
    );
    add(
        &mut faults,
        &doubled,
        "Items that a Work owns and that `background` lists as well",
    );
    add(
        &mut faults,
        &without_reason,
        "Items in `background` with a blank `reason`",
    );
    let mut faulty: BTreeSet<usize> = [
        &wrongly_background,
        &dropped_criteria,
        &shared_criteria,
        &without_reason,
    ]
    .into_iter()
    .flatten()
    .copied()
    .collect();
    for (child, owned) in response.children.iter().zip(&owners.works) {
        let without_part: BTreeSet<usize> = owned
            .requirements
            .iter()
            .filter(|(number, part)| part.is_none() && owners.works.iter().filter(|w| w.owns(**number)).count() > 1)
            .map(|(number, _)| *number)
            .collect();
        faulty.extend(&without_part);
        add(
            &mut faults,
            &without_part,
            &format!(
                "Items with several owners, where {:?} does not say its `part`",
                child.title
            ),
        );
    }
    let drawn = numbers_of(&|n| is_background(n) && is_open(n) && is_drawn_design(&items[n - 1], items));
    faulty.extend(&drawn);
    add(
        &mut faults,
        &drawn,
        "Fenced blocks of the proposed solution in `background`, which belong to the Work that builds what they show",
    );
    if open.is_none() {
        faults.extend(faults_of_phases(items, response, &owners));
    }
    faults.extend(entries.faults());
    if !items.iter().any(|i| is_owned(i.number)) {
        faults.push("No Work owns any item.".to_string());
    }

    if faults.is_empty() {
        tracing::debug!(
            item_count = items.len(),
            background_count = owners.background.len(),
            "decomposer: assign_items ok"
        );
        return Ok(owners);
    }
    let mut message = format!(
        "the reply does not assign the numbered items of the Plan correctly.\n{}",
        faults.join("\n")
    );
    for item in items.iter().filter(|i| missing.contains(&i.number)) {
        let quote = format!("\n[{}] {}", item.number, shorten(&item.text));
        if message.len() + quote.len() > RETRY_ERROR_MAX_BYTES {
            break;
        }
        message.push_str(&quote);
    }
    Err(Refused {
        why: message,
        asks_about: wrongly_background,
        owners,
        faulty,
    })
}

/// Per phase, one fault for success criteria at the wrong Works, and one for
/// items in the background although a Work builds the phase. The model likes to
/// call a task "covered" by another item. A phase that no Work builds can be
/// background as a whole, because the Plan can put it elsewhere.
///
/// The builders of a phase are the Works that own an item of it other than a
/// success criterion or its metadata. A success criterion with owners is misplaced when its
/// phase has builders and none of them owns it, as criterion or requirement. A
/// Work that owns only criteria of a phase is no builder: two criteria at the
/// wrong Work must not excuse each other.
fn faults_of_phases(items: &[PlanItem], response: &DecomposeResponse, owners: &Owners) -> Vec<String> {
    let mut phases: Vec<(&[Heading], Vec<&PlanItem>)> = Vec::new();
    for item in items {
        let Some(phase) = phase_of(item, items).filter(|_| !is_observed(item)) else {
            continue;
        };
        match phases.iter_mut().find(|(known, _)| *known == phase) {
            Some((_, members)) => members.push(item),
            None => phases.push((phase, vec![item])),
        }
    }

    let mut faults = Vec::new();
    for (phase, members) in phases {
        let (criteria, rest): (Vec<&PlanItem>, Vec<&PlanItem>) =
            members.into_iter().partition(|i| is_success_criterion(i, phase.len()));
        let tasks: Vec<&PlanItem> = rest.into_iter().filter(|i| !is_metadata(i)).collect();
        let dropped: BTreeSet<usize> = tasks
            .iter()
            .chain(&criteria)
            .map(|i| i.number)
            .filter(|n| owners.background.contains_key(n))
            .collect();
        let builds = |work: &OwnedItems| tasks.iter().any(|i| work.owns(i.number));
        let misplaced: BTreeSet<usize> = criteria
            .iter()
            .map(|i| i.number)
            .filter(|n| owners.works.iter().any(|w| w.owns(*n)))
            .filter(|n| !owners.works.iter().any(|w| w.owns(*n) && builds(w)))
            .collect();
        let builders: Vec<String> = response
            .children
            .iter()
            .zip(&owners.works)
            .filter(|(_, work)| builds(work))
            .map(|(child, _)| format!("{:?}", child.title))
            .collect();
        let Some(heading) = phase.last().filter(|_| !builders.is_empty()) else {
            continue;
        };
        if !dropped.is_empty() {
            faults.push(format!(
                "Items in `background` of a phase that Works build, also when another item says the same: {}. \
                 {:?} is built by {}.",
                as_ranges(&dropped),
                heading.text,
                builders.join(", ")
            ));
        }
        if !misplaced.is_empty() {
            faults.push(format!(
                "Success criteria that no Work building their phase owns: {}. {:?} is built by {}.",
                as_ranges(&misplaced),
                heading.text,
                builders.join(", ")
            ));
        }
    }
    faults
}

/// Whether `item` has a shape that a criterion, which is one line, would lose.
pub(crate) fn is_block(item: &PlanItem) -> bool {
    matches!(item.kind, ItemKind::Fence | ItemKind::Table | ItemKind::Quote)
}

/// Whether `item` is a diagram or code of the proposed solution. A fence outside
/// of it can be the output of a command.
fn is_drawn_design(item: &PlanItem, items: &[PlanItem]) -> bool {
    let headings = headings_below_title(item, items);
    item.kind == ItemKind::Fence
        && headings
            .iter()
            .any(|h| h.text.trim().eq_ignore_ascii_case("proposed solution"))
}

/// The headings of `item` down to the innermost "Phase N" or "Step N". The
/// title of the plan does not count.
pub(crate) fn phase_of<'a>(item: &'a PlanItem, items: &[PlanItem]) -> Option<&'a [Heading]> {
    let title_count = item.headings.len() - headings_below_title(item, items).len();
    let last = item.headings.iter().rposition(|h| {
        let text = h.text.to_lowercase();
        let mut words = text.split(|c: char| !c.is_alphanumeric()).filter(|w| !w.is_empty());
        matches!(words.next(), Some("phase" | "step"))
            && words
                .next()
                .is_some_and(|w| w.starts_with(|c: char| c.is_ascii_digit()))
    })?;
    (last >= title_count).then(|| &item.headings[..=last])
}

/// Whether "Success criteria" or "Acceptance criteria" begins a heading below
/// the phase, a lead-in, or the item itself, as in "**Success criteria:**
/// `otto ci` exits 0".
pub(crate) fn is_success_criterion(item: &PlanItem, phase_depth: usize) -> bool {
    let headings = item.headings[phase_depth..].iter().map(|h| &h.text);
    headings
        .chain(&item.context)
        .chain([&item.text])
        .any(|text| names_criteria(text))
}

pub(crate) fn names_criteria(text: &str) -> bool {
    let text = text.trim_start_matches(|c: char| !c.is_alphabetic()).to_lowercase();
    let labels = ["success criteri", "acceptance criteri"];
    labels.iter().any(|label| text.starts_with(label))
}

/// Whether `item` is a paragraph of nothing but lines such as "**Model:** opus",
/// which nobody can build. A bullet of that form counts as a task.
pub(crate) fn is_metadata(item: &PlanItem) -> bool {
    let is_note = |line: &str| line.trim().starts_with("**") && (is_about_the_phase(line) || is_short_note(line));
    item.kind == ItemKind::Paragraph && item.text.lines().all(is_note)
}

pub(crate) fn not_blank(text: &str) -> Option<&str> {
    Some(text.trim()).filter(|t| !t.is_empty())
}

pub(crate) fn join(first: String, second: String) -> String {
    format!("{first}; {second}")
}

fn shorten(text: &str) -> String {
    let line = one_line(text);
    match line.char_indices().nth(QUOTE_MAX_CHARS) {
        Some((end, _)) => format!("{}...", &line[..end]),
        None => line,
    }
}

pub(crate) fn one_line(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Reads numbers and ranges, and remembers the ones that are wrong.
struct EntryReader {
    item_count: usize,
    unreadable: Vec<String>,
    outside: Vec<String>,
}

impl EntryReader {
    fn new(item_count: usize) -> Self {
        Self {
            item_count,
            unreadable: Vec::new(),
            outside: Vec::new(),
        }
    }

    fn read(&mut self, entries: &[String]) -> BTreeSet<usize> {
        let mut numbers = BTreeSet::new();
        for entry in entries {
            let Some(range) = read_range(entry) else {
                self.unreadable.push(format!("{entry:?}"));
                continue;
            };
            let (first, last) = range.into_inner();
            if first == 0 || last > self.item_count {
                self.outside.push(format!("{entry:?}"));
            }
            numbers.extend(first.max(1)..=last.min(self.item_count));
        }
        numbers
    }

    fn faults(&self) -> Vec<String> {
        let mut faults = Vec::new();
        if !self.unreadable.is_empty() {
            let entries = self.unreadable.join(", ");
            faults.push(format!(
                "Entries that are neither a number nor a range such as \"21-24\": {entries}."
            ));
        }
        if !self.outside.is_empty() {
            let entries = self.outside.join(", ");
            faults.push(format!(
                "Entries outside the list, which goes from 1 to {}: {entries}.",
                self.item_count
            ));
        }
        faults
    }
}

pub(crate) fn read_range(entry: &str) -> Option<RangeInclusive<usize>> {
    let (first, last) = entry.split_once('-').unwrap_or((entry, entry));
    let first: usize = first.trim().parse().ok()?;
    let last: usize = last.trim().parse().ok()?;
    (first <= last).then_some(first..=last)
}

/// "3, 7-9", in the notation of the reply.
pub(crate) fn as_ranges(numbers: &BTreeSet<usize>) -> String {
    let mut ranges: Vec<(usize, usize)> = Vec::new();
    for &number in numbers {
        match ranges.last_mut() {
            Some((_, last)) if *last + 1 == number => *last = number,
            _ => ranges.push((number, number)),
        }
    }
    let texts = ranges.iter().map(|(first, last)| match first == last {
        true => first.to_string(),
        false => format!("{first}-{last}"),
    });
    texts.collect::<Vec<_>>().join(", ")
}

#[cfg(test)]
mod tests;
