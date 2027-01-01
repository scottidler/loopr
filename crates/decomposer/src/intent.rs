//! The Intent of a plan: what its author wrote about what the plan is for. It is read from
//! the text of the Plan whenever somebody needs it, and stored nowhere else.

use crate::items::{ItemKind, PlanItem, plan_items};
use crate::section::is_intent;

/// The items under an Intent heading, in the order of the plan, with the numbers of
/// [`plan_items`]. A heading without a text is none.
#[tracing::instrument(level = "debug", skip_all, fields(plan_len = plan.len()))]
pub fn intent_of(plan: &str) -> Vec<PlanItem> {
    let items = plan_items(plan);
    let is_meant = |item: &&PlanItem| item.kind != ItemKind::Heading && is_intent(item, &items);
    let intent: Vec<PlanItem> = items.iter().filter(is_meant).cloned().collect();
    tracing::debug!(items = intent.len(), "decomposer: intent_of ok");
    intent
}

#[cfg(test)]
mod tests;
