//! What the Director can order, and how its reply is read.

use domain::WorkStatus;
use serde::{Deserialize, Serialize};
use tracing::instrument;

use super::{ActionFingerprint, DirectorError};
use crate::parse::{
    DropReport, Parsed, bracket_start_positions, count_later_arrays, extract_array_substring_from,
    strip_markdown_fences,
};

/// LLM-emitted instruction. Serialized as `{"action": "<kind>", ...}`.
#[derive(Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(tag = "action", rename_all = "snake_case")]
pub enum DirectorAction {
    /// Accept a Reviewed Bundle; spawn Integrator.
    AcceptBundle { bundle_id: String },
    /// FSM override on a Work. Primary Phase 1 recovery path.
    OverrideWork {
        work_id: String,
        target_status: String,
        reason: String,
    },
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
    /// The wire tag, for naming dropped actions in logs.
    fn kind(&self) -> &'static str {
        match self {
            DirectorAction::AcceptBundle { .. } => "accept_bundle",
            DirectorAction::OverrideWork { .. } => "override_work",
            DirectorAction::AssignWork { .. } => "assign_work",
            DirectorAction::Done { .. } => "done",
            DirectorAction::NeedHelp { .. } => "need_help",
        }
    }
}

/// Parse the LLM response into its first array of `DirectorAction`.
///
/// Uses the helpers of `crate::parse`: strip markdown
/// code fences, try direct deserialization (array shape, then single-
/// object shape), then fall back to balanced-bracket scanning to
/// locate a JSON array embedded in prose the model added around the
/// response. Later arrays are counted, not returned.
#[instrument(level = "debug", skip_all, fields(response_len = response.len()), err)]
pub fn parse_director_actions(response: &str) -> Result<Parsed<DirectorAction>, DirectorError> {
    let stripped = strip_markdown_fences(response);
    if stripped.is_empty() {
        return Err(DirectorError::Parse("empty response".to_string()));
    }
    // Capture the FIRST (array-shape) parse error instead of re-parsing a
    // third time to recover it (bullet 16): the array shape is the
    // canonical contract, so its error is the most informative to feed
    // back to the LLM. The single-object fallback is a tolerance, not the
    // primary shape.
    let array_err = match serde_json::from_str::<Vec<DirectorAction>>(stripped) {
        Ok(actions) => {
            return Ok(Parsed {
                actions,
                dropped: DropReport::default(),
            });
        }
        Err(e) => e,
    };
    if let Ok(action) = serde_json::from_str::<DirectorAction>(stripped) {
        return Ok(Parsed {
            actions: vec![action],
            dropped: DropReport::default(),
        });
    }

    // Scan every `[` position in order; first that yields a balanced
    // substring parsing cleanly as `Vec<DirectorAction>` wins.
    // `rfind(']')` would greedily capture
    // any trailing `]` in surrounding prose.
    let decode = |block: &str| serde_json::from_str::<Vec<DirectorAction>>(block).ok();
    for start in bracket_start_positions(stripped) {
        if let Some(candidate) = extract_array_substring_from(stripped, start)
            && let Some(actions) = decode(candidate)
        {
            let dropped = count_later_arrays(stripped, start + candidate.len(), decode, DirectorAction::kind);
            return Ok(Parsed { actions, dropped });
        }
    }

    Err(DirectorError::Parse(array_err.to_string()))
}

/// Parse a `DirectorAction::OverrideWork.target_status` string back into a
/// typed `WorkStatus`. Round-trips with `work_status_str`.
pub(super) fn parse_work_status(s: &str) -> Result<WorkStatus, DirectorError> {
    use WorkStatus::*;
    match s {
        "Draft" => Ok(Draft),
        "Pending" => Ok(Pending),
        "Ready" => Ok(Ready),
        "InProgress" => Ok(InProgress),
        "Blocked" => Ok(Blocked),
        "InReview" => Ok(InReview),
        "Integrated" => Ok(Integrated),
        "Done" => Ok(Done),
        "Superseded" => Ok(Superseded),
        "Abandoned" => Ok(Abandoned),
        other => Err(DirectorError::Parse(format!("unknown WorkStatus: {other}"))),
    }
}

/// Stable `&'static str` for a `DirectorAction` variant. Mirrors the
/// fingerprint `kind` field; used by `DirectorStatusSnapshot` so the
/// `loopr director status` verb labels actions by the same vocabulary
/// log readers see.
pub(super) fn action_kind_str(action: &DirectorAction) -> &'static str {
    match action {
        DirectorAction::AcceptBundle { .. } => "accept_bundle",
        DirectorAction::OverrideWork { .. } => "override_work",
        DirectorAction::AssignWork { .. } => "assign_work",
        DirectorAction::Done { .. } => "done",
        DirectorAction::NeedHelp { .. } => "need_help",
    }
}

/// Target Bundle/Work id for the mutating actions; `None` for
/// `Done` / `NeedHelp` which carry no target.
pub(super) fn action_target_id(action: &DirectorAction) -> Option<String> {
    match action {
        DirectorAction::AcceptBundle { bundle_id } => Some(bundle_id.clone()),
        DirectorAction::OverrideWork { work_id, .. } => Some(work_id.clone()),
        DirectorAction::AssignWork { work_id } => Some(work_id.clone()),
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
        DirectorAction::OverrideWork {
            work_id, target_status, ..
        } => ActionFingerprint::override_work(work_id, target_status),
        DirectorAction::AssignWork { work_id } => ActionFingerprint::assign_work(work_id),
        DirectorAction::Done { .. } => ActionFingerprint::done(),
        DirectorAction::NeedHelp { .. } => ActionFingerprint::need_help(),
    }
}
