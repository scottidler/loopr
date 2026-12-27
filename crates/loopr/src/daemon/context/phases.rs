//! The Works of a Plan from a planning doc are its phases: exactly one for each, and each
//! waits for the one before. [`fault_of`] compares them, and [`why_it_waits`] keeps an
//! Implementer from starting before the phase before is done.

use std::collections::HashMap;
use std::fmt::Write;

use domain::{Plan, Work, WorkId, WorkStatus};
use llm::LlmClient;
use store::StoreError;

use super::DaemonContext;

const NEW_PLAN: &str = "create a new Plan with `loopr plan create --doc` from the phases that are left";

/// How `works` differ from the phases that `plan` stores. `None` when they fit, and for a
/// Plan from a goal, which stores no phases. A Work that repairs an audit is no phase.
pub(crate) fn fault_of(plan: &Plan, works: &[Work]) -> Option<String> {
    let doc = plan.doc.as_ref()?;
    let mut by_title: HashMap<&str, Vec<&Work>> = HashMap::new();
    for work in works.iter().filter(|w| w.fixes_audit.is_none()) {
        by_title.entry(&work.title).or_default().push(work);
    }
    let mut faults = Vec::new();
    let mut before: Option<&Work> = None;
    for phase in &doc.phases {
        let found = by_title.remove(phase.heading.as_str()).unwrap_or_default();
        let [work] = found[..] else {
            faults.push(match found[..] {
                [] => format!("{:?} has no Work", phase.heading),
                _ => format!("{:?} has {} Works: {}", phase.heading, found.len(), ids(&found)),
            });
            before = None;
            continue;
        };
        let expected: Vec<&WorkId> = before.map(|w| &w.id).into_iter().collect();
        // After a phase without its one Work, that fault says enough.
        if faults.is_empty() && work.dependencies.iter().collect::<Vec<_>>() != expected {
            faults.push(format!(
                "{} ({:?}) does not wait for exactly the phase before it",
                work.id, phase.heading
            ));
        }
        before = Some(work);
    }
    let mut unknown: Vec<&Work> = by_title.into_values().flatten().collect();
    unknown.sort_by(|a, b| a.id.as_ref().cmp(b.id.as_ref()));
    if !unknown.is_empty() {
        faults.push(format!("of no phase of the doc: {}", ids(&unknown)));
    }
    if plan.background.is_none() {
        faults.push("nobody saved which items of the doc no Work owns".to_string());
    }
    if faults.is_empty() {
        return None;
    }
    let mut reason = "the Works of the Plan are not the phases of its doc, so none of them starts:".to_string();
    for fault in faults {
        let _ = write!(reason, "\n- {fault}");
    }
    let _ = write!(
        reason,
        "\nloopr does not repair this. What is merged stays on the branch of the Plan. To go on, {NEW_PLAN}."
    );
    Some(reason)
}

fn ids(works: &[&Work]) -> String {
    let ids: Vec<&str> = works.iter().map(|w| w.id.as_ref()).collect();
    ids.join(", ")
}

/// Why no Implementer may start on `work` yet, and what to do about it. `None` when it may,
/// and always for a Plan from a goal.
fn why_it_waits(plan: &Plan, work: &Work, works: &[Work]) -> Option<String> {
    plan.doc.as_ref()?;
    if let Some(fault) = fault_of(plan, works) {
        return Some(fault);
    }
    // The first phase that is not done holds up all the others.
    let mut first = None;
    let mut at = work;
    while let Some(before) = at
        .dependencies
        .first()
        .and_then(|id| works.iter().find(|w| w.id == *id))
        && before.status != WorkStatus::Done
    {
        first = Some(before);
        at = before;
    }
    let first = first?;
    let next = match first.status {
        WorkStatus::Abandoned | WorkStatus::Superseded => {
            format!("was given up, so nothing after it can be built in this Plan. To go on, {NEW_PLAN}")
        }
        WorkStatus::Blocked => {
            format!(
                "is blocked. Order that one first: `loopr work override {} --status ready`",
                first.id
            )
        }
        status => format!("is {status}. Wait until it is done"),
    };
    Some(format!(
        "{} builds {:?}, and each phase waits for the one before it. {:?} ({}) {next}",
        work.id, work.title, first.title, first.id
    ))
}

impl<L: LlmClient + Send + Sync + 'static> DaemonContext<L> {
    /// [`why_it_waits`], with the Plan and its Works as they are stored now. Without its
    /// Plan, nobody starts the Work anyway.
    pub(crate) async fn why_it_waits(&self, work: &Work) -> Result<Option<String>, StoreError> {
        let plan = match self.store.plans().get(&work.parent_id).await {
            Err(StoreError::RecordNotFound { .. }) => return Ok(None),
            plan => plan?,
        };
        if plan.doc.is_none() {
            return Ok(None);
        }
        let works = self.store.works().list_by_parent_id(&plan.id).await?;
        Ok(why_it_waits(&plan, work, &works))
    }
}

#[cfg(test)]
mod tests;
