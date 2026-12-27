//! The evidence an `accept` cites, checked against what the reviewer was
//! shown. An accept stands only when every criterion has exactly one entry and
//! every cited run or check exists, exited 0 and did not time out.
//!
//! This proves that a cited run exists and passed. It does not prove that the
//! run is relevant to the criterion: that stays the reviewer's judgment.

use std::fmt;

use domain::{
    Bundle, CheckRunId, Criterion, CriterionEvidence, EvidenceSource, RecordedRun, ReviewIssue, Severity, Work,
};

use crate::check::CheckOutcome;

/// Bytes of a command's text kept in a citation or an issue.
const COMMAND_CAP: usize = 200;

const FIX: &str = "after your last file write, run a command that exits 0 only when this criterion holds, then \
     propose again. When a nonzero exit code is expected, assert it: `cmd; test $? -eq N`";

/// What the reviewer can cite in one review, in the order it was shown.
#[derive(Clone, Copy)]
pub(super) struct Citable<'a> {
    pub(super) criteria: &'a [Criterion],
    /// `Run N` is `runs[N - 1]`.
    pub(super) runs: &'a [RecordedRun],
    /// `Check N` is `checks[N - 1]`, persisted as `check_run_ids[N - 1]`.
    pub(super) checks: &'a [CheckOutcome],
    pub(super) check_run_ids: &'a [CheckRunId],
}

/// One reason why an accept does not stand. `Display` is the short form for
/// the reviewer and the log: it names runs by number and quotes no command.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Gap<'a> {
    Missing(&'a Criterion),
    Duplicate(&'a Criterion),
    NoSources(&'a Criterion),
    UnknownCriterion(u32),
    UnknownSource(&'a Criterion, EvidenceSource),
    NotPassed {
        criterion: &'a Criterion,
        source: EvidenceSource,
        command: &'a str,
        outcome: String,
    },
}

impl fmt::Display for Gap<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Gap::Missing(c) => write!(f, "criterion {} has no evidence entry", c.id),
            Gap::Duplicate(c) => write!(f, "criterion {} has more than one evidence entry", c.id),
            Gap::NoSources(c) => write!(f, "the entry for criterion {} cites no source", c.id),
            Gap::UnknownCriterion(id) => write!(f, "an entry names criterion {id}, which this Work does not have"),
            Gap::UnknownSource(c, source) => {
                write!(f, "criterion {} cites {}, which does not exist", c.id, label(*source))
            }
            Gap::NotPassed {
                criterion,
                source,
                outcome,
                ..
            } => write!(
                f,
                "criterion {} cites {}, which {outcome}",
                criterion.id,
                label(*source)
            ),
        }
    }
}

impl Gap<'_> {
    /// The gap as an issue for the next implementer. Run and check numbers
    /// mean nothing in the next attempt, so it names criteria by their text
    /// and runs by their command.
    fn issue(&self, file: &str) -> ReviewIssue {
        let (message, suggestion) = match self {
            Gap::UnknownCriterion(id) => (
                format!(
                    "the review cited evidence for an acceptance criterion {id}, which this Work does not have. \
                     This asks for no change to the files"
                ),
                "after your last file write, run a command for every acceptance criterion, then propose again"
                    .to_string(),
            ),
            Gap::Missing(c) | Gap::NoSources(c) | Gap::UnknownSource(c, _) => (
                format!("no executed evidence was named for {}", quoted(c)),
                FIX.to_string(),
            ),
            Gap::Duplicate(c) => (
                format!(
                    "the review cited evidence twice for {}, so it does not count",
                    quoted(c)
                ),
                FIX.to_string(),
            ),
            Gap::NotPassed {
                criterion,
                command,
                outcome,
                ..
            } => (
                format!(
                    "the evidence named for {} is `{}`, which {outcome}, so it does not count",
                    quoted(criterion),
                    capped_command(command)
                ),
                FIX.to_string(),
            ),
        };
        ReviewIssue {
            severity: Severity::Error,
            file: file.to_string(),
            line: None,
            message,
            suggestion: Some(suggestion),
        }
    }
}

impl<'a> Citable<'a> {
    /// Every reason why `evidence` does not carry an accept; empty when it
    /// does. A Work with no criteria has nothing to cite.
    pub(super) fn gaps(&self, evidence: &[CriterionEvidence]) -> Vec<Gap<'a>> {
        let mut gaps = Vec::new();
        if self.criteria.is_empty() {
            return gaps;
        }
        for criterion in self.criteria {
            let entries: Vec<_> = evidence.iter().filter(|e| e.criterion == criterion.id).collect();
            match entries.len() {
                0 => gaps.push(Gap::Missing(criterion)),
                1 => {}
                _ => gaps.push(Gap::Duplicate(criterion)),
            }
            for entry in entries {
                if entry.sources.is_empty() {
                    gaps.push(Gap::NoSources(criterion));
                }
                gaps.extend(entry.sources.iter().filter_map(|s| self.source_gap(criterion, *s)));
            }
        }
        for entry in evidence {
            if !self.criteria.iter().any(|c| c.id == entry.criterion) {
                gaps.push(Gap::UnknownCriterion(entry.criterion));
            }
        }
        gaps
    }

    fn source_gap(&self, criterion: &'a Criterion, source: EvidenceSource) -> Option<Gap<'a>> {
        let (command, exit_code, no_verdict) = match source {
            EvidenceSource::Run(n) => {
                let Some(run) = nth(self.runs, n) else {
                    return Some(Gap::UnknownSource(criterion, source));
                };
                let timed_out = run.timed_out.then(|| "timed out".to_string());
                (run.command.as_str(), run.exit_code, timed_out)
            }
            EvidenceSource::Check(n) => {
                let Some(check) = nth(self.checks, n) else {
                    return Some(Gap::UnknownSource(criterion, source));
                };
                // Nobody demands any more what the criterion asks for.
                if check.overruled.is_some() {
                    return None;
                }
                let no_verdict = check
                    .environment_error
                    .as_ref()
                    .map(|e| format!("gave no verdict: {e}"));
                (check.command.as_str(), check.exit_code, no_verdict)
            }
        };
        let outcome = match no_verdict {
            Some(outcome) => outcome,
            None if exit_code != 0 => format!("exited {exit_code}"),
            None => return None,
        };
        Some(Gap::NotPassed {
            criterion,
            source,
            command,
            outcome,
        })
    }

    /// The persisted form of one criterion's citation: `run 2: <command>`,
    /// `check 1 (<check run id>): <command>`, several joined with `; `.
    pub(super) fn resolve(&self, evidence: &[CriterionEvidence], criterion_id: u32) -> Option<String> {
        let entry = evidence.iter().find(|e| e.criterion == criterion_id)?;
        let cited: Vec<String> = entry
            .sources
            .iter()
            .filter_map(|source| match *source {
                EvidenceSource::Run(n) => {
                    nth(self.runs, n).map(|run| format!("run {n}: {}", capped_command(&run.command)))
                }
                EvidenceSource::Check(n) => nth(self.checks, n)
                    .zip(nth(self.check_run_ids, n))
                    .map(|(check, id)| format!("check {n} ({id}): {}", capped_command(&check.command))),
            })
            .collect();
        (!cited.is_empty()).then(|| cited.join("; "))
    }

    /// The re-prompt for an accept that does not stand.
    pub(super) fn requery(&self, gaps: &[Gap<'_>]) -> String {
        format!(
            "Your accept does not count, because its `evidence` is not valid:\n{}\n{}\nFor each criterion, cite a run \
             or check that covers it, or return `change_requested`. Do not cite a run that does not cover the \
             criterion. Before you accept, check the blocking issues again. Return one complete JSON object matching the Verdict schema.",
            bullets(gaps),
            self.citable_line()
        )
    }

    fn citable_line(&self) -> String {
        let range = |kind: &str, count: usize| match count {
            0 => None,
            1 => Some(format!("{kind} 1")),
            n => Some(format!("{kind} 1 to {kind} {n}")),
        };
        let shown: Vec<String> = [range("Run", self.runs.len()), range("Check", self.checks.len())]
            .into_iter()
            .flatten()
            .collect();
        if shown.is_empty() {
            return "This review has no recorded run and no executed check, so no accept is possible.".to_string();
        }
        format!("What exists: {}. Only one that exited 0 counts.", shown.join(", "))
    }
}

/// One `error` issue per gap.
pub(super) fn issues(gaps: &[Gap<'_>], work: &Work, bundle: &Bundle) -> Vec<ReviewIssue> {
    // Both are empty for a no-op Bundle of a Work with no declared scope.
    let file = work.files.first().or_else(|| bundle.paths.first());
    let file = file.map_or("(no file)", String::as_str);
    gaps.iter().map(|gap| gap.issue(file)).collect()
}

pub(super) fn bullets(gaps: &[Gap<'_>]) -> String {
    gaps.iter().map(|g| format!("- {g}")).collect::<Vec<_>>().join("\n")
}

fn nth<T>(items: &[T], number: u32) -> Option<&T> {
    items.get(number.checked_sub(1)? as usize)
}

fn label(source: EvidenceSource) -> String {
    match source {
        EvidenceSource::Run(n) => format!("Run {n}"),
        EvidenceSource::Check(n) => format!("Check {n}"),
    }
}

fn quoted(criterion: &Criterion) -> String {
    format!(
        "acceptance criterion {} (\"{}\")",
        criterion.id,
        one_line(&criterion.text)
    )
}

fn capped_command(command: &str) -> String {
    let line = one_line(command);
    if line.len() <= COMMAND_CAP {
        return line;
    }
    format!("{}...", &line[..line.floor_char_boundary(COMMAND_CAP)])
}

/// Control characters escaped, so an agent-written command stays on one line
/// and cannot start a heading in a prompt that quotes it.
fn one_line(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        if c.is_control() {
            out.extend(c.escape_default());
        } else {
            out.push(c);
        }
    }
    out
}

#[cfg(test)]
mod tests;
