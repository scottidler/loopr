//! What earlier turns did, and how much of it the next prompt shows.
//!
//! `select` is one pure function over the turns and the limits. A tool's
//! output reaches the agent through it and nothing else, so everything that
//! it cuts or leaves out is named in the prompt.

use std::collections::HashSet;

use serde::Serialize;

use crate::dynamic_fence;

/// Maximum left-out results listed by label; the rest are counted.
const LEFT_OUT_CAP: usize = 50;

/// Maximum characters of a `ToolResult` label.
const LABEL_CAP: usize = 200;

/// Why the text of a changed file is not shown: `write` replaces a whole file
/// without a check, so a write from the old text would undo the change.
const OLD_READ: &str = "changed after this read, read it again if you need it";

/// One turn of the Implementer.
#[derive(Debug, Clone, Default)]
pub struct TurnRecord {
    pub iteration: u32,
    /// Short harness text: commits, dropped action arrays. Never cut. The text
    /// of a failed action is a result, because it can be long.
    pub notes: Vec<String>,
    pub results: Vec<ToolResult>,
}

/// What one action returned.
#[derive(Debug, Clone)]
pub struct ToolResult {
    /// One escaped line that says what ran: `read src/walker.rs`.
    pub label: String,
    /// Equal for two actions that ask for the same thing.
    pub call: String,
    /// False for an error and for a command that was stopped at its time
    /// limit. A command that finished with a nonzero exit succeeded.
    pub succeeded: bool,
    /// When it is shorter than `original_chars`, the middle is missing and the
    /// two halves meet at half of its length.
    pub output: String,
    /// Characters of the output before any cut.
    pub original_chars: usize,
    /// Set for a successful `read`.
    pub read: Option<FileRead>,
}

/// The file behind a `read` result. The caller keeps `changed` true to the
/// disk; nothing here looks at files.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileRead {
    /// Relative to the worktree, symlinks resolved.
    pub path: String,
    /// Lines of the file in the output.
    pub lines: usize,
    /// The file no longer holds what was read.
    pub changed: bool,
}

impl ToolResult {
    /// Store an output, keeping at most what `limits` could ever show of it.
    pub fn new(label: &str, call: String, succeeded: bool, output: &str, limits: HistoryLimits) -> Self {
        let original_chars = output.chars().count();
        let (head, tail) = keep_ends(
            output,
            original_chars,
            limits.latest_turn_chars.max(limits.older_turns_chars),
        );
        Self {
            label: one_line(label),
            call,
            succeeded,
            output: format!("{head}{tail}"),
            original_chars,
            read: None,
        }
    }

    fn is_old_read(&self) -> bool {
        self.read.as_ref().is_some_and(|read| read.changed)
    }

    fn stored_chars(&self) -> usize {
        self.output.chars().count()
    }

    /// At most `keep` characters: the start and the end, with a marker between
    /// them when anything is missing.
    fn shown(&self, keep: usize) -> String {
        let (head, tail) = keep_ends(&self.output, self.stored_chars(), keep);
        let kept = head.chars().count() + tail.chars().count();
        if kept == self.original_chars {
            return self.output.clone();
        }
        let missing = self.original_chars - kept;
        let how = match &self.read {
            Some(read) if read.lines > 1 => {
                ". The line numbers before and after this marker show which lines: read them with `offset` and `limit`"
            }
            Some(_) => ". `read` cannot show part of a line: use a command such as `cut -c`",
            None => "",
        };
        format!(
            "{head}\n[... {missing} of {} characters are missing here{how} ...]\n{tail}",
            self.original_chars
        )
    }
}

/// How many characters of tool output one prompt holds. Labels, notes and
/// markers are not counted.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HistoryLimits {
    /// For the last turn.
    pub latest_turn_chars: usize,
    /// For all turns before it, together.
    pub older_turns_chars: usize,
}

/// The "Prior Iterations" section, plus the counts for telemetry.
#[derive(Debug, Default)]
pub(crate) struct ShownHistory {
    /// Oldest first. A turn with nothing to show is absent.
    pub turns: Vec<ShownTurn>,
    /// Newest first, at most `LEFT_OUT_CAP`.
    pub left_out: Vec<LeftOut>,
    pub unlisted: usize,
    pub whole_count: usize,
    pub cut_count: usize,
    /// Characters of tool output shown.
    pub chars: usize,
    /// The files of the `read` results among them.
    pub read_paths: HashSet<String>,
}

impl ShownHistory {
    pub(crate) fn left_out_count(&self) -> usize {
        self.left_out.len() + self.unlisted
    }
}

#[derive(Debug, Serialize)]
pub(crate) struct ShownTurn {
    pub iteration: u32,
    pub notes: Vec<String>,
    pub results: Vec<ShownResult>,
}

#[derive(Debug, Serialize)]
pub(crate) struct ShownResult {
    pub label: String,
    pub failed: bool,
    pub output: String,
}

#[derive(Debug, Serialize)]
pub(crate) struct LeftOut {
    pub label: String,
    pub iteration: u32,
    pub why: String,
}

/// The files whose text a prompt over `turns` shows, whole or cut.
pub fn shown_read_paths(turns: &[TurnRecord], limits: HistoryLimits) -> HashSet<String> {
    select(turns, limits).read_paths
}

/// Decide what the next prompt shows of `turns`. The last one is the latest
/// turn, even when it returned nothing.
pub(crate) fn select(turns: &[TurnRecord], limits: HistoryLimits) -> ShownHistory {
    let mut history = ShownHistory::default();
    let Some((latest, older)) = turns.split_last() else {
        return history;
    };

    // Everything below walks from the newest result to the oldest, so what is
    // known at a result is about later ones.
    let mut shown_later: HashSet<&str> = HashSet::new();

    let sizes: Vec<Option<usize>> = latest
        .results
        .iter()
        .map(|result| (!result.is_old_read()).then(|| result.stored_chars()))
        .collect();
    let shares = fair_shares(&sizes, limits.latest_turn_chars);
    let mut latest_shown = Vec::new();
    for (result, share) in latest.results.iter().zip(shares).rev() {
        if result.is_old_read() {
            history.leave_out(result, latest.iteration, OLD_READ.to_string());
            continue;
        }
        if share == result.original_chars && result.succeeded {
            shown_later.insert(&result.call);
        }
        latest_shown.push(history.show(result, share));
    }
    history.push_turn(latest, latest_shown);

    let mut room = limits.older_turns_chars;
    for turn in older.iter().rev() {
        let mut shown = Vec::new();
        for result in turn.results.iter().rev() {
            let size = result.stored_chars();
            if result.is_old_read() {
                history.leave_out(result, turn.iteration, OLD_READ.to_string());
            } else if shown_later.contains(result.call.as_str()) {
                history.leave_out(result, turn.iteration, "a later run of it is shown above".to_string());
            } else if size == result.original_chars && size <= room {
                room -= size;
                if result.succeeded {
                    shown_later.insert(&result.call);
                }
                shown.push(history.show(result, size));
            } else {
                history.leave_out(result, turn.iteration, format!("{} characters", result.original_chars));
            }
        }
        history.push_turn(turn, shown);
    }
    history.turns.reverse();
    history
}

impl ShownHistory {
    fn show(&mut self, result: &ToolResult, keep: usize) -> ShownResult {
        if keep == result.original_chars {
            self.whole_count += 1;
        } else {
            self.cut_count += 1;
        }
        self.chars += keep;
        if let Some(read) = &result.read {
            self.read_paths.insert(read.path.clone());
        }
        ShownResult {
            label: result.label.clone(),
            failed: !result.succeeded,
            output: dynamic_fence(&result.shown(keep)),
        }
    }

    /// `newest_first` in the order of the walk.
    fn push_turn(&mut self, turn: &TurnRecord, mut newest_first: Vec<ShownResult>) {
        newest_first.reverse();
        if !turn.notes.is_empty() || !newest_first.is_empty() {
            self.turns.push(ShownTurn {
                iteration: turn.iteration,
                notes: turn.notes.clone(),
                results: newest_first,
            });
        }
    }

    fn leave_out(&mut self, result: &ToolResult, iteration: u32, why: String) {
        if self.left_out.len() == LEFT_OUT_CAP {
            self.unlisted += 1;
            return;
        }
        self.left_out.push(LeftOut {
            label: result.label.clone(),
            iteration,
            why,
        });
    }
}

/// Split `limit` over `sizes`. One that is smaller than an equal share keeps
/// its size, and what it leaves over goes to the bigger ones. `None` takes no
/// share.
fn fair_shares(sizes: &[Option<usize>], limit: usize) -> Vec<usize> {
    let mut by_size: Vec<(usize, usize)> = sizes.iter().enumerate().filter_map(|(i, s)| Some((i, (*s)?))).collect();
    by_size.sort_by_key(|(_, size)| *size);
    let mut shares = vec![0; sizes.len()];
    let mut left = limit;
    let mut waiting = by_size.len();
    for (i, size) in by_size {
        shares[i] = size.min(left / waiting);
        left -= shares[i];
        waiting -= 1;
    }
    shares
}

/// The first and last half of `keep` characters of `text`, which has `chars`
/// of them. The two halves are the whole text when it fits.
fn keep_ends(text: &str, chars: usize, keep: usize) -> (&str, &str) {
    let keep = keep.min(chars);
    let head = keep / 2;
    let tail = keep - head;
    let at = |n: usize| text.char_indices().nth(n).map_or(text.len(), |(i, _)| i);
    (&text[..at(head)], &text[at(chars - tail)..])
}

/// One line of at most `LABEL_CAP` characters. A line break in a command or a
/// file name must not start a prompt line.
fn one_line(text: &str) -> String {
    let mut line = String::new();
    let mut used = 0;
    for c in text.chars() {
        let escaped = match c {
            '"' | '\'' | '\\' => c.to_string(),
            _ => c.escape_debug().to_string(),
        };
        used += escaped.chars().count();
        if used >= LABEL_CAP {
            line.push('\u{2026}');
            break;
        }
        line.push_str(&escaped);
    }
    line
}

#[cfg(test)]
mod tests;
