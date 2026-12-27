//! Why a Work is Blocked, as the Director reads it.
//!
//! Foreign text is indented, so that no line of it can pass for a heading, for
//! the marker of a cut or for a note from the operator.

use std::collections::BTreeSet;
use std::fmt::Write;

use domain::{ChangedFile, ChangedFiles, FailedAttempt, FailureCause, FileState, Work};

use super::requests::file_request;
use crate::cut::parts;
use crate::{INDENT, indented, one_line};

const FILES_CAP: usize = 20;
const NOT_RECORDED: &str = "not recorded";

/// The section of one Work, with at most `limit` characters of its texts. The
/// headings and the markers of the cuts come on top.
///
/// The newest attempt gets its room first, then the files and the criteria, the requests
/// for more files, the older attempts from the newest to the oldest, and the Brief.
pub(super) fn section(work: &Work, limit: usize) -> String {
    let mut attempts = attempts(work);
    let mut room = Room(limit);
    if let Some((_, newest)) = attempts.last_mut() {
        room.fit(newest);
    }
    let mut facts = facts(work);
    room.fit(&mut facts);
    let mut asked = asked(work);
    room.fit(&mut asked);
    for (_, older) in attempts.iter_mut().rev().skip(1) {
        room.fit(older);
    }
    let mut brief = work.brief.as_deref().map(indented);
    if let Some(brief) = &mut brief {
        room.fit(brief);
    }

    let mut out = format!("#### {}: {}\n\n{facts}\n", work.id, one_line(&work.title));
    if !asked.is_empty() {
        let _ = write!(out, "\nFiles that it asked for, beside its list:\n{asked}\n");
    }
    if let Some(brief) = brief {
        let _ = write!(out, "\nBrief:\n{brief}\n");
    }
    for (heading, text) in attempts {
        let _ = writeln!(out, "\n{heading}");
        if !text.is_empty() {
            let _ = writeln!(out, "{text}");
        }
    }
    if let Some(why) = work.no_retry() {
        let _ = writeln!(out, "\nNo further attempt: {}", one_line(&why.to_string()));
    }
    out
}

/// How many characters are left.
struct Room(usize);

impl Room {
    fn fit(&mut self, text: &mut String) {
        let cut = parts(text, self.0, "").map(|(head, marker, tail)| {
            // The cut can be inside a foreign line, whose rest must not start one.
            let indent = if tail.is_empty() { "" } else { INDENT };
            format!("{head}\n{marker}\n{indent}{tail}")
        });
        self.0 = self.0.saturating_sub(text.chars().count());
        if let Some(cut) = cut {
            *text = cut;
        }
    }
}

fn facts(work: &Work) -> String {
    let files: Vec<String> = work.files.iter().map(|f| format!("`{}`", one_line(f))).collect();
    let mut out = match files.as_slice() {
        [] => "Allowed files: none are named".to_string(),
        files => format!("Allowed files: {}", files.join(", ")),
    };
    out.push_str("\n\nCriteria:");
    for criterion in &work.acceptance_criteria.0 {
        let _ = write!(out, "\n{}. {}", criterion.id, one_line(&criterion.text));
    }
    if work.acceptance_criteria.is_empty() {
        out.push_str(" none");
    }
    out
}

fn asked(work: &Work) -> String {
    let requests = work.file_requests.iter();
    let requests = requests.map(|request| file_request(request, |path| format!("`{}`", one_line(path)), one_line));
    requests.collect::<Vec<_>>().join("\n")
}

/// A heading and a text per attempt, oldest first. An attempt without an entry is
/// the one that the operator stopped, or it is not recorded.
fn attempts(work: &Work) -> Vec<(String, String)> {
    let entries = &work.failed_attempts;
    let numbers: BTreeSet<u32> = (1..=work.attempt_count)
        .chain(entries.iter().map(|e| e.attempt))
        .collect();
    let mut out = Vec::new();
    for &number in &numbers {
        let known = out.len();
        for (at, entry) in entries.iter().enumerate().filter(|(_, e)| e.attempt == number) {
            out.push((heading(number, &entry.cause.to_string()), ended(entries, at)));
        }
        if out.len() > known {
            continue;
        }
        out.push(if number == work.attempt_count {
            (heading(number, &cause_of(work)), reason_of(work))
        } else {
            (heading(number, NOT_RECORDED), String::new())
        });
    }
    if numbers.is_empty() {
        out.push((
            format!("Blocked without an attempt: {}", cause_of(work)),
            reason_of(work),
        ));
    }
    out
}

fn heading(number: u32, cause: &str) -> String {
    format!("Attempt {number}: {cause}")
}

fn cause_of(work: &Work) -> String {
    work.blocked_cause
        .as_ref()
        .map_or(NOT_RECORDED.to_string(), FailureCause::to_string)
}

fn reason_of(work: &Work) -> String {
    work.blocked_reason.as_deref().map(how_it_ended).unwrap_or_default()
}

fn how_it_ended(reason: &str) -> String {
    format!("How it ended:\n{}", indented(reason))
}

fn ended(entries: &[FailedAttempt], at: usize) -> String {
    let entry = &entries[at];
    let mut out = changed_files(entries, at, |path| format!("`{}`", one_line(path)));
    if let Some(guidance) = &entry.guidance {
        let start = match guidance.start {
            domain::RetryStart::Continue => "continue",
            domain::RetryStart::Clean => "clean",
        };
        let _ = match guidance.text.as_str() {
            "" => write!(out, "\nYour order for it (start: {start}) had no guidance."),
            text => write!(out, "\nYour guidance for it (start: {start}):\n{}", indented(text)),
        };
    }
    let _ = write!(out, "\n{}", how_it_ended(&entry.reason));
    out
}

/// The changed files of `entries[at]`, one per line, compared with the attempt
/// before it when that one has an entry too. `name` puts a path into the text.
pub fn changed_files(entries: &[FailedAttempt], at: usize, name: impl Fn(&str) -> String) -> String {
    let entry = &entries[at];
    let before = at.checked_sub(1).map(|at| &entries[at]);
    let before = before.filter(|before| before.attempt + 1 == entry.attempt);
    let (files, more) = match &entry.changed_files {
        ChangedFiles::Unknown => {
            return "Changed files: not known. That does not mean that there was no edit.".to_string();
        }
        ChangedFiles::Known { files, more: 0 } if files.is_empty() => return "Changed files: none".to_string(),
        ChangedFiles::Known { files, more } => (files, *more as usize),
    };
    let differing = before.map(|before| (before.attempt, entry.differs_from(before)));
    let mut out = "Changed files:".to_string();
    for file in files.iter().take(FILES_CAP) {
        let _ = write!(out, "\n- {}", changed_file(file, &name));
        if let Some((number, Some(differing))) = &differing {
            let same = if differing.contains(&file.path.as_str()) {
                "differs from"
            } else {
                "the same as after"
            };
            let _ = write!(out, ", {same} attempt {number}");
        }
    }
    let hidden = files.len().saturating_sub(FILES_CAP) + more;
    if hidden > 0 {
        let _ = write!(out, "\n- and {hidden} more");
    }
    if let Some((number, None)) = differing {
        let _ = write!(out, "\nWhether they differ from attempt {number} is not known.");
    }
    out
}

fn changed_file(file: &ChangedFile, name: impl Fn(&str) -> String) -> String {
    let mut out = name(&file.path);
    if let Some(added) = file.added {
        let _ = write!(out, " +{added}");
    }
    if let Some(removed) = file.removed {
        let _ = write!(out, " -{removed}");
    }
    match file.state {
        FileState::AsInBase => out.push_str(" (as in the base)"),
        FileState::Gone => out.push_str(" (deleted)"),
        FileState::Content(_) => {}
    }
    out.push_str(if file.own_edit {
        ", edited in this attempt"
    } else {
        ", carried into it and not edited"
    });
    out
}

#[cfg(test)]
mod tests;
