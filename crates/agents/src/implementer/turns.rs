//! `TurnLog`: what each turn of one attempt did, for the next prompt and for
//! the transcript.
//!
//! It also knows which reads are old. The content of a file is hashed right
//! after a `read` of it and compared with the disk before a prompt is built, so
//! it does not matter what changed the file: a tool, a command, a commit hook.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use serde::Deserialize;
use serde_json::Value;
use tracing::debug;

use context::{FileRead, HistoryLimits, ToolResult, TurnRecord, shown_read_paths};
use tools::builtin::read::DEFAULT_LIMIT;

use crate::action::AgentAction;
use crate::evidence::digest_content;

type Digest = Option<[u8; 32]>;

pub(super) struct TurnLog {
    worktree: PathBuf,
    /// `worktree` with its symlinks resolved.
    root: PathBuf,
    limits: HistoryLimits,
    turns: Vec<TurnRecord>,
    reads: Vec<ReadOnDisk>,
    /// The current turn in the order that it happened, uncut.
    outcomes: Vec<String>,
}

/// The file behind `turns[turn].results[result]`.
struct ReadOnDisk {
    turn: usize,
    result: usize,
    file: PathBuf,
    /// `None` when it could not be hashed. Such a read counts as old.
    digest: Digest,
    /// Its text is in the prompt of the current turn.
    in_prompt: bool,
}

impl TurnLog {
    pub(super) fn new(worktree: &Path, limits: HistoryLimits) -> Self {
        Self {
            worktree: worktree.to_path_buf(),
            root: worktree.canonicalize().unwrap_or_else(|_| worktree.to_path_buf()),
            limits,
            turns: Vec::new(),
            reads: Vec::new(),
            outcomes: Vec::new(),
        }
    }

    /// Start a turn. Call it after the turn's prompt is built, because the
    /// newest turn is the one that a prompt shows as the last.
    pub(super) fn begin(&mut self, iteration: u32) {
        let shown = shown_read_paths(&self.turns, self.limits);
        for read in &mut self.reads {
            read.in_prompt = self.turns[read.turn].results[read.result]
                .read
                .as_ref()
                .is_some_and(|file| !file.changed && shown.contains(&file.path));
        }
        self.outcomes.clear();
        self.turns.push(TurnRecord {
            iteration,
            ..TurnRecord::default()
        });
    }

    /// The turns so far, for the next prompt, with every read compared with the
    /// disk as it is now.
    pub(super) async fn current_turns(&mut self) -> &[TurnRecord] {
        self.compare_with_disk().await;
        &self.turns
    }

    /// The files whose text is in the current turn's prompt and that have
    /// changed since.
    pub(super) async fn outdated_in_prompt(&mut self) -> Vec<String> {
        self.compare_with_disk().await;
        let mut paths: Vec<String> = self
            .reads
            .iter()
            .filter(|read| read.in_prompt)
            .filter_map(|read| self.turns[read.turn].results[read.result].read.as_ref())
            .filter(|file| file.changed)
            .map(|file| file.path.clone())
            .collect();
        paths.sort_unstable();
        paths.dedup();
        paths
    }

    pub(super) fn outcomes(&self) -> &[String] {
        &self.outcomes
    }

    /// Harness text about the current turn.
    pub(super) fn note(&mut self, text: String) {
        self.outcomes.push(text.clone());
        if let Some(turn) = self.turns.last_mut() {
            turn.notes.push(text);
        }
    }

    /// The output of an action that ran. A command that was stopped at its time
    /// limit did not finish, so it counts as failed.
    pub(super) async fn ran(&mut self, action: &AgentAction, output: String) {
        let finished = !timed_out(action, &output);
        self.record(action, finished, &output).await;
        self.outcomes.push(output);
    }

    /// The error of an action that nothing corrected.
    pub(super) async fn failed(&mut self, action: &AgentAction, error: String) {
        self.record(action, false, &error).await;
        self.outcomes.push(error);
    }

    async fn record(&mut self, action: &AgentAction, succeeded: bool, output: &str) {
        let what = self.describe(action);
        let mut result = ToolResult::new(&what.label, what.call, succeeded, output, self.limits);
        let turn = self.turns.len().saturating_sub(1);
        let Some(record) = self.turns.last_mut() else {
            return;
        };
        if let Some((path, file)) = what.read
            && succeeded
        {
            result.read = Some(FileRead {
                path,
                lines: lines_shown(output),
                changed: false,
            });
            self.reads.push(ReadOnDisk {
                turn,
                result: record.results.len(),
                digest: digest(file.clone()).await,
                file,
                in_prompt: false,
            });
        }
        record.results.push(result);
    }

    async fn compare_with_disk(&mut self) {
        let mut now: HashMap<&Path, Digest> = HashMap::new();
        for read in &self.reads {
            if !now.contains_key(read.file.as_path()) {
                now.insert(&read.file, digest(read.file.clone()).await);
            }
        }
        for read in &self.reads {
            let changed = read.digest.is_none() || now[read.file.as_path()] != read.digest;
            if let Some(file) = &mut self.turns[read.turn].results[read.result].read {
                if changed && !file.changed {
                    debug!(path = %file.path, "history: file changed after it was read");
                }
                file.changed = changed;
            }
        }
    }

    fn describe(&self, action: &AgentAction) -> Described {
        let AgentAction::RunTool { tool, input } = action else {
            return Described {
                label: action.kind().to_string(),
                call: serde_json::to_string(action).unwrap_or_else(|_| action.kind().to_string()),
                read: None,
            };
        };
        let any_call = format!("{tool} {input}");
        let path = input.get("path").and_then(Value::as_str);
        match (tool.as_str(), path) {
            ("read", Some(path)) => {
                let (path, file) = self.resolve(path);
                let number = |key: &str| input.get(key).and_then(Value::as_u64);
                let mut label = format!("read {path}");
                for key in ["offset", "limit"] {
                    if let Some(n) = number(key) {
                        label.push_str(&format!(" {key} {n}"));
                    }
                }
                let offset = number("offset").unwrap_or(0);
                let limit = number("limit").unwrap_or(DEFAULT_LIMIT as u64);
                Described {
                    label,
                    call: format!("read {offset} {limit} {path}"),
                    read: Some((path, file)),
                }
            }
            ("write" | "edit", Some(path)) => Described {
                label: format!("{tool} {}", self.resolve(path).0),
                call: any_call,
                read: None,
            },
            ("bash", _) => Described {
                label: match input.get("command").and_then(Value::as_str) {
                    Some(command) => format!("bash {command}"),
                    None => any_call.clone(),
                },
                call: any_call,
                read: None,
            },
            _ => Described {
                label: any_call.clone(),
                call: any_call,
                read: None,
            },
        }
    }

    fn resolve(&self, path: &str) -> (String, PathBuf) {
        resolve_in(&self.worktree, &self.root, path)
    }
}

/// The file that the tools open for `path`, and its name for the agent:
/// relative to the worktree, or absolute outside of it. Symlinks and `..` are
/// followed on disk, as the tools do. A path that does not exist keeps its
/// spelling. `root` is `worktree` with its symlinks resolved.
pub(crate) fn resolve_in(worktree: &Path, root: &Path, path: &str) -> (String, PathBuf) {
    let asked = worktree.join(path);
    let file = asked.canonicalize().unwrap_or(asked);
    let inside = file
        .strip_prefix(root)
        .or_else(|_| file.strip_prefix(worktree))
        .unwrap_or(&file);
    let name = inside.components().collect::<PathBuf>().to_string_lossy().into_owned();
    (name, file)
}

struct Described {
    label: String,
    call: String,
    /// For a `read`: the name and the file, from `resolve`.
    read: Option<(String, PathBuf)>,
}

/// The fields of tool results that the log needs. Results cross the
/// `ToolExecutor` seam as JSON text.
#[derive(Default, Deserialize)]
#[serde(default)]
struct ToolOutput {
    timed_out: bool,
    lines_shown: usize,
}

fn timed_out(action: &AgentAction, output: &str) -> bool {
    matches!(action, AgentAction::RunTool { tool, .. } if tool == "bash") && parsed(output).timed_out
}

fn lines_shown(output: &str) -> usize {
    parsed(output).lines_shown
}

fn parsed(output: &str) -> ToolOutput {
    serde_json::from_str(output).unwrap_or_default()
}

/// `None` for a file that is gone or cannot be read. Only a regular file is
/// opened, because opening a FIFO would block.
async fn digest(file: PathBuf) -> Digest {
    tokio::task::spawn_blocking(move || {
        let regular = std::fs::metadata(&file).ok()?.is_file();
        regular.then(|| digest_content(&file).ok()).flatten()
    })
    .await
    .ok()
    .flatten()
}

#[cfg(test)]
mod tests;
