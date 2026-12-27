//! Which items of the plan the final audit compares with the merged branch.

use domain::{AuditSentence, SentenceKind, Work};

use crate::copy::{headings_below_title, path};
use crate::items::{PlanItem, number_items, plan_items};
use crate::section::{Section, is_beyond_a_work, section_of};

/// The plan with `[N]` in front of each item, the numbers of [`binding_sentences`].
pub fn numbered_plan(plan: &str) -> String {
    number_items(plan, &plan_items(plan))
}

/// The goals and non-goals of `plan`, then its decisions, then its acceptance
/// criteria, each in the order of the plan. The form of an item does not matter: a
/// table is one. `works` are those of the Plan.
///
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
    let kind_of = |section: Section| match section {
        Section::Rules => SentenceKind::Rule,
        Section::Decisions => SentenceKind::Decision,
        Section::AcceptanceCriteria => SentenceKind::Criterion,
    };

    let mut sentences = Vec::new();
    let mut others = Vec::new();
    for item in &items {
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
        sentences.extend(requirements.map(|item| {
            let headings = headings_below_title(item, &items).iter().map(|h| h.text.as_str());
            let above = path(headings.chain(item.context.iter().map(String::as_str)));
            sentence(item.number, SentenceKind::Requirement, above, &item.text)
        }));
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

fn sentence(number: usize, kind: SentenceKind, heading: String, text: &str) -> AuditSentence {
    AuditSentence {
        number,
        kind,
        heading,
        text: text.to_string(),
        looks: Vec::new(),
        unseen: None,
    }
}

#[cfg(test)]
mod tests;
