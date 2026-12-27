//! The attempts of a Work in its summary: how each one failed, and what the
//! Director said for it.

use std::collections::BTreeSet;
use std::fmt::Write;

use domain::{Guidance, RetryStart, Work, WorkStatus};

use crate::summary::markdown::{block, code};

/// Nothing for a Work without a failed attempt and without guidance.
pub(super) fn render(s: &mut String, work: &Work) {
    let entries = &work.failed_attempts;
    let blocked = work.status == WorkStatus::Blocked;
    // An attempt before the current one has ended, also when it has no entry.
    let mut numbers: BTreeSet<u32> = (1..work.attempt_count).collect();
    numbers.extend(entries.iter().map(|e| e.attempt));
    if blocked || work.guidance.is_some() {
        numbers.insert(work.attempt_count);
    }
    if numbers.is_empty() {
        return;
    }

    s.push_str("## Attempts\n\n");
    for number in numbers {
        let mut recorded = false;
        for (at, entry) in entries.iter().enumerate().filter(|(_, e)| e.attempt == number) {
            recorded = true;
            let _ = writeln!(s, "### Attempt {number}: {}\n", entry.cause);
            ended(s, work, at);
        }
        if number == work.attempt_count {
            current(s, work, recorded);
        } else if !recorded {
            let _ = writeln!(s, "### Attempt {number}: not recorded\n");
            s.push_str(
                "It ended, and there is no entry for it. An attempt that the operator stopped has none, and neither \
                 has one from before loopr kept this list.\n\n",
            );
        }
    }
}

/// What the entries do not say about the current attempt. An abort and a
/// dependency that gave up add none, and can block a Work whose last attempt had
/// failed before.
fn current(s: &mut String, work: &Work, recorded: bool) {
    let number = work.attempt_count;
    let from_outside = work.blocked_cause.as_ref().is_some_and(|c| !c.is_failed_attempt());
    if work.status == WorkStatus::Blocked && (!recorded || from_outside) {
        let cause = match &work.blocked_cause {
            Some(cause) => cause.to_string(),
            None => "not recorded".to_string(),
        };
        let _ = match number {
            0 => writeln!(s, "### Blocked without an attempt: {cause}\n"),
            _ if recorded => writeln!(s, "### Blocked after attempt {number}: {cause}\n"),
            _ => writeln!(s, "### Attempt {number}: {cause}\n"),
        };
        if !recorded {
            guided(s, work.guidance.as_ref());
        }
        reason(s, work.blocked_reason.as_deref().unwrap_or_default());
    } else if !recorded {
        let _ = writeln!(s, "### Attempt {number}: no failure recorded\n");
        guided(s, work.guidance.as_ref());
    }
}

fn ended(s: &mut String, work: &Work, at: usize) {
    let entry = &work.failed_attempts[at];
    if let Some(id) = &entry.bundle_id {
        let _ = writeln!(s, "Bundle: [{id}](../../bundles/{id}/summary.md)\n");
    }
    let trace = match &entry.implementer_run {
        Some(run) => code(&format!(
            "loopr logs trace --run {run} --work {} --attempt {}",
            work.id, entry.attempt
        )),
        None => "the run is not recorded".to_string(),
    };
    let _ = writeln!(s, "Trace: {trace}\n");
    let _ = writeln!(s, "{}\n", context::changed_files(&work.failed_attempts, at, code));
    guided(s, entry.guidance.as_ref());
    reason(s, &entry.reason);
}

fn guided(s: &mut String, guidance: Option<&Guidance>) {
    let Some(Guidance { start, text }) = guidance else {
        return;
    };
    let start = match start {
        RetryStart::Continue => "continue",
        RetryStart::Clean => "clean",
    };
    let _ = match text.as_str() {
        "" => writeln!(s, "The Director ordered it (start: {start}) without guidance.\n"),
        text => writeln!(s, "Guidance from the Director (start: {start}):\n{}", block(text)),
    };
}

fn reason(s: &mut String, text: &str) {
    let _ = match text.trim() {
        "" => writeln!(s, "Why: not recorded\n"),
        _ => writeln!(s, "Why:\n{}", block(text)),
    };
}

#[cfg(test)]
mod tests;
