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
use crate::label::{is_about_the_phase, is_short_note, label_value, values_of};
use crate::owners::{is_metadata, is_success_criterion, names_criteria, one_line};
use crate::section::{is_intent_heading, is_mixed_intent, is_observed, words};

use domain::{SourceDoc, SourcePhase};
use heading::{Mark, holds_no_phases, is_not_chosen, mark_of, names_several_phases, names_the_steps};
use step::{Draft, Milestone, is_marked_for_a_person, model_is_a_person, place_of};

pub(crate) use background::is_doc_label;
pub(crate) use heading::{names_a_plan, split_id};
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
    /// The "3" of "Phase 3: Read the doc", as written.
    pub(crate) fn id(&self) -> Option<&str> {
        let text = self.heading.trim_start_matches(|c: char| !c.is_alphabetic());
        let (_, rest) = text.split_once(char::is_whitespace)?;
        split_id(rest.trim_start_matches(['*', '`', ' '])).map(|(id, _)| id)
    }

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
    let top = top_of(&headings);
    let author = head_value(&items, top, "author").and_then(first_name);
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
    // The headings and lines of each phase, also of one that a person does.
    let mut phase_sections: Vec<&Section> = Vec::new();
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
                let (steps, rest) = steps_in(section, &own);
                drafts.extend(
                    steps
                        .into_iter()
                        .map(|step| Draft::of_items(step, section, phases.len())),
                );
                // "Operator steps" above "Operator step 1" is only a title.
                if !has_nested(|m| matches!(m, Mark::Step(_))) {
                    let own = rest;
                    drafts.push(Draft::of_section(section, id.clone(), phases.len(), &own));
                }
            }
            Mark::Phase(id) => {
                let depth = section.level;
                let is_criterion = |item: &&PlanItem| shows_that_it_is_done(item, depth);
                let has_tasks = own.iter().any(|i| i.kind == ItemKind::Entry) || own.iter().any(is_criterion);
                if !has_tasks && has_nested(|m| matches!(m, Mark::Phase(_))) {
                    continue;
                }
                phase_sections.push(section);
                // What stands in a fence is an example. It says nothing about the phase.
                let said = own.iter().filter(|i| i.kind != ItemKind::Fence);
                let model = said.flat_map(|i| values_of(&i.text, &["model"])).next();
                if is_marked_for_a_person(&section.heading) || model.is_some_and(model_is_a_person) {
                    milestones.push(Milestone::step(id, phases.len()));
                    drafts.push(Draft::of_section(section, None, phases.len(), &own));
                    continue;
                }
                milestones.push(Milestone::phase(id, phases.len()));
                let parts = sort_items(&own, section);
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
                refusals.extend(faults_of(&phase, depth, &own, target, author.as_deref()));
                phases.push(phase);
            }
        }
    }

    // Steps that stand under none of these headings, such as a bullet of "Rollout".
    let is_loose = |item: &&PlanItem| {
        innermost(&sections, *item.lines.start()).is_none()
            && !holds_no_phases(item.headings.iter().map(|h| h.text.as_str()))
    };
    let (steps, _) = steps_among(items.iter().filter(is_loose), |_| false);
    for step in steps {
        let line = *step[0].lines.start();
        let before = phases.iter().filter(|phase| phase.line < line).count();
        drafts.push(Draft::inside_a_phase(step, before));
    }

    let mut known = HashSet::new();
    let doubled = phases.iter().filter(|p| !known.insert(p.heading.to_lowercase()));
    refusals.extend(doubled.map(|p| Refusal::SameHeading {
        phase: p.heading.clone(),
        line: p.line,
    }));
    refusals.extend(merged_phases(&headings, title, &items, &sections));
    refusals.extend(intent_faults(&headings, title, &phase_sections));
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
    refusals.extend(built_already(&items, top));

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
        let is_only_talk = |mark: &Mark| {
            let mut above = above.iter().map(|h| h.text.as_str());
            match mark {
                Mark::Phase(_) => holds_no_phases(above),
                // Under "Risks" a step can be meant. It is refused rather than passed over.
                Mark::Step(_) => above.any(is_not_chosen),
            }
        };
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

/// A section with nothing in it has its heading as its only item.
fn is_heading_of(section: &Section, item: &PlanItem) -> bool {
    *item.lines.start() == section.line
}

fn innermost(sections: &[Section], line: usize) -> Option<&Section> {
    sections.iter().rfind(|s| s.lines.contains(&line))
}

/// A first heading of level 1, unless there is another one.
pub(crate) fn top_of(headings: &[(usize, Heading)]) -> Option<&Heading> {
    let (_, first) = headings.first()?;
    let is_only = headings.iter().filter(|(_, h)| h.level == 1).count() == 1;
    (first.level == 1 && is_only).then_some(first)
}

/// The top heading is the title, unless it is the only phase of the doc.
fn title_of(headings: &[(usize, Heading)]) -> Option<&Heading> {
    let is_phase = |heading: &Heading| matches!(mark_of(&heading.text), Some(Mark::Phase(_)));
    let has_phases = headings.iter().skip(1).any(|(_, h)| is_phase(h));
    top_of(headings).filter(|top| has_phases || !is_phase(top))
}

/// How many headings of `item` go down to a phase of this level.
fn depth_of(item: &PlanItem, level: usize) -> usize {
    item.headings.iter().take_while(|h| h.level <= level).count()
}

/// The operator steps that stand as items in the section of one, and what is left. Under
/// "Operator steps" each item that says when it is due is one.
fn steps_in<'a>(section: &Section, own: &[&'a PlanItem]) -> (Vec<Vec<&'a PlanItem>>, Vec<&'a PlanItem>) {
    let holds_several = names_the_steps(&section.heading);
    let (heading, own): (Vec<&PlanItem>, Vec<&PlanItem>) =
        own.iter().copied().partition(|item| is_heading_of(section, item));
    let (steps, rest) = steps_among(own.into_iter(), |text| holds_several && step::says_when(text));
    (steps, [heading, rest].concat())
}

/// The items that are marked as an operator step, or that `is_due` knows as one, each with
/// what stands under it, and what is left.
fn steps_among<'a>(
    items: impl Iterator<Item = &'a PlanItem>,
    is_due: impl Fn(&str) -> bool,
) -> (Vec<Vec<&'a PlanItem>>, Vec<&'a PlanItem>) {
    let is_step = |text: &String| matches!(mark_of(text), Some(Mark::Step(_))) || is_due(text);
    let mut steps: Vec<Vec<&PlanItem>> = Vec::new();
    let mut rest = Vec::new();
    for item in items {
        match steps.last_mut().filter(|step| item.context.contains(&step[0].text)) {
            Some(step) => step.push(item),
            None if !is_observed(item) && item.context.iter().chain([&item.text]).any(is_step) => {
                steps.push(vec![item])
            }
            None => rest.push(item),
        }
    }
    (steps, rest)
}

/// Whether `item` says when the phase is done: a heading alone does not, and "None." does
/// not either.
fn shows_that_it_is_done(item: &PlanItem, level: usize) -> bool {
    let value = label_value(&item.text).filter(|(label, _)| label.contains("criteri"));
    let words = value.map_or(item.text.as_str(), |(_, value)| value);
    let depth = depth_of(item, level);
    let is_named = match item.kind {
        ItemKind::Heading => item.headings[depth..].iter().any(|h| names_criteria(&h.text)),
        _ => is_success_criterion(item, depth),
    };
    is_named && !wording::is_none(words)
}

struct Parts<'a> {
    tasks: Vec<usize>,
    criteria: Vec<usize>,
    notes: Vec<usize>,
    steps: Vec<Vec<&'a PlanItem>>,
}

fn sort_items<'a>(own: &[&'a PlanItem], section: &Section) -> Parts<'a> {
    let mut parts = Parts {
        tasks: Vec::new(),
        criteria: Vec::new(),
        notes: Vec::new(),
        steps: Vec::new(),
    };
    // "Success criteria:" alone, whose criteria are the paragraphs after it.
    let mut open_label: Option<&PlanItem> = None;
    let level = section.level;
    for &item in own {
        let is_lone_label =
            label_value(&item.text).is_some_and(|(_, value)| value.is_empty()) && item.text.lines().count() == 1;
        let is_criterion = is_success_criterion(item, depth_of(item, level));
        let is_met = shows_that_it_is_done(item, level);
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
        } else if is_met || continues_label {
            &mut parts.criteria
        } else if is_criterion || is_note(item) || is_heading_of(section, item) {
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
    let is_all_notes = |text: &str| text.lines().all(|line| is_about_the_phase(line) || is_short_note(line));
    is_metadata(item)
        || item.text.lines().all(is_about_the_phase)
        || wording::before_the_approval(&item.text).is_some_and(is_all_notes)
}

fn faults_of(phase: &DocPhase, level: usize, own: &[&PlanItem], target: &str, author: Option<&str>) -> Vec<Refusal> {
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
    // What stands in a fence is an example, also when it is a yes.
    let said = || {
        let items = own.iter().filter(|item| {
            let is_listed = lists.iter().any(|list| list.contains(&item.number));
            is_listed && !is_observed(item) && item.kind != ItemKind::Fence
        });
        items.copied()
    };
    // A yes can be asked for by a heading or a lead-in too.
    let texts = said().flat_map(|item| {
        let headings = item.headings[depth_of(item, level)..].iter().map(|h| &h.text);
        headings.chain(&item.context).chain([&item.text])
    });
    let mut texts = [&phase.heading].into_iter().chain(texts);
    let model_and_tasks = said()
        .filter(|i| phase.tasks.contains(&i.number))
        .map(|i| i.text.as_str());
    let mut about_code = [phase.heading.as_str()]
        .into_iter()
        .chain(phase.model.as_deref())
        .chain(model_and_tasks);
    if let Some(words) = about_code.find_map(wording::says_no_code) {
        faults.push(Refusal::BuildsNothing { phase: name(), words });
    }
    let is_approved = said().any(|item| wording::before_the_approval(&item.text).is_some());
    if !is_approved && let Some(words) = texts.find_map(|text| wording::waits_for_a_yes(text, author)) {
        faults.push(Refusal::NotApproved { phase: name(), words });
    }
    let named = said().flat_map(|i| values_of(&i.text, &["repo", "repos"]));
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

/// An Intent that shares a heading with what binds, or that stands inside a phase. The
/// heading of a phase names what to build, so it is not one that is shared.
fn intent_faults(headings: &[(usize, Heading)], title: Option<&Heading>, phases: &[&Section]) -> Vec<Refusal> {
    let mut faults = Vec::new();
    for (line, heading) in headings {
        if Some(heading) != title && mark_of(&heading.text).is_none() && is_mixed_intent(&heading.text) {
            faults.push(Refusal::MixedIntent {
                heading: one_line(&heading.text),
            });
        }
        let phase = phases.iter().find(|phase| phase.lines.contains(line));
        if let Some(phase) = phase.filter(|_| is_intent_heading(&heading.text)) {
            faults.push(Refusal::IntentInPhase {
                phase: phase.heading.clone(),
                heading: one_line(&heading.text),
            });
        }
    }
    faults
}

/// The value of a line at the top of the doc, such as "**Status:** Draft". The
/// lines of a front matter have no bold labels.
fn head_value<'a>(items: &'a [PlanItem], top: Option<&Heading>, label: &str) -> Option<&'a str> {
    let is_at_the_top = |item: &&PlanItem| match item.headings.as_slice() {
        [] => true,
        [only] => Some(only) == top,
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
    // "Which version:" with "None." under it is still a question.
    let question = |item: &PlanItem| -> Option<String> {
        let mut headings = item.headings.iter().filter(|h| Some(*h) != title).map(|h| &h.text);
        headings.find(|heading| wording::names_open_questions(heading))?;
        let mut words = [&item.text].into_iter().chain(headings).chain(&item.context);
        words.find(|text| !wording::is_none(text)).map(|text| one_line(text))
    };
    let mut open = items.iter().filter_map(question);
    let first = open.next()?;
    Some(Refusal::OpenQuestions {
        count: 1 + open.count(),
        first,
    })
}

fn built_already(items: &[PlanItem], top: Option<&Heading>) -> Option<Refusal> {
    let status = head_value(items, top, "status")?;
    wording::is_finished(status).then(|| Refusal::Finished {
        status: status.to_string(),
    })
}

#[cfg(test)]
mod tests;
