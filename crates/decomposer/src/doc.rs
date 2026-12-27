//! Reads a planning doc as `/plan:create` writes it: its phases in their order,
//! what each one has to build and to show, and the steps that are for a person.
//! Everything is read from the headings, the labels and fixed words. A doc that
//! loopr cannot build phase by phase is refused, with every reason at once.
//!
//! The items keep the numbers of [`plan_items`], so what is known about an item
//! elsewhere holds here too.

mod background;
mod heading;
mod refusal;
mod repo;
mod step;
mod wording;

use std::collections::HashSet;
use std::ops::Range;

use crate::items::{Heading, ItemKind, PlanItem, plan_headings, plan_items};
use crate::label::{is_about_the_phase, label_value, value_of};
use crate::owners::{is_metadata, is_success_criterion, one_line};
use crate::section::{is_observed, words};

use domain::{SourceDoc, SourcePhase};
use heading::{Mark, holds_no_phases, mark_of, names_several_phases};
use step::{Draft, Milestone, is_marked_for_a_person, model_is_a_person, place_of};

pub use refusal::{Refusal, Refused};

/// A planning doc that can be built phase by phase.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlanDoc {
    /// Its first heading.
    pub title: String,
    /// All items of the doc. The other lists have their numbers. What is in no
    /// phase and in no operator step is about the whole doc.
    pub items: Vec<PlanItem>,
    /// In the order of the doc. Never empty.
    pub phases: Vec<DocPhase>,
    pub operator_steps: Vec<OperatorStep>,
}

/// One phase. Each of its items is in exactly one of the lists.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DocPhase {
    /// Its whole heading, such as "Phase 3: Read the doc". No other phase has the
    /// same one, but two can share a number.
    pub heading: String,
    pub line: usize,
    /// The value of its `Model:` line, as written.
    pub model: Option<String>,
    /// What to build. Never empty.
    pub tasks: Vec<usize>,
    /// Its success criteria. Never empty.
    pub criteria: Vec<usize>,
    /// Nothing to build or to check: its `Model:` line and the like, an approval,
    /// and what was "Observed on main".
    pub notes: Vec<usize>,
}

/// Something that a person does. No Work may own it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OperatorStep {
    /// Its heading, or its first words when it stands inside a phase.
    pub title: String,
    pub line: usize,
    pub place: Place,
    pub items: Vec<usize>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Place {
    BeforeTheFirstPhase,
    AfterTheLastPhase,
}

impl PlanDoc {
    /// What a Plan for the repo `repo` keeps of the doc, beside its text.
    pub fn source(&self, repo: &str) -> SourceDoc {
        let phases = self.phases.iter().map(|phase| SourcePhase {
            heading: phase.heading.clone(),
            model: phase.model.clone(),
        });
        let steps = |place: Place| {
            let steps = self.operator_steps.iter().filter(|step| step.place == place);
            steps.map(|step| step.title.clone()).collect()
        };
        SourceDoc {
            title: self.title.clone(),
            repo: repo.to_string(),
            phases: phases.collect(),
            steps_before: steps(Place::BeforeTheFirstPhase),
            steps_after: steps(Place::AfterTheLastPhase),
        }
    }
}

impl DocPhase {
    pub(crate) fn holds(&self, number: usize) -> bool {
        [&self.tasks, &self.criteria, &self.notes]
            .iter()
            .any(|list| list.contains(&number))
    }
}

/// Read `doc`, a plan for the repo `target` ("org/name", or only the name when
/// nothing else is known).
#[tracing::instrument(level = "debug", skip_all, fields(doc_len = doc.len(), target = %target))]
pub fn read_doc(doc: &str, target: &str) -> Result<PlanDoc, Refused> {
    let items = plan_items(doc);
    let headings = plan_headings(doc);
    let title = title_of(&headings);
    let author = head_value(&items, title, "author").and_then(first_name);
    let sections = read_sections(doc, &headings, title);
    let owned = |section: &Section| -> Vec<&PlanItem> {
        items
            .iter()
            .filter(|item| innermost(&sections, *item.lines.start()).is_some_and(|s| s.line == section.line))
            .collect()
    };

    let mut refusals = Vec::new();
    let mut drafts = Vec::new();
    let mut milestones = Vec::new();
    let mut phases: Vec<DocPhase> = Vec::new();
    for section in &sections {
        let own = owned(section);
        let has_nested = |is_kind: fn(&Mark) -> bool| {
            let mut nested = sections
                .iter()
                .filter(|s| s.line != section.line && section.lines.contains(&s.line));
            nested.any(|s| is_kind(&s.mark))
        };
        match &section.mark {
            Mark::Step(id) => {
                // "Operator steps" above "Operator step 1" is only a title.
                if !has_nested(|m| matches!(m, Mark::Step(_))) {
                    drafts.push(Draft::of_section(section, id.clone(), phases.len(), &own));
                }
            }
            Mark::Phase(id) => {
                let depth = section.level;
                let is_criterion = |item: &&PlanItem| is_success_criterion(item, depth_of(item, depth));
                let has_tasks = own.iter().any(|i| i.kind == ItemKind::Entry) || own.iter().any(is_criterion);
                if !has_tasks && has_nested(|m| matches!(m, Mark::Phase(_))) {
                    continue;
                }
                let model = own.iter().find_map(|i| value_of(&i.text, &["model"]));
                if is_marked_for_a_person(&section.heading) || model.is_some_and(model_is_a_person) {
                    milestones.push(Milestone::step(id, phases.len()));
                    drafts.push(Draft::of_section(section, None, phases.len(), &own));
                    continue;
                }
                milestones.push(Milestone::phase(id, phases.len()));
                let parts = sort_items(&own, depth);
                for step in parts.steps {
                    drafts.push(Draft::inside_a_phase(step, phases.len() + 1));
                }
                let phase = DocPhase {
                    heading: section.heading.clone(),
                    line: section.line,
                    model: model.map(str::to_string),
                    tasks: parts.tasks,
                    criteria: parts.criteria,
                    notes: parts.notes,
                };
                refusals.extend(faults_of(&phase, &own, target, author.as_deref()));
                phases.push(phase);
            }
        }
    }

    let mut known = HashSet::new();
    let doubled = phases.iter().filter(|p| !known.insert(p.heading.to_lowercase()));
    refusals.extend(doubled.map(|p| Refusal::SameHeading {
        phase: p.heading.clone(),
        line: p.line,
    }));
    refusals.extend(merged_phases(&headings, title, &items, &sections));
    if phases.is_empty() {
        refusals.insert(0, Refusal::NoPhase);
    }
    let mut operator_steps = Vec::new();
    for draft in &drafts {
        match place_of(draft, &drafts, &milestones, &phases) {
            Ok(place) => operator_steps.push(OperatorStep {
                title: draft.title.clone(),
                line: draft.line,
                place,
                items: draft.items.clone(),
            }),
            Err(refusal) => refusals.push(refusal),
        }
    }
    refusals.extend(open_questions(&items, title));
    refusals.extend(built_already(&items, title));

    if !refusals.is_empty() {
        tracing::debug!(refusals = refusals.len(), "decomposer: read_doc refused");
        return Err(Refused(refusals));
    }
    tracing::debug!(
        phases = phases.len(),
        operator_steps = operator_steps.len(),
        "decomposer: read_doc ok"
    );
    let first = headings.first().map(|(_, heading)| one_line(&heading.text));
    Ok(PlanDoc {
        title: first.unwrap_or_default(),
        items,
        phases,
        operator_steps,
    })
}

/// A heading that begins a phase or an operator step.
struct Section {
    mark: Mark,
    heading: String,
    level: usize,
    line: usize,
    /// From its heading to the next one that is not below it.
    lines: Range<usize>,
}

fn read_sections(doc: &str, headings: &[(usize, Heading)], title: Option<&Heading>) -> Vec<Section> {
    let end_of_doc = doc.lines().count() + 1;
    let mut above: Vec<&Heading> = Vec::new();
    let mut sections = Vec::new();
    for (index, (line, heading)) in headings.iter().enumerate() {
        above.retain(|h| h.level < heading.level);
        let is_title = index == 0 && title.is_some();
        let is_only_talk =
            |mark: &Mark| matches!(mark, Mark::Phase(_)) && holds_no_phases(above.iter().map(|h| h.text.as_str()));
        if let Some(mark) = mark_of(&heading.text).filter(|mark| !is_title && !is_only_talk(mark)) {
            let next = headings[index + 1..].iter().find(|(_, h)| h.level <= heading.level);
            sections.push(Section {
                mark,
                heading: one_line(&heading.text),
                level: heading.level,
                line: *line,
                lines: *line..next.map_or(end_of_doc, |(line, _)| *line),
            });
        }
        if !is_title {
            above.push(heading);
        }
    }
    sections
}

fn innermost(sections: &[Section], line: usize) -> Option<&Section> {
    sections.iter().rfind(|s| s.lines.contains(&line))
}

/// A first heading of level 1 is the title, unless there is another one.
fn title_of(headings: &[(usize, Heading)]) -> Option<&Heading> {
    let (_, first) = headings.first()?;
    let is_only = headings.iter().filter(|(_, h)| h.level == 1).count() == 1;
    (first.level == 1 && is_only).then_some(first)
}

/// How many headings of `item` go down to a phase of this level.
fn depth_of(item: &PlanItem, level: usize) -> usize {
    item.headings.iter().take_while(|h| h.level <= level).count()
}

struct Parts<'a> {
    tasks: Vec<usize>,
    criteria: Vec<usize>,
    notes: Vec<usize>,
    steps: Vec<Vec<&'a PlanItem>>,
}

fn sort_items<'a>(own: &[&'a PlanItem], level: usize) -> Parts<'a> {
    let mut parts = Parts {
        tasks: Vec::new(),
        criteria: Vec::new(),
        notes: Vec::new(),
        steps: Vec::new(),
    };
    // "Success criteria:" alone, whose criteria are the paragraphs after it.
    let mut open_label: Option<&PlanItem> = None;
    for &item in own {
        let is_lone_label =
            label_value(&item.text).is_some_and(|(_, value)| value.is_empty()) && item.text.lines().count() == 1;
        let is_criterion = is_success_criterion(item, depth_of(item, level));
        let continues_label = item.kind == ItemKind::Paragraph
            && !is_lone_label
            && open_label.is_some_and(|label| label.headings == item.headings && label.context == item.context);
        let is_step = |text: &String| matches!(mark_of(text), Some(Mark::Step(_)));
        let list = if is_observed(item) {
            &mut parts.notes
        } else if is_step(&item.text) {
            parts.steps.push(vec![item]);
            open_label = None;
            continue;
        } else if item.context.iter().any(is_step) {
            // What stands under one step belongs to it.
            match parts
                .steps
                .last_mut()
                .filter(|step| item.context.contains(&step[0].text))
            {
                Some(step) => step.push(item),
                None => parts.steps.push(vec![item]),
            }
            open_label = None;
            continue;
        } else if is_criterion && is_lone_label {
            open_label = Some(item);
            parts.notes.push(item.number);
            continue;
        } else if is_criterion || continues_label {
            &mut parts.criteria
        } else if item.kind == ItemKind::Heading || is_note(item) {
            &mut parts.notes
        } else {
            &mut parts.tasks
        };
        list.push(item.number);
        if !continues_label && !is_observed(item) {
            open_label = None;
        }
    }
    parts
}

/// "**Model:** opus", as a paragraph or as a bullet, or a yes on record.
fn is_note(item: &PlanItem) -> bool {
    is_metadata(item) || wording::records_an_approval(&item.text) || item.text.lines().all(is_about_the_phase)
}

fn faults_of(phase: &DocPhase, own: &[&PlanItem], target: &str, author: Option<&str>) -> Vec<Refusal> {
    let name = || phase.heading.clone();
    let mut faults = Vec::new();
    if phase.tasks.is_empty() {
        faults.push(Refusal::NoTask { phase: name() });
    }
    if phase.criteria.is_empty() {
        faults.push(Refusal::NoCriterion { phase: name() });
    }

    // What was observed says nothing about what the phase waits for, and what a
    // person does is not built.
    let lists = [&phase.tasks, &phase.criteria, &phase.notes];
    let texts = || {
        let items = own
            .iter()
            .filter(|item| !is_observed(item) && lists.iter().any(|list| list.contains(&item.number)));
        [phase.heading.as_str()]
            .into_iter()
            .chain(items.map(|i| i.text.as_str()))
    };
    let model_and_tasks = own
        .iter()
        .filter(|i| phase.tasks.contains(&i.number))
        .map(|i| i.text.as_str());
    let mut about_code = [phase.heading.as_str()]
        .into_iter()
        .chain(phase.model.as_deref())
        .chain(model_and_tasks);
    if let Some(words) = about_code.find_map(wording::says_no_code) {
        faults.push(Refusal::BuildsNothing { phase: name(), words });
    }
    if !texts().any(wording::records_an_approval)
        && let Some(words) = texts().find_map(|text| wording::waits_for_a_yes(text, author))
    {
        faults.push(Refusal::NotApproved { phase: name(), words });
    }
    let named = own.iter().filter_map(|i| value_of(&i.text, &["repo", "repos"]));
    let others: Vec<String> = named.flat_map(|value| repo::others(value, target)).collect();
    if !others.is_empty() {
        faults.push(Refusal::OtherRepo {
            phase: name(),
            repo: others.join(", "),
            target: target.to_string(),
        });
    }
    faults
}

/// "Phase 1 and 2: ..." with success criteria under it is no phase of its own.
/// Without a word about it, what it asks for would be in no Work.
fn merged_phases(
    headings: &[(usize, Heading)],
    title: Option<&Heading>,
    items: &[PlanItem],
    sections: &[Section],
) -> Vec<Refusal> {
    let mut faults = Vec::new();
    for (index, (line, heading)) in headings.iter().enumerate() {
        let is_title = index == 0 && title.is_some();
        if is_title || !names_several_phases(&heading.text) || innermost(sections, *line).is_some() {
            continue;
        }
        let next = headings[index + 1..].iter().find(|(_, h)| h.level <= heading.level);
        let lines = *line..next.map_or(usize::MAX, |(line, _)| *line);
        let has_criterion = items
            .iter()
            .filter(|i| lines.contains(i.lines.start()) && innermost(sections, *i.lines.start()).is_none())
            .any(|i| {
                let depth = depth_of(i, heading.level);
                !holds_no_phases(i.headings[..depth].iter().map(|h| h.text.as_str())) && is_success_criterion(i, depth)
            });
        if has_criterion {
            faults.push(Refusal::SeveralPhases {
                heading: heading.text.clone(),
            });
        }
    }
    faults
}

/// The value of a line at the top of the doc, such as "**Status:** Draft". The
/// lines of a front matter have no bold labels.
fn head_value<'a>(items: &'a [PlanItem], title: Option<&Heading>, label: &str) -> Option<&'a str> {
    let is_at_the_top = |item: &&PlanItem| match item.headings.as_slice() {
        [] => true,
        [only] => Some(only) == title,
        _ => false,
    };
    let lines = items.iter().filter(is_at_the_top).flat_map(|item| item.text.lines());
    let mut values = lines.filter_map(label_value).filter(|(known, _)| known == label);
    values.next().map(|(_, value)| value)
}

fn first_name(author: &str) -> Option<String> {
    words(author).into_iter().next()
}

fn open_questions(items: &[PlanItem], title: Option<&Heading>) -> Option<Refusal> {
    let is_open = |item: &&PlanItem| {
        let mut headings = item.headings.iter().filter(|h| Some(*h) != title);
        headings.any(|h| wording::names_open_questions(&h.text)) && !wording::is_none(&item.text)
    };
    let mut open = items.iter().filter(is_open);
    let first = open.next()?;
    Some(Refusal::OpenQuestions {
        count: 1 + open.count(),
        first: one_line(&first.text),
    })
}

fn built_already(items: &[PlanItem], title: Option<&Heading>) -> Option<Refusal> {
    let status = head_value(items, title, "status")?;
    wording::is_finished(status).then(|| Refusal::Finished {
        status: status.to_string(),
    })
}

#[cfg(test)]
mod tests;
