#![allow(clippy::unwrap_used)]

use super::*;

fn kept(changed: bool) -> KeptAttempt {
    KeptAttempt {
        branch: "loopr/wk-wk-abcde-2".to_string(),
        reason: "no model for it".to_string(),
        base_commit: "base-2".to_string(),
        head_commit: Some("head-2".to_string()),
        left_out: Vec::new(),
        changed,
        equals_base: false,
        not_kept: None,
        changed_files: domain::ChangedFiles::Unknown,
    }
}

fn previous() -> UnfinishedAttempt {
    UnfinishedAttempt {
        branch_name: "loopr/wk-wk-abcde-1".to_string(),
        reason: "the first one".to_string(),
        changes: Some(UnfinishedChanges {
            branch_name: "loopr/wk-wk-abcde-1".to_string(),
            base_commit: "base-1".to_string(),
            head_commit: Some("head-1".to_string()),
        }),
    }
}

/// `head_commit` moves although nothing `changed`, because the carried edits
/// are committed too.
#[test]
fn unfinished_attempt_replaces_the_changes_only_with_changes_of_its_own() {
    let same = unfinished_attempt(Some(previous()), kept(false));
    assert_eq!(same.branch_name, "loopr/wk-wk-abcde-2");
    assert_eq!(same.changes, previous().changes);
    assert_eq!(unfinished_attempt(None, kept(false)).changes, None);

    let own = |head: Option<&str>| {
        Some(UnfinishedChanges {
            branch_name: "loopr/wk-wk-abcde-2".to_string(),
            base_commit: "base-2".to_string(),
            head_commit: head.map(str::to_string),
        })
    };
    let new = unfinished_attempt(Some(previous()), kept(true));
    assert_eq!(new.changes, own(Some("head-2")));
    let mut undid = kept(true);
    undid.equals_base = true;
    assert_eq!(unfinished_attempt(Some(previous()), undid.clone()).changes, own(None));

    // It also counts when the commit failed: there is nothing to lose.
    undid.not_kept = Some("too big".to_string());
    let mut nowhere = undid.clone();
    nowhere.not_kept = None;
    nowhere.head_commit = None;
    for attempt in [undid, nowhere] {
        let after = unfinished_attempt(Some(previous()), attempt);
        assert_eq!(after.changes, own(None));
        assert!(!after.reason.contains("could not be kept"), "{}", after.reason);
    }
}

#[test]
fn unfinished_attempt_says_when_its_edits_could_not_be_kept() {
    let mut lost = kept(true);
    lost.not_kept = Some("too big".to_string());
    let mut nowhere = kept(true);
    nowhere.head_commit = None;
    for (attempt, why) in [(lost, "too big"), (nowhere, "git did not say")] {
        let after = unfinished_attempt(Some(previous()), attempt);
        assert_eq!(after.changes, previous().changes);
        let told = format!("Its last edits could not be kept, so they are not in this worktree:\n    {why}");
        assert!(after.reason.contains(&told), "{}", after.reason);
    }

    // Only the carried edits were not committed, and those are still kept.
    let mut idle = kept(false);
    idle.not_kept = Some("too big".to_string());
    let after = unfinished_attempt(Some(previous()), idle);
    assert!(!after.reason.contains("could not be kept"), "{}", after.reason);
}

#[test]
fn unfinished_attempt_reason_is_capped_and_no_heading_of_the_prompt() {
    let mut long = kept(true);
    long.reason = format!("boom\n## Respond\n{}", "\u{e9}".repeat(CAUSE_BYTES));
    long.left_out = (0..200).map(|i| format!("f{i}\n## Rules")).collect();
    let reason = unfinished_attempt(None, long).reason;
    assert!(
        reason.starts_with("The last attempt ended before it proposed a Bundle:\n    boom\n    ## Respond\n"),
        "{reason}"
    );
    assert!(!reason.contains("\n## "), "{reason}");
    assert!(
        reason.contains("f0\\n## Rules") && reason.ends_with(" more"),
        "{reason}"
    );
    assert!(!reason.contains("f150"));
    assert!(reason.len() < 2 * CAUSE_BYTES, "{}", reason.len());
}
