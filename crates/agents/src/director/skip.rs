//! When a pass of the Director may go without its model call.
//!
//! While an agent works, most passes show the model the state it has just
//! answered `done` to. Such a pass counts as the same answer again, so all that
//! follows the call runs as if the model had been asked.

use context::{AssembledContext, DirectorState};
use domain::{BundleStatus, WorkStatus};
use llm::MessageContent;
use tracing::info;

use super::{DirectorAction, bundle_status_str, work_status_str};
use crate::parse::Parsed;

/// With the default idle interval of 15 seconds, 19 passes from one call to the
/// next are 285 seconds, inside the 5 minutes that the prompt cache lives.
const MAX_SKIPPED_IN_A_ROW: u32 = 18;

/// What the last call was asked and how many passes went without one since.
#[derive(Default)]
pub(super) struct CallSkip {
    /// The rendered state of the last call, if exactly one `done` answered it.
    /// Rendered, because `compute_state_hash` leaves out what the model sees of
    /// attempts and the mode.
    done_on: Option<String>,
    skipped: u32,
}

impl CallSkip {
    /// Whether this pass goes without a call. If not, the last answer is
    /// forgotten: a call that gets no usable answer must not leave it behind.
    pub(super) fn decide(&mut self, state: &DirectorState, assembled: &AssembledContext) -> bool {
        let skip = self.skipped < MAX_SKIPPED_IN_A_ROW
            && only_waiting(state)
            && self.done_on.is_some()
            && self.done_on.as_deref() == rendered_state(assembled);
        if skip {
            self.skipped += 1;
            info!(plan_id = %state.plan_id, skipped = self.skipped, "director: model call skipped");
        } else {
            *self = Self::default();
        }
        skip
    }

    /// Note the answer to a call. Dropped actions are orders too.
    pub(super) fn answered(&mut self, assembled: &AssembledContext, answer: &Parsed<DirectorAction>) {
        if matches!(answer.actions.as_slice(), [DirectorAction::Done { .. }]) && answer.dropped.is_empty() {
            self.done_on = rendered_state(assembled).map(str::to_string);
        }
    }

    /// The answer that a skipped call counts as.
    pub(super) fn answer() -> Vec<DirectorAction> {
        vec![DirectorAction::Done {
            summary: "model call skipped: nothing changed since the last `done`".to_string(),
        }]
    }
}

/// Something runs that the Director cannot speed up, and nothing needs an order
/// from it. A Plan with only `Pending` Works is not waiting: nothing runs.
fn only_waiting(state: &DirectorState) -> bool {
    let work = |status| state.works.iter().any(|w| w.status == work_status_str(status));
    let bundle = |status| state.bundles.iter().any(|b| b.status == bundle_status_str(status));

    let running = [WorkStatus::InProgress, WorkStatus::InReview].into_iter().any(work)
        || [
            BundleStatus::Proposed,
            BundleStatus::Triaged,
            BundleStatus::Accepted,
            BundleStatus::Integrating,
        ]
        .into_iter()
        .any(bundle);
    let needs_an_order = [WorkStatus::Blocked, WorkStatus::Ready].into_iter().any(work)
        || bundle(BundleStatus::Reviewed)
        || !state.operator_notes.is_empty();
    running && !needs_an_order
}

/// The state is the last message. What precedes it is history.
fn rendered_state(assembled: &AssembledContext) -> Option<&str> {
    match assembled.messages.last()?.content.as_slice() {
        [MessageContent::Text { text }] => Some(text),
        _ => None,
    }
}
