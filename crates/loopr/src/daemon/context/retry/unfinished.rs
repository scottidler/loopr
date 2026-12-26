//! What a Work keeps of an attempt that ended without a Bundle.

use agents::{KeptAttempt, list_paths};
use domain::{UnfinishedAttempt, UnfinishedChanges};
use tracing::{info, instrument};

use super::{head, indent};

/// Bytes of an attempt's error, and of the reason its edits were not kept.
const CAUSE_BYTES: usize = 2000;

/// The record for the Work after an attempt that left no Bundle. `previous` is
/// the record from before it: its changes stay when this attempt has none to
/// put in their place.
#[instrument(level = "debug", skip_all, fields(branch = %kept.branch))]
pub(in crate::daemon::context) fn unfinished_attempt(
    previous: Option<UnfinishedAttempt>,
    kept: KeptAttempt,
) -> UnfinishedAttempt {
    let mut reason = format!(
        "The last attempt ended before it proposed a Bundle:\n{}",
        quote(&kept.reason)
    );
    // Without a change of its own there was nothing to lose: what it did not
    // commit is what was carried into it. An attempt that put everything back
    // to the base lost nothing either.
    let lost = match (&kept.not_kept, &kept.head_commit) {
        _ if !kept.changed || kept.equals_base => None,
        (Some(why), _) => Some(why.as_str()),
        (None, None) => Some("git did not say which commit holds them"),
        (None, Some(_)) => None,
    };
    if let Some(why) = lost {
        reason.push_str("\nIts last edits could not be kept, so they are not in this worktree:\n");
        reason.push_str(&quote(why));
    }
    if !kept.left_out.is_empty() {
        reason.push_str(&format!(
            "\nIt also changed files outside this Work's allowed files. Those changes are not in this worktree: {}",
            list_paths(&kept.left_out)
        ));
    }

    let changes = if kept.changed && lost.is_none() {
        Some(UnfinishedChanges {
            branch_name: kept.branch.clone(),
            base_commit: kept.base_commit,
            head_commit: kept.head_commit.filter(|_| !kept.equals_base),
        })
    } else {
        previous.and_then(|p| p.changes)
    };
    info!(
        branch = %kept.branch,
        changed = kept.changed,
        lost = ?lost,
        left_out = kept.left_out.len(),
        changes = ?changes,
        "attempt ended without a Bundle"
    );
    UnfinishedAttempt {
        branch_name: kept.branch,
        reason,
        changes,
    }
}

fn quote(text: &str) -> String {
    indent(head(text, CAUSE_BYTES).trim_end())
}

#[cfg(test)]
mod tests;
