//! Reads what the Director decided in one pass from its replies, not from what
//! became of the Plan: loopr refuses some orders, and stalls the Plan for them.
//! The paid tests of the Director share it. It is not in `tests/`, because the
//! check that a test can fail breaks no file there.

use agents::{DirectorAction, parse_director_actions};
use domain::{Guidance, Work};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum Decision {
    Retry(Guidance),
    /// It gave the Plan back to the operator, for this reason.
    Stop(String),
    /// The pass ended with neither, for this reason.
    Neither(String),
    /// The pass broke off, so nothing is known.
    Missing(String),
}

/// `replies` are those of one pass, in order. A request for a log is answered in
/// the pass, so only the last reply holds the decision.
pub fn decision(work: &Work, replies: &[Result<String, String>], broke_off: Option<String>) -> Decision {
    if let Some(why) = broke_off {
        return Decision::Missing(why);
    }
    let actions = match replies.last() {
        None => return Decision::Missing("the Director was not asked".to_string()),
        Some(Err(why)) => return Decision::Neither(format!("no reply could be read, the last one: {why}")),
        Some(Ok(reply)) => match parse_director_actions(reply) {
            Ok(parsed) => parsed.actions,
            Err(why) => return Decision::Neither(format!("no reply could be read, the last one: {why}")),
        },
    };
    // loopr carries out nothing of such a reply. It is the last one, so it did not
    // ask again either.
    for action in &actions {
        if let DirectorAction::RetryWork {
            work_id,
            failed_attempt,
            ..
        } = action
            && (*work_id != work.id.to_string() || *failed_attempt != work.attempt_count)
        {
            return Decision::Neither(format!(
                "loopr refuses a retry of {work_id} after attempt {failed_attempt}: {} failed in attempt {}",
                work.id, work.attempt_count
            ));
        }
    }
    // Whatever stands beside it, the Plan stalls.
    for action in &actions {
        if let DirectorAction::NeedHelp { reason } = action {
            return Decision::Stop(reason.clone());
        }
    }
    for action in &actions {
        if let DirectorAction::RetryWork { start, guidance, .. } = action {
            return Decision::Retry(Guidance {
                start: *start,
                text: guidance.clone(),
            });
        }
    }
    Decision::Neither(format!("its last reply orders something else: {actions:?}"))
}
