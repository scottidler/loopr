//! The Work that repairs what the final audit found may not remove a test that was
//! there before. A red test is the cheapest thing to remove, and the audit does not
//! read tests.

use std::path::Path;

use domain::{Bundle, ReviewIssue, Severity, Verdict, Work};
use tracing::warn;

use super::ReviewerError;
use super::breaks::gone_tests;

const RULE: &str = "A Work that repairs a finding of the final audit may not remove, rename or weaken a test that was \
                    there before.";

/// Before and after the name of a test that is gone, in the words of its issue.
const GONE: [&str; 2] = ["This test was there before and is gone: ", ". A Work that repairs"];

/// The tests that a review asked back, in the reason of a failed attempt.
pub fn tests_asked_back(reason: &str) -> Vec<&str> {
    let after = reason.split(GONE[0]).skip(1);
    after
        .filter_map(|rest| rest.split(GONE[1]).next())
        .filter_map(|test| test.lines().next())
        .collect()
}

/// One `error` issue per test that is gone. An accept becomes `ChangeRequested`, and
/// a rejection stays one.
pub(super) async fn keep_tests(
    target: &Path,
    bundle: &Bundle,
    work: &Work,
    verdict: Verdict,
) -> Result<Verdict, ReviewerError> {
    let (Some(_), Some(base), Some(head)) = (&work.fixes_audit, &bundle.base_commit, &bundle.head_commit) else {
        return Ok(verdict);
    };
    let gone = gone_tests(target, base, head).await?;
    if gone.is_empty() {
        return Ok(verdict);
    }
    warn!(bundle_id = %bundle.id, tests = ?gone, "reviewer: the repair removes tests");
    let issues = gone.iter().map(|test| ReviewIssue {
        severity: Severity::Error,
        file: test.clone(),
        line: None,
        message: format!("{}{test}. {RULE}", GONE[0]),
        suggestion: Some(
            "Bring it back with its name and with what it checked. When it demands what the plan forbids, ask for \
             help and name both."
                .to_string(),
        ),
    });
    Ok(match verdict {
        Verdict::Accept { summary, .. } => Verdict::ChangeRequested {
            summary: format!(
                "Reviewer accepted, but {} test(s) that were there before are gone. LLM summary: {summary}",
                gone.len()
            ),
            reasons: issues.collect(),
        },
        Verdict::ChangeRequested { summary, mut reasons } => {
            reasons.extend(issues);
            Verdict::ChangeRequested { summary, reasons }
        }
        rejected @ Verdict::Reject { .. } => rejected,
    })
}

#[cfg(test)]
mod tests;
