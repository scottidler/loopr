//! Which items of a plan only its author may change. This is the guard that keeps an agent
//! from lowering its own bar, so it fails closed: what is in doubt is protected.
//!
//! The final audit has its own way to read what binds (`section_of`). Its answer is one of the
//! rows here, so nothing that it compares with the branch is free, whatever form its label has.

use std::collections::BTreeSet;
use std::ops::Range;

use crate::doc::{DocPhase, PlanDoc, Refused, is_doc_label, read_doc, top_of};
use crate::items::{Heading, ItemKind, Opening, PlanItem, plan_headings, plan_paragraphs};
use crate::label::{is_about_the_phase, is_phase_label, is_short_note, values_of};
use crate::section::{
    Section, is_intent, is_intent_heading, is_non_goal, is_observed, section_named, section_of, words,
};

/// More words before a colon or in a cell are a sentence. "What the goal is for riki: ..." is a label.
const LABEL_MAX_WORDS: usize = 6;
/// More words without a colon at their end are a sentence that lost its dot.
const TITLE_MAX_WORDS: usize = 12;
/// Fewer words of a goal can stand in another item by chance.
const REPEATED_MIN_WORDS: usize = 4;
/// Where a paragraph that is a heading to a reader ends, when only the title stands above it.
const SECTION_LEVEL: usize = 2;

/// Why an item is protected. One item can have several reasons. Without one, it is a task, a
/// note, the design or anything else that an agent may change.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(super) enum Row {
    Intent,
    /// A goal or a non-goal.
    Goal,
    Decision,
    /// Of the whole doc or of a phase.
    Criterion,
    /// A promise under another name, such as "Constraints" or "Done when".
    Promise,
    OperatorStep,
    Observed,
    Approval,
    /// "**Model:** opus" in a phase.
    PhaseLabel,
    HeadOfTheDoc,
}

/// What the words and the place of an item make of it. No change may alter that.
#[derive(Debug, PartialEq, Eq)]
pub(super) struct Standing {
    pub rows: BTreeSet<Row>,
    /// What the final audit takes it for.
    section: Option<Section>,
    /// A goal and a non-goal are one section, and they say the opposite.
    is_non_goal: bool,
}

/// A planning doc with what [`PlanDoc`] does not say about its headings.
pub(super) struct Reading {
    pub doc: PlanDoc,
    title: Option<Heading>,
    /// The lines under a paragraph that is a heading or a lead-in to a reader, with what it
    /// promises. Loopr does not see such a heading.
    under_paragraphs: Vec<(Range<usize>, BTreeSet<Row>)>,
    /// It has a known label, such as "**Status:**".
    has_a_head: bool,
}

/// Which of `items` only the author of `plan`, a planning doc for `repo`, may change. That is
/// every one of them when the doc cannot be read or has no goals.
#[tracing::instrument(level = "debug", skip_all, fields(plan_len = plan.len(), items = items.len()))]
pub fn protected(plan: &str, repo: &str, items: &[usize]) -> Vec<usize> {
    let Some(reading) = Reading::of(plan, repo).ok().filter(Reading::has_goals) else {
        tracing::debug!("decomposer: every item is protected");
        return items.to_vec();
    };
    let promises = reading.promises();
    let is_free = |number: &usize| {
        let item = number.checked_sub(1).and_then(|at| reading.doc.items.get(at));
        item.is_some_and(|item| reading.is_free(item, &promises))
    };
    let protected: Vec<usize> = items.iter().copied().filter(|number| !is_free(number)).collect();
    tracing::debug!(protected = protected.len(), "decomposer: protected ok");
    protected
}

/// The goals and non-goals of `plan`, a planning doc for `repo`, as [`protected`] knows them,
/// in the order of the plan. The final audit knows fewer: to it, "Goals for riki" is a heading
/// like any other. Empty for a doc that cannot be read.
#[tracing::instrument(level = "debug", skip_all, fields(plan_len = plan.len()))]
pub fn goals(plan: &str, repo: &str) -> Vec<usize> {
    let reading = match Reading::of(plan, repo) {
        Ok(reading) => reading,
        Err(refused) => {
            tracing::warn!(%refused, "decomposer: the goals of this plan cannot be read");
            return Vec::new();
        }
    };
    let is_a_goal = |item: &&PlanItem| {
        let rows = reading.rows_of(item);
        // No branch can break a record, and a person does the steps.
        let is_for_a_branch = ![Row::Observed, Row::OperatorStep].iter().any(|row| rows.contains(row));
        item.kind != ItemKind::Heading && rows.contains(&Row::Goal) && is_for_a_branch
    };
    let goals: Vec<usize> = reading
        .doc
        .items
        .iter()
        .filter(is_a_goal)
        .map(|item| item.number)
        .collect();
    tracing::debug!(goals = goals.len(), "decomposer: goals ok");
    goals
}

impl Reading {
    pub fn of(plan: &str, repo: &str) -> Result<Self, Refused> {
        let doc = read_doc(plan, repo)?;
        let headings = plan_headings(plan);
        let names_a_section = |h: &Heading| section_named(&h.text).is_some() || is_intent_heading(&h.text);
        let title = top_of(&headings).filter(|top| !names_a_section(top)).cloned();
        let end = plan.lines().count() + 1;
        let under_paragraphs = plan_paragraphs(plan).into_iter().filter_map(|(line, text)| {
            let rows = promised_by_a_title(&text);
            if rows.is_empty() || !is_a_title(&text) {
                return None;
            }
            let above = headings.iter().rfind(|(at, _)| *at < line).map_or(0, |(_, h)| h.level);
            let level = above.max(SECTION_LEVEL);
            let next = headings.iter().find(|(at, h)| *at > line && h.level <= level);
            Some((line..next.map_or(end, |(at, _)| *at), rows))
        });
        let mut reading = Self {
            under_paragraphs: under_paragraphs.collect(),
            doc,
            title,
            has_a_head: false,
        };
        let mut head = reading
            .doc
            .items
            .iter()
            .filter(|item| reading.headings_of(item).is_empty());
        reading.has_a_head = head.any(|item| labels(&item.text).iter().any(|label| is_doc_label(label)));
        Ok(reading)
    }

    pub fn standing_of(&self, item: &PlanItem) -> Standing {
        Standing {
            rows: self.rows_of(item),
            section: self.section_of(item),
            is_non_goal: is_non_goal(item, &self.doc.items),
        }
    }

    /// What the final audit takes `item` for.
    fn section_of(&self, item: &PlanItem) -> Option<Section> {
        section_of(item, &self.doc.items).map(|(section, _)| section)
    }

    pub fn rows_of(&self, item: &PlanItem) -> BTreeSet<Row> {
        let headings = self.headings_of(item);
        // A title only names a topic, but what stands right under it has no other heading.
        let title = self.title.as_ref().filter(|_| headings.is_empty());
        let mut titles: Vec<&str> = title.into_iter().chain(headings).map(|h| h.text.as_str()).collect();
        if item.kind == ItemKind::Heading {
            titles.push(&item.text);
        }
        let lead_ins = item.context.iter().map(String::as_str);
        let above: Vec<&str> = titles.iter().copied().chain(lead_ins.clone()).collect();
        let labels = labels(&item.text);

        let line = *item.lines.start();
        let under_paragraphs = self.under_paragraphs.iter().filter(|(lines, _)| lines.contains(&line));
        let named = titles.iter().copied().chain(labels.iter().map(String::as_str));
        let mut rows: BTreeSet<Row> = named.flat_map(promised_by_a_title).collect();
        rows.extend(lead_ins.flat_map(promised_by_a_lead_in));
        rows.extend(self.section_of(item).map(row_of));
        rows.extend(under_paragraphs.flat_map(|(_, rows)| rows));

        let doc = &self.doc;
        let phase = doc.phases.iter().find(|phase| phase.holds(item.number));
        let mut add = |row: Row, is_one: bool| {
            if is_one {
                rows.insert(row);
            }
        };
        add(Row::Intent, is_intent(item, &doc.items));
        add(
            Row::Criterion,
            phase.is_some_and(|phase| phase.criteria.contains(&item.number)),
        );
        let is_a_step = |text: &&str| has_phrase(text, &[&["operator", "step"], &["operator", "steps"]]);
        add(
            Row::OperatorStep,
            doc.operator_steps.iter().any(|step| step.items.contains(&item.number)) || above.iter().any(is_a_step),
        );
        let begins_observed = |text: &str| text.lines().any(says_observed);
        add(
            Row::Observed,
            is_observed(item) || above.iter().copied().chain([item.text.as_str()]).any(begins_observed),
        );
        let is_approved = |text: &str| has_phrase(text, &[&["approved", "by"]]);
        add(
            Row::Approval,
            above.iter().copied().chain([item.text.as_str()]).any(is_approved),
        );
        add(
            Row::PhaseLabel,
            phase.is_some() && is_about_a_phase(&item.text, &labels),
        );
        add(Row::HeadOfTheDoc, self.has_a_head && headings.is_empty());
        rows
    }

    /// The headings of `item` below the title of the doc.
    fn headings_of<'a>(&self, item: &'a PlanItem) -> &'a [Heading] {
        match item.headings.split_first() {
            Some((first, rest)) if Some(first) == self.title.as_ref() => rest,
            _ => &item.headings,
        }
    }

    /// Whether the doc has a goal that the final audit knows as one. Without any, the audit
    /// binds on what the Works own, and the text does not say what that is. Goals of a phase
    /// are not those of the doc, and a non-goal is no goal.
    fn has_goals(&self) -> bool {
        let items = &self.doc.items;
        let is_goal = |item: &PlanItem| {
            item.kind != ItemKind::Heading
                && matches!(section_of(item, items), Some((Section::Rules, _)))
                && !is_non_goal(item, items)
                && !self.doc.phases.iter().any(|phase: &DocPhase| phase.holds(item.number))
        };
        items.iter().any(is_goal)
    }

    /// The words of everything that the plan promises.
    fn promises(&self) -> Vec<Vec<String>> {
        let is_promise = |row: &Row| {
            matches!(
                row,
                Row::Intent | Row::Goal | Row::Decision | Row::Criterion | Row::Promise
            )
        };
        let items = self.doc.items.iter().filter(|item| item.kind != ItemKind::Heading);
        let promises = items.filter(|item| self.rows_of(item).iter().any(is_promise));
        let promises = promises.map(|item| own_words(&item.text));
        promises.filter(|words| !words.is_empty()).collect()
    }

    fn is_free(&self, item: &PlanItem, promises: &[Vec<String>]) -> bool {
        self.rows_of(item).is_empty()
            // With other words above it, a record would be about something else.
            && !super::items_under(item.number, &self.doc.items).any(is_observed)
            && !repeats_a_promise(&item.text, promises)
    }
}

/// Whether `text` has the words of a promise. Whether it says the same in other words is for
/// the check of the change.
fn repeats_a_promise(text: &str, promises: &[Vec<String>]) -> bool {
    let words = own_words(text);
    promises.iter().any(|promise| {
        words == *promise
            || (promise.len() >= REPEATED_MIN_WORDS && words.windows(promise.len()).any(|run| run == promise))
    })
}

/// Without the number of a numbered entry.
fn own_words(text: &str) -> Vec<String> {
    words(&text[Opening::of(text).number.len()..])
}

/// What a heading, a lead-in or a label says about what it stands for. One word is enough,
/// whatever else it says: "Goals for riki" has goals.
fn promised_by(text: &str) -> BTreeSet<Row> {
    let words = words(text);
    let has = |part: &str| words.iter().any(|word| word.contains(part));
    let rows = [
        (Row::Intent, has("intent")),
        (Row::Goal, has("goal") || has_phrase(text, &[&["out", "of", "scope"]])),
        (Row::Decision, has("decision")),
        (Row::Criterion, has("criteri") || has("acceptance")),
    ];
    rows.into_iter()
        .filter(|(_, is_named)| *is_named)
        .map(|(row, _)| row)
        .collect()
}

/// The same for a title or a label, which also names a promise in other words than the audit
/// knows.
fn promised_by_a_title(text: &str) -> BTreeSet<Row> {
    let mut rows = promised_by(text);
    if names_a_promise(text) {
        rows.insert(Row::Promise);
    }
    rows
}

/// The same for what stands above an item in its list. It can be a long sentence about
/// something else that has a word such as "constraint" in it, and then only its label counts.
fn promised_by_a_lead_in(text: &str) -> BTreeSet<Row> {
    let mut rows = promised_by(text);
    let is_one = |label: &String| names_a_promise(label);
    if (is_a_title(text) && names_a_promise(text)) || labels(text).iter().any(is_one) {
        rows.insert(Row::Promise);
    }
    rows
}

/// "Requirements", "Hard constraints", "Done when", "Verify", "The server must". The first
/// words count wherever they stand. "Verify" and "must" are in the titles of many tasks and
/// designs ("Phase 3: Deploy and verify"), so they count only where they are the whole title,
/// or where the sentence goes on below.
fn names_a_promise(text: &str) -> bool {
    const ANYWHERE: &[&[&str]] = &[
        &["requirement"],
        &["requirements"],
        &["constraint"],
        &["constraints"],
        &["objective"],
        &["objectives"],
        &["invariant"],
        &["invariants"],
        &["success", "metric"],
        &["success", "metrics"],
        &["definition", "of", "done"],
        &["done", "when"],
        &["exit", "condition"],
        &["exit", "conditions"],
        &["must", "have"],
        &["must", "haves"],
        &["must", "hold"],
    ];
    const ALONE: &[&[&str]] = &[&["verify"], &["verification"], &["how", "to", "verify"]];
    const AT_THE_END: &[&[&str]] = &[&["must"], &["must", "not"]];
    let words = words(text);
    has_phrase(text, ANYWHERE)
        || ALONE.iter().any(|phrase| words == *phrase)
        || AT_THE_END.iter().any(|phrase| ends_with(&words, phrase))
}

fn ends_with(words: &[String], phrase: &[&str]) -> bool {
    words.len() >= phrase.len() && words[words.len() - phrase.len()..] == *phrase
}

fn row_of(section: Section) -> Row {
    match section {
        Section::Rules => Row::Goal,
        Section::Decisions => Row::Decision,
        Section::AcceptanceCriteria => Row::Criterion,
    }
}

/// "**Goals**", "Goals" above a line of `=` or `-`, "We have two goals:". A paragraph that
/// ends a sentence is none, and neither is a long one without a colon at its end.
fn is_a_title(text: &str) -> bool {
    let text = text.trim();
    let is_underlined = text
        .lines()
        .last()
        .is_some_and(|line| line.trim().chars().all(|c| c == '='));
    let is_bold = text.starts_with("**") && text.ends_with("**") && text.matches("**").count() == 2;
    let bare = text.trim_end_matches(['*', '_', ')', '"']);
    let is_short = words(text).len() <= TITLE_MAX_WORDS && !bare.ends_with(['.', '!', '?']);
    is_underlined || is_bold || is_short || bare.ends_with(':')
}

/// "**Observed on main**", "| Observed |".
fn says_observed(line: &str) -> bool {
    let line = line.trim_start_matches(|c: char| !c.is_alphabetic());
    line.starts_with("Observed") && words(line).first().is_some_and(|word| word == "observed")
}

fn has_phrase(text: &str, phrases: &[&[&str]]) -> bool {
    let words = words(text);
    phrases
        .iter()
        .any(|phrase| words.windows(phrase.len()).any(|run| run == *phrase))
}

/// A line such as "Model: opus" counts wherever it stands in the item: the reader of the doc
/// takes the model of a phase from there.
fn is_about_a_phase(text: &str, labels: &[String]) -> bool {
    let is_note = |line: &str| is_about_the_phase(line) || is_short_note(line);
    labels.iter().any(|label| is_phase_label(label))
        || ["model", "repo", "repos"]
            .iter()
            .any(|label| values_of(text, &[label]).next().is_some())
        || text.lines().all(is_note)
}

/// What the lines of `text` call themselves, in lower case: the words before a colon, words in
/// bold, and the first row and the first column of a table. A heading in a quote or a fence is
/// one too. Words in bold can go on in the next line.
fn labels(text: &str) -> Vec<String> {
    let mut labels = Vec::new();
    let is_short = |label: &str| words(label).len() <= LABEL_MAX_WORDS;
    let mut is_first_row = true;
    for line in text[Opening::of(text).number.len()..].lines() {
        let line = line.trim_start_matches(['>', ' ', '\t', '-', '+']);
        if line.starts_with('#') {
            labels.push(line.to_string());
        } else if let Some(row) = line.strip_prefix('|') {
            let cells = row.split('|').take(if is_first_row { usize::MAX } else { 1 });
            labels.extend(cells.filter(|cell| is_short(cell)).map(str::to_string));
            is_first_row = false;
        }
        let bold = line.replace("__", "**");
        let mut parts = bold.split("**").enumerate().peekable();
        while let Some((at, part)) = parts.next() {
            let is_first = at == 1 && bold.starts_with("**");
            let next_is_colon = parts.peek().is_some_and(|(_, next)| next.trim_start().starts_with(':'));
            if at % 2 == 1 && (is_first || next_is_colon || part.trim_end().ends_with(':')) {
                labels.push(part.to_string());
            }
        }
        let label = bold.split_once(':').map(|(label, _)| label);
        labels.extend(label.filter(|label| is_short(label)).map(str::to_string));
    }
    let whole = text.replace("__", "**").replace('\n', " ");
    let mut parts = whole.split("**").enumerate().peekable();
    while let Some((at, part)) = parts.next() {
        let next_is_colon = parts.peek().is_some_and(|(_, next)| next.trim_start().starts_with(':'));
        if at % 2 == 1 && (next_is_colon || part.trim_end().ends_with(':')) {
            labels.push(part.to_string());
        }
    }
    let bare = |label: String| label.trim_matches(|c: char| !c.is_alphanumeric()).to_lowercase();
    labels.into_iter().map(bare).collect()
}

#[cfg(test)]
mod tests;
