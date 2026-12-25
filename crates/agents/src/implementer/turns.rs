//! `TurnLog`: what each turn of one attempt did, for the next prompt and for
//! the transcript.

use std::path::{Component, Path, PathBuf};

use serde_json::Value;

use context::{HistoryLimits, ToolResult, TurnRecord};
use tools::builtin::read::DEFAULT_LIMIT;

use crate::action::AgentAction;
use crate::scope;

pub(super) struct TurnLog<'a> {
    worktree: &'a Path,
    scope_files: &'a [String],
    limits: HistoryLimits,
    turns: Vec<TurnRecord>,
    /// The current turn in the order that it happened, uncut.
    outcomes: Vec<String>,
}

impl<'a> TurnLog<'a> {
    pub(super) fn new(worktree: &'a Path, scope_files: &'a [String], limits: HistoryLimits) -> Self {
        Self {
            worktree,
            scope_files,
            limits,
            turns: Vec::new(),
            outcomes: Vec::new(),
        }
    }

    /// Start a turn. Call it after the turn's prompt is built, because the
    /// newest turn is the one that a prompt shows as the last.
    pub(super) fn begin(&mut self, iteration: u32) {
        self.outcomes.clear();
        self.turns.push(TurnRecord {
            iteration,
            ..TurnRecord::default()
        });
    }

    pub(super) fn turns(&self) -> &[TurnRecord] {
        &self.turns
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

    /// The output of an action that succeeded. `scope_changed` says that an
    /// in-scope file differs after it.
    pub(super) fn succeeded(&mut self, action: &AgentAction, output: String, scope_changed: bool) {
        self.record(action, true, &output, scope_changed);
        self.outcomes.push(output);
    }

    /// The error of an action that nothing corrected.
    pub(super) fn failed(&mut self, action: &AgentAction, error: String, scope_changed: bool) {
        self.record(action, false, &error, scope_changed);
        self.outcomes.push(error);
    }

    /// A failed action that the agent may still correct. It leaves a result
    /// only when it changed files, because the earlier reads of them are
    /// stale however the correction goes.
    pub(super) fn failed_first_try(&mut self, action: &AgentAction, error: &str, scope_changed: bool) {
        if scope_changed {
            self.record(action, false, error, scope_changed);
        }
    }

    fn record(&mut self, action: &AgentAction, succeeded: bool, output: &str, scope_changed: bool) {
        let what = describe(action, self.worktree);
        let mut result = ToolResult::new(&what.label, what.call, succeeded, output, self.limits);
        match what.file {
            Some(FileAccess::Read(path)) if succeeded => result.read = Some(path),
            Some(FileAccess::Change(path)) if succeeded => result.changed = vec![path],
            _ => {}
        }
        if scope_changed {
            result.changed.extend(self.in_scope_reads());
        }
        if let Some(turn) = self.turns.last_mut() {
            turn.results.push(result);
        }
    }

    /// The snapshot is one digest over all files, so any of them can be the one
    /// that changed.
    fn in_scope_reads(&self) -> Vec<String> {
        let mut read: Vec<String> = self
            .turns
            .iter()
            .flat_map(|turn| &turn.results)
            .filter_map(|result| result.read.clone())
            .collect();
        read.sort_unstable();
        read.dedup();
        scope::partition_by_scope(&read, self.scope_files).0
    }
}

enum FileAccess {
    Read(String),
    Change(String),
}

struct Described {
    label: String,
    call: String,
    file: Option<FileAccess>,
}

fn describe(action: &AgentAction, worktree: &Path) -> Described {
    let AgentAction::RunTool { tool, input } = action else {
        return Described {
            label: action.kind().to_string(),
            call: serde_json::to_string(action).unwrap_or_else(|_| action.kind().to_string()),
            file: None,
        };
    };
    let path = input
        .get("path")
        .and_then(Value::as_str)
        .map(|p| relative_path(p, worktree));
    let any_call = format!("{tool} {input}");
    match (tool.as_str(), path) {
        ("read", Some(path)) => {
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
                file: Some(FileAccess::Read(path)),
            }
        }
        ("write" | "edit", Some(path)) => Described {
            label: format!("{tool} {path}"),
            call: any_call,
            file: Some(FileAccess::Change(path)),
        },
        ("bash", _) => Described {
            label: match input.get("command").and_then(Value::as_str) {
                Some(command) => format!("bash {command}"),
                None => any_call.clone(),
            },
            call: any_call,
            file: None,
        },
        _ => Described {
            label: any_call.clone(),
            call: any_call,
            file: None,
        },
    }
}

/// One name per file, whichever way the agent wrote it: `src/a.rs`,
/// `./src/a.rs` or the full path. A path outside the worktree stays absolute.
fn relative_path(path: &str, worktree: &Path) -> String {
    let mut plain = PathBuf::new();
    for part in worktree.join(path).components() {
        match part {
            Component::CurDir => {}
            Component::ParentDir => {
                plain.pop();
            }
            other => plain.push(other),
        }
    }
    let inside = match worktree.canonicalize() {
        Ok(resolved) => plain.strip_prefix(worktree).or_else(|_| plain.strip_prefix(resolved)),
        Err(_) => plain.strip_prefix(worktree),
    };
    inside.unwrap_or(&plain).to_string_lossy().into_owned()
}

#[cfg(test)]
mod tests;
