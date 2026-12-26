//! `trace.jsonl`: the whole record of what one process did, one JSON object
//! per line. Unlike `events.log` it does not depend on the log level, and
//! nothing in it is cut.
//!
//! This module knows the envelope of a line (time, kind, ids) and how to get
//! it on disk. What `data` holds is up to the caller.
//!
//! Writes are synchronous: a line that announces something has to be on disk
//! before that something starts. A line that cannot be written costs a `warn!`
//! and never the run. The file is opened again on the next line, which is then
//! preceded by a `lost` line with the number of missing ones.

pub(crate) mod query;

use std::fs::{File, OpenOptions};
use std::io::{self, Write};
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, PoisonError};
use std::time::{SystemTime, UNIX_EPOCH};

use serde::Serialize;
use serde_json::{Value, json};

/// File name of the trace in a process's run directory, beside `events.log`.
pub const TRACE_FILENAME: &str = "trace.jsonl";

/// Kind of the line that stands in for lines that could not be written.
pub const LOST_KIND: &str = "lost";

/// Owner only: the trace holds whole prompts, replies and command output.
const TRACE_MODE: u32 = 0o600;

/// Who a line belongs to. An id that does not apply is `None`, and `iteration`
/// is 0 outside of a turn.
#[derive(Debug, Default, Clone, Copy, Serialize)]
pub struct TraceIds<'a> {
    pub plan: Option<&'a str>,
    pub work: Option<&'a str>,
    pub attempt: Option<u32>,
    pub bundle: Option<&'a str>,
    pub role: Option<&'a str>,
    pub iteration: u32,
}

#[derive(Serialize)]
struct Line<'a> {
    ts: u64,
    kind: &'a str,
    #[serde(flatten)]
    ids: TraceIds<'a>,
    data: &'a Value,
}

impl Line<'_> {
    fn append_to(&self, buf: &mut Vec<u8>) -> io::Result<()> {
        serde_json::to_writer(&mut *buf, self)?;
        buf.push(b'\n');
        Ok(())
    }
}

/// Append-only writer of one trace file. Shared by all tasks of the process
/// behind an `Arc`.
#[derive(Debug)]
pub struct Trace {
    path: PathBuf,
    state: Mutex<State>,
}

#[derive(Debug, Default)]
struct State {
    /// `None` before the first line, and after a line that failed.
    file: Option<File>,
    /// Lines that failed since the last one that was written.
    lost: u64,
}

impl Trace {
    /// A writer for `path`. The file is created with the first line, so this
    /// cannot fail.
    pub fn new(path: impl Into<PathBuf>) -> Self {
        Self {
            path: path.into(),
            state: Mutex::new(State::default()),
        }
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Append one line and return whether it was written. A failure is logged
    /// and counted here, so most callers have nothing to do about it.
    pub fn record(&self, kind: &str, ids: TraceIds<'_>, data: &Value) -> bool {
        let mut state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        match self.write(&mut state, kind, ids, data) {
            Ok(()) => {
                state.lost = 0;
                true
            }
            Err(e) => {
                state.file = None;
                state.lost += 1;
                tracing::warn!(
                    path = %self.path.display(),
                    kind,
                    lost = state.lost,
                    error = %e,
                    "trace line could not be written"
                );
                false
            }
        }
    }

    fn write(&self, state: &mut State, kind: &str, ids: TraceIds<'_>, data: &Value) -> io::Result<()> {
        let ts = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |d| d.as_millis() as u64);
        let mut buf = Vec::new();
        if state.lost > 0 {
            let count = json!({ "count": state.lost });
            Line {
                ts,
                kind: LOST_KIND,
                ids: TraceIds::default(),
                data: &count,
            }
            .append_to(&mut buf)?;
        }
        Line { ts, kind, ids, data }.append_to(&mut buf)?;

        let file = match &mut state.file {
            Some(file) => file,
            None => state.file.insert(self.open()?),
        };
        let end = file.metadata()?.len();
        file.write_all(&buf).inspect_err(|_| {
            // Half a line would also spoil the next one. If the file cannot be
            // cut either, the reader reports the broken line.
            if let Err(e) = file.set_len(end) {
                tracing::warn!(path = %self.path.display(), error = %e, "half a trace line stays in the file");
            }
        })
    }

    fn open(&self) -> io::Result<File> {
        OpenOptions::new()
            .create(true)
            .append(true)
            .mode(TRACE_MODE)
            .open(&self.path)
    }
}

#[cfg(test)]
mod tests;
