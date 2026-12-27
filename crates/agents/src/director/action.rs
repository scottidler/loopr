//! What the Director can order, and how its reply is read.

use domain::RetryStart;
use serde::{Deserialize, Serialize};
use tracing::instrument;

use super::{ActionFingerprint, DirectorError};
use crate::parse::{DropReport, Parsed, object_arrays, strip_markdown_fences};

/// LLM-emitted instruction. Serialized as `{"action": "<kind>", ...}`. A field
/// that is missing or unknown is an error, so that no order loses its meaning
/// without a word.
#[derive(Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(tag = "action", rename_all = "snake_case", deny_unknown_fields)]
pub enum DirectorAction {
    /// Accept a Reviewed Bundle; spawn Integrator.
    AcceptBundle { bundle_id: String },
    /// The next attempt of a Blocked Work.
    RetryWork {
        work_id: String,
        /// The attempt that the Director has seen fail, and not the one that it
        /// orders. The order is refused when the Work has moved on.
        failed_attempt: u32,
        start: RetryStart,
        /// For the next Implementer. Can be empty.
        guidance: String,
    },
    /// The log of one attempt of a Blocked Work. Answered inside the pass, before
    /// any order is carried out.
    OpenAttempt { work_id: String, attempt: u32 },
    /// Explicit Work assignment. Edge case only: the dep-gate reactive path
    /// (1.1) handles the common case. Director emits this when it observes
    /// a Ready Work that the reactive path missed (e.g. a dep resolved
    /// after a daemon restart before the promotion sweep ran).
    /// `WorkSpawner::assign_work` validates dep-gate before spawning.
    AssignWork { work_id: String },
    /// No actions needed this iteration. NOT a FSM transition; Director
    /// stays in Executing and resumes polling after `idle_interval_secs`.
    Done { summary: String },
    /// Unrecoverable state; exit immediately. NOT a FSM transition; this
    /// exits the Director task with `DirectorError::NeedHelp` and no
    /// restart.
    NeedHelp { reason: String },
}

impl DirectorAction {
    /// The wire tag. `loopr director status` and the logs name an action by it.
    pub(super) fn kind(&self) -> &'static str {
        match self {
            DirectorAction::AcceptBundle { .. } => "accept_bundle",
            DirectorAction::RetryWork { .. } => "retry_work",
            DirectorAction::OpenAttempt { .. } => "open_attempt",
            DirectorAction::AssignWork { .. } => "assign_work",
            DirectorAction::Done { .. } => "done",
            DirectorAction::NeedHelp { .. } => "need_help",
        }
    }
}

/// Read the orders of a reply: a list, one order without its list, or a list with
/// prose or a markdown fence around it. The first list counts, and later ones are
/// counted and not returned.
///
/// A list that cannot be read is an error, wherever it stands: the text around it
/// is never searched for another one, which would replace the order that was
/// meant.
#[instrument(level = "debug", skip_all, fields(response_len = response.len()), err)]
pub fn parse_director_actions(response: &str) -> Result<Parsed<DirectorAction>, DirectorError> {
    let stripped = strip_markdown_fences(response);
    if stripped.is_empty() {
        return Err(DirectorError::Parse("empty response".to_string()));
    }
    let of_reply = |actions| Parsed {
        actions,
        dropped: DropReport::default(),
    };
    let error = match read_list(stripped) {
        Ok(actions) => return Ok(of_reply(actions)),
        Err(e) => e,
    };
    let is_one_order = serde_json::from_str::<serde_json::Value>(stripped).is_ok_and(|v| v.get("action").is_some());
    if is_one_order {
        let order = serde_json::from_str(stripped).map_err(|e| DirectorError::Parse(e.to_string()))?;
        return Ok(of_reply(vec![order]));
    }

    let mut lists = object_arrays(stripped).into_iter().map(read_list);
    let mut parsed = of_reply(lists.next().ok_or(error)??);
    for later in lists {
        parsed.dropped.count(later?.iter().map(DirectorAction::kind));
    }
    Ok(parsed)
}

fn read_list(text: &str) -> Result<Vec<DirectorAction>, DirectorError> {
    serde_json::from_str(text).map_err(|e| DirectorError::Parse(e.to_string()))
}

/// Target Bundle/Work id for the mutating actions; `None` for
/// `Done` / `NeedHelp` which carry no target.
pub(super) fn action_target_id(action: &DirectorAction) -> Option<String> {
    match action {
        DirectorAction::AcceptBundle { bundle_id } => Some(bundle_id.clone()),
        DirectorAction::RetryWork { work_id, .. } => Some(work_id.clone()),
        DirectorAction::OpenAttempt { work_id, .. } | DirectorAction::AssignWork { work_id } => Some(work_id.clone()),
        DirectorAction::Done { .. } | DirectorAction::NeedHelp { .. } => None,
    }
}

/// Map a parsed `DirectorAction` into the pattern tracker's
/// `ActionFingerprint`. The tracker watches for repeated mutating
/// actions and changing FSM state; this seam is where the LLM's
/// emitted action becomes a tracker-observable.
pub(super) fn fingerprint_for_action(action: &DirectorAction) -> ActionFingerprint {
    match action {
        DirectorAction::AcceptBundle { bundle_id } => ActionFingerprint::accept_bundle(bundle_id),
        DirectorAction::RetryWork { work_id, .. } => ActionFingerprint::retry_work(work_id),
        DirectorAction::OpenAttempt { work_id, .. } => ActionFingerprint::open_attempt(work_id),
        DirectorAction::AssignWork { work_id } => ActionFingerprint::assign_work(work_id),
        DirectorAction::Done { .. } => ActionFingerprint::done(),
        DirectorAction::NeedHelp { .. } => ActionFingerprint::need_help(),
    }
}
