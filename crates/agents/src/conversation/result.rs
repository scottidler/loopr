//! A tool's result as the plain text that the model sees. The trace, `RunLog`
//! and `AttemptFiles` keep the JSON.

use serde::Deserialize;
use serde::de::DeserializeOwned;
use serde_json::Value;
use tracing::warn;

use context::cut::{cut, how_to_read};

use super::NO_OUTPUT;

const NARROWER: &str = "Ask again for a smaller part";
const PRINT_LESS: &str = "Run a command that prints only the part you need";

/// One result, before the limits of the round are known.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResultText {
    /// Loses its middle when it is too long.
    body: String,
    /// Lines after the body. No limit cuts them.
    notes: Vec<String>,
    /// How to see what a cut left out.
    how: &'static str,
    is_error: bool,
}

impl ResultText {
    /// The text of a tool that ran. `output` is the JSON that it returned, and
    /// `input` what it was asked for. A command that ran and exited with an
    /// error did not fail. One that was stopped at its time limit did.
    pub fn of_tool(tool: &str, input: &Value, output: &str) -> Self {
        let text = match tool {
            "read" => parse(output).map(|read| of_read(input, read)),
            "write" => parse(output).map(|written: Written| {
                let Written {
                    path, bytes_written, ..
                } = &written;
                written.with_note(format!("wrote {bytes_written} bytes to {path}"))
            }),
            "edit" => parse(output).map(|written: Written| {
                let Written {
                    path, bytes_written, ..
                } = &written;
                written.with_note(format!(
                    "replaced the text in {path}, which now has {bytes_written} bytes"
                ))
            }),
            "bash" => parse(output).map(of_bash),
            "grep" => parse(output).map(of_grep),
            "glob" | "find" => {
                parse(output).map(|Found { paths, omitted, note }| of_names(paths, omitted, note, "no matches"))
            }
            "list" | "tree" => parse(output).map(|Listed { entries, omitted, note }| {
                of_names(entries, omitted, note, "nothing here, or it is all ignored")
            }),
            _ => None,
        };
        text.unwrap_or_else(|| {
            warn!(tool, "conversation: tool output is not known and is shown as it is");
            Self::plain(output)
        })
    }

    pub fn plain(text: impl Into<String>) -> Self {
        Self {
            body: text.into(),
            notes: Vec::new(),
            how: "",
            is_error: false,
        }
    }

    pub fn error(text: impl Into<String>) -> Self {
        Self {
            is_error: true,
            ..Self::plain(text)
        }
    }

    pub fn is_error(&self) -> bool {
        self.is_error
    }

    /// Characters that count against the limits.
    pub(super) fn chars(&self) -> usize {
        self.body.chars().count()
    }

    /// At most `keep` characters of the body, and the notes. Never empty.
    pub(crate) fn shown(&self, keep: usize) -> String {
        let mut text = cut(&self.body, keep, self.how);
        for note in &self.notes {
            if !text.is_empty() && !text.ends_with('\n') {
                text.push('\n');
            }
            text.push_str(note);
        }
        if text.is_empty() {
            text.push_str(NO_OUTPUT);
        }
        text
    }
}

/// The fields of the tools' results that the model sees. Results cross the
/// `ToolExecutor` seam as JSON text.
fn parse<T: DeserializeOwned>(output: &str) -> Option<T> {
    serde_json::from_str(output).ok()
}

#[derive(Deserialize)]
struct Read {
    content: String,
    lines_shown: usize,
    lines_total: usize,
    truncated: bool,
}

/// `write` and `edit`.
#[derive(Deserialize)]
struct Written {
    path: String,
    bytes_written: usize,
    note: Option<String>,
}

impl Written {
    fn with_note(&self, text: String) -> ResultText {
        let mut result = ResultText::plain(text);
        // The tool compares only with the file right before the write.
        let note = self.note.as_ref();
        result
            .notes
            .extend(note.map(|note| format!("{note}. Until it is repaired, no later result says so again.")));
        result
    }
}

#[derive(Deserialize)]
struct Bash {
    combined_output: String,
    exit_code: i32,
    duration_ms: u64,
    timed_out: bool,
    truncated: bool,
    persisted_output_path: Option<String>,
}

#[derive(Deserialize)]
struct Grep {
    matches: Vec<String>,
    stderr: String,
    exit_code: i32,
    truncated: bool,
    persisted_output_path: Option<String>,
}

/// `find`, and `glob`, which leaves nothing out.
#[derive(Deserialize)]
struct Found {
    paths: Vec<String>,
    #[serde(default)]
    omitted: usize,
    note: Option<String>,
}

/// `list` and `tree`.
#[derive(Deserialize)]
struct Listed {
    entries: Vec<String>,
    omitted: usize,
    note: Option<String>,
}

fn of_read(input: &Value, read: Read) -> ResultText {
    let Read {
        content,
        lines_shown: shown,
        lines_total: total,
        truncated,
    } = read;
    // `offset` counts the lines that are skipped.
    let offset = input.get("offset").and_then(Value::as_u64).unwrap_or(0) as usize;
    let next = offset + shown;
    let note = if total == 0 {
        Some("the file is empty".to_string())
    } else if shown == 0 {
        Some(format!("no lines at offset {offset}, the file has {total}"))
    } else if next < total {
        Some(format!(
            "lines {}-{next} of {total}, go on with offset {next}",
            offset + 1
        ))
    } else if truncated {
        Some(format!(
            "lines {}-{next}, but the file is larger than `read` can open: use a command such as `tail -n +{next}`",
            offset + 1
        ))
    } else if shown < total {
        Some(format!("lines {}-{next} of {total}", offset + 1))
    } else {
        None
    };
    ResultText {
        notes: note.into_iter().collect(),
        how: how_to_read(shown),
        ..ResultText::plain(content)
    }
}

fn of_bash(bash: Bash) -> ResultText {
    let ended = if bash.timed_out {
        format!(
            "stopped at its time limit after {} seconds, not finished",
            bash.duration_ms / 1_000
        )
    } else {
        format!("exit code {}", bash.exit_code)
    };
    let cut = bash.truncated.then(|| of_cut(bash.persisted_output_path));
    ResultText {
        notes: cut.into_iter().chain([ended]).collect(),
        how: PRINT_LESS,
        is_error: bash.timed_out,
        ..ResultText::plain(bash.combined_output)
    }
}

/// `grep` exits with 1 when nothing matches, with more on an error, and has a
/// negative code when it was stopped. After an error in one file, the matches
/// in the others are still good.
fn of_grep(grep: Grep) -> ResultText {
    let is_error = grep.exit_code < 0 || (grep.exit_code > 1 && grep.matches.is_empty());
    let mut notes: Vec<String> = grep
        .truncated
        .then(|| of_cut(grep.persisted_output_path))
        .into_iter()
        .collect();
    if !matches!(grep.exit_code, 0 | 1) {
        notes.push(format!("grep did not search everything, exit code {}", grep.exit_code));
    } else if grep.matches.is_empty() {
        notes.push("no matches".to_string());
    }
    let mut lines = grep.matches;
    lines.extend(grep.stderr.lines().map(str::to_string));
    ResultText {
        notes,
        how: NARROWER,
        is_error,
        ..ResultText::plain(lines.join("\n"))
    }
}

fn of_names(names: Vec<String>, omitted: usize, note: Option<String>, none: &str) -> ResultText {
    let count = match (names.is_empty(), omitted) {
        (true, _) => Some(none.to_string()),
        (false, 0) => None,
        (false, _) => Some(format!("{omitted} more are not shown")),
    };
    ResultText {
        notes: count.into_iter().chain(note).collect(),
        how: NARROWER,
        ..ResultText::plain(names.join("\n"))
    }
}

/// For an output that the lane has cut. The marker of the lane is in the middle
/// of it, so a second cut can remove that one.
fn of_cut(saved: Option<String>) -> String {
    match saved {
        Some(path) => format!("the middle of the output is missing, a command can read all of it from {path}"),
        None => "the middle of the output is missing".to_string(),
    }
}

#[cfg(test)]
mod tests;
