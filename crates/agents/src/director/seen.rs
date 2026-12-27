//! What one pass showed the model, and which orders do not fit it. An id and the
//! number of an attempt come back as text, so an order can name anything.

use std::collections::{HashMap, HashSet};

use context::{DirectorState, one_line};
use domain::WorkStatus;

use super::{DirectorAction, work_status_str};

struct Shown {
    status: String,
    attempt: u32,
}

pub(super) struct Seen {
    works: HashMap<String, Shown>,
    bundles: HashSet<String>,
}

impl Seen {
    pub(super) fn new(state: &DirectorState) -> Self {
        let works = state.works.iter().map(|w| {
            let shown = Shown {
                status: w.status.clone(),
                attempt: w.attempt_count,
            };
            (w.id.clone(), shown)
        });
        Self {
            works: works.collect(),
            bundles: state.bundles.iter().map(|b| b.id.clone()).collect(),
        }
    }

    /// The orders that do not fit what was shown, one sentence each. It asks the
    /// state of the pass and not the store: an order that did fit and came too
    /// late is no mistake of the model.
    pub(super) fn misfits(&self, orders: &[DirectorAction]) -> Vec<String> {
        orders.iter().filter_map(|order| self.misfit(order)).collect()
    }

    fn misfit(&self, order: &DirectorAction) -> Option<String> {
        let not_shown = |what: &str, id: &str| Some(format!("the state shows no {what} `{}`", one_line(id)));
        let why = match order {
            DirectorAction::AcceptBundle { bundle_id } if !self.bundles.contains(bundle_id) => {
                not_shown("Bundle", bundle_id)
            }
            DirectorAction::AssignWork { work_id } if !self.works.contains_key(work_id) => not_shown("Work", work_id),
            DirectorAction::RetryWork {
                work_id,
                failed_attempt,
                ..
            } => match self.works.get(work_id) {
                None => not_shown("Work", work_id),
                Some(shown) if shown.status != work_status_str(WorkStatus::Blocked) => Some(format!(
                    "the state shows {work_id} as {}, and only a Blocked Work can be retried",
                    shown.status
                )),
                Some(shown) if shown.attempt != *failed_attempt => Some(format!(
                    "`failed_attempt` is {failed_attempt}, and the state shows {work_id} as Blocked after attempt {}",
                    shown.attempt
                )),
                Some(_) => None,
            },
            DirectorAction::AcceptBundle { .. }
            | DirectorAction::AssignWork { .. }
            | DirectorAction::OpenAttempt { .. }
            | DirectorAction::Done { .. }
            | DirectorAction::NeedHelp { .. } => None,
        }?;
        Some(format!("`{}`: {why}.", order.kind()))
    }
}
