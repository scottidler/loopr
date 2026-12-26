//! `RunLog`: the `bash` runs an implementer attempt made since its last file
//! change: a successful `write` or `edit`, or a `bash` call or a commit that
//! changed an in-scope file. The harness decides what "after the last change" means; the
//! model never reports it.

mod snapshot;

pub(crate) use snapshot::{OnDisk, ScopeSnapshot, on_disk};

use std::collections::VecDeque;

use serde::Deserialize;
use tracing::{debug, warn};

use domain::{RecordedRun, RecordedRuns};

use crate::action::AgentAction;
use crate::dispatch::ActionResult;
use crate::reviewer::tail_capped;

pub(crate) const MAX_RECORDED_RUNS: usize = 10;
pub(crate) const RUN_OUTPUT_TAIL_BYTES: usize = 2048;

/// The slice of `tools::builtin::bash::Output` the record keeps. Tool
/// results cross the `ToolExecutor` seam as JSON text.
#[derive(Deserialize)]
struct BashResult {
    combined_output: String,
    exit_code: i32,
    timed_out: bool,
}

#[derive(Default)]
pub(crate) struct RunLog {
    runs: VecDeque<RecordedRun>,
    dropped: u32,
}

impl RunLog {
    /// `action` changed an in-scope file in another way than `write` and `edit`,
    /// so the runs before it say nothing about the files as they are. Call it
    /// before `observe`, which adds the run of a `bash` call itself.
    pub(crate) fn files_changed(&mut self, action: &str) {
        self.clear(action);
    }

    /// Feed one dispatched action and its result. A failed tool call
    /// (`ActionResult::Error`) has no exit code, so it records nothing, and a
    /// failed `write` or `edit` changed no file.
    pub(crate) fn observe(&mut self, action: &AgentAction, result: &ActionResult) {
        let AgentAction::RunTool { tool, input } = action else {
            return;
        };
        let ActionResult::ToolOutput(output) = result else {
            return;
        };
        match tool.as_str() {
            "write" | "edit" => self.clear(tool),
            "bash" => self.record(input, output),
            _ => {}
        }
    }

    fn clear(&mut self, tool: &str) {
        if !self.runs.is_empty() {
            debug!(
                tool,
                cleared_runs = self.runs.len(),
                "evidence: file change cleared recorded runs"
            );
        }
        *self = Self::default();
    }

    fn record(&mut self, input: &serde_json::Value, output: &str) {
        let Some(command) = input.get("command").and_then(serde_json::Value::as_str) else {
            warn!("evidence: bash call without a command string; run not recorded");
            return;
        };
        let result: BashResult = match serde_json::from_str(output) {
            Ok(r) => r,
            Err(e) => {
                warn!(error = %e, "evidence: unreadable bash result; run not recorded");
                return;
            }
        };
        if self.runs.len() == MAX_RECORDED_RUNS {
            self.runs.pop_front();
            self.dropped = self.dropped.saturating_add(1);
        }
        self.runs.push_back(RecordedRun {
            command: command.to_string(),
            exit_code: result.exit_code,
            timed_out: result.timed_out,
            output_tail: tail_capped(&result.combined_output, RUN_OUTPUT_TAIL_BYTES),
        });
        debug!(
            exit_code = result.exit_code,
            timed_out = result.timed_out,
            recorded_runs = self.runs.len(),
            dropped_runs = self.dropped,
            "evidence: bash run recorded"
        );
    }

    pub(crate) fn into_recorded(self) -> RecordedRuns {
        RecordedRuns {
            runs: self.runs.into(),
            dropped: self.dropped,
        }
    }
}

#[cfg(test)]
mod tests;
