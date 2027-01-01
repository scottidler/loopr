//! Which items of the plan the final audit compares with the merged branch.

use domain::{AuditSentence, DocSentence, SentenceKind, Work};

use crate::copy::{headings_below_title, path};
use crate::items::{PlanItem, number_items, plan_items};
use crate::section::{Section, is_beyond_a_work, is_intent, is_observed, section_of};

/// The plan with `[N]` in front of each item, the numbers of [`binding_sentences`].
pub fn numbered_plan(plan: &str) -> String {
    number_items(plan, &plan_items(plan))
}

/// The goals and non-goals of `plan`, then its decisions, then its acceptance
/// criteria, each in the order of the plan. The form of an item does not matter: a
/// table is one. `works` are those of the Plan.
///
/// - What was observed is left out, also under the goals, and so is the Intent.
/// - A criterion that no Work owns and that no branch can show is left out, such as
///   "After the install, ...".
/// - In a plan without goals and non-goals, the items that the Works own come
///   first. When none is recorded as owned, as for a goal of one item, all items do.
/// - It is never empty: words that make no item are one sentence.
#[tracing::instrument(level = "debug", skip_all, fields(plan_len = plan.len(), works = works.len()))]
pub fn binding_sentences(plan: &str, works: &[Work]) -> Vec<AuditSentence> {
    let items = plan_items(plan);
    if items.is_empty() {
        return vec![sentence(1, SentenceKind::Requirement, String::new(), plan.trim())];
    }
    let is_owned = |item: &PlanItem| {
        let number = &item.number;
        let owns = |w: &Work| w.plan_requirements.contains(number) || w.plan_criteria.contains(number);
        works.iter().any(owns)
    };

    let mut sentences = Vec::new();
    let mut others = Vec::new();
    let binds_nobody = |item: &PlanItem| is_observed(item) || is_intent(item, &items);
    let says_something = !items.iter().all(binds_nobody);
    for item in items.iter().filter(|item| !says_something || !binds_nobody(item)) {
        match section_of(item, &items) {
            Some((Section::AcceptanceCriteria, _)) if !is_owned(item) && is_beyond_a_work(item) => {}
            Some((section, heading)) => {
                sentences.push(sentence(item.number, kind_of(section), heading, &item.text));
            }
            None => others.push(item),
        }
    }
    if !sentences.iter().any(|s| s.kind == SentenceKind::Rule) {
        let nothing_is_owned = !items.iter().any(is_owned);
        let requirements = others.into_iter().filter(|i| nothing_is_owned || is_owned(i));
        sentences.extend(
            requirements.map(|item| sentence(item.number, SentenceKind::Requirement, place(item, &items), &item.text)),
        );
    }
    sentences.sort_by_key(|s| {
        let first = match s.kind {
            SentenceKind::Rule | SentenceKind::Requirement => 0,
            SentenceKind::Decision => 1,
            SentenceKind::Criterion => 2,
        };
        (first, s.number)
    });
    tracing::debug!(sentences = sentences.len(), "decomposer: binding_sentences ok");
    sentences
}

/// The items of `plan` with these numbers, whatever they are, in the order of the plan.
/// Words that make no item are number 1.
pub fn sentences_named(plan: &str, numbers: &[usize]) -> Vec<AuditSentence> {
    let items = plan_items(plan);
    if items.is_empty() {
        let all = sentence(1, SentenceKind::Requirement, String::new(), plan.trim());
        return numbers.contains(&1).then_some(all).into_iter().collect();
    }
    let named = items.iter().filter(|item| numbers.contains(&item.number));
    let sentences = named.map(|item| match section_of(item, &items) {
        Some((section, heading)) => sentence(item.number, kind_of(section), heading, &item.text),
        None => sentence(item.number, SentenceKind::Requirement, place(item, &items), &item.text),
    });
    sentences.collect()
}

/// Every item of `doc`, with the numbers of [`numbered_plan`].
pub fn doc_sentences(doc: &str) -> Vec<DocSentence> {
    let items = plan_items(doc);
    let sentences = items.iter().map(|item| DocSentence {
        number: item.number,
        place: place(item, &items),
        text: item.text.clone(),
        is_rule: matches!(section_of(item, &items), Some((Section::Rules | Section::Decisions, _))),
    });
    sentences.collect()
}

fn kind_of(section: Section) -> SentenceKind {
    match section {
        Section::Rules => SentenceKind::Rule,
        Section::Decisions => SentenceKind::Decision,
        Section::AcceptanceCriteria => SentenceKind::Criterion,
    }
}

/// The headings and lead-ins above an item.
fn place(item: &PlanItem, items: &[PlanItem]) -> String {
    let headings = headings_below_title(item, items).iter().map(|h| h.text.as_str());
    path(headings.chain(item.context.iter().map(String::as_str)))
}

fn sentence(number: usize, kind: SentenceKind, heading: String, text: &str) -> AuditSentence {
    AuditSentence {
        number,
        kind,
        heading,
        text: text.to_string(),
        looks: Vec::new(),
        unseen: None,
        was_broken: false,
    }
}

#[cfg(test)]
mod tests;
