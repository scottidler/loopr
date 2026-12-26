//! Reading a trace back: which run to read, its lines, and the filter on them.
//!
//! Only the envelope of a line is looked at (`kind` and `work`). What `data`
//! holds is up to whoever shows it.

use std::path::{Path, PathBuf};
use std::time::SystemTime;

use serde_json::Value;

use super::{LOST_KIND, TRACE_FILENAME};
use crate::query::{QueryError, list_sessions};
use crate::safe_id_segment;
use crate::slug::target_slug;
use crate::xdg;

/// One line of a trace file.
#[derive(Debug, Clone)]
pub struct TraceEntry {
    /// Number of the line in the file, from 1.
    pub number: usize,
    /// The line as it is in the file, without its newline.
    pub raw: Vec<u8>,
    /// The line as JSON, or why it cannot be read.
    pub line: Result<Value, String>,
}

impl TraceEntry {
    fn parse(number: usize, raw: &[u8]) -> Self {
        let line = serde_json::from_slice::<Value>(raw)
            .map_err(|e| e.to_string())
            .and_then(|v| match v.get("kind") {
                Some(Value::String(_)) => Ok(v),
                _ => Err("not a trace line: it has no `kind`".to_string()),
            });
        Self {
            number,
            raw: raw.to_vec(),
            line,
        }
    }

    /// Whether the line belongs to what was asked for. A broken line and a
    /// `lost` line can stand for a line of any Work, so they always do.
    pub fn matches(&self, work: Option<&str>) -> bool {
        match (&self.line, work) {
            (Ok(line), Some(work)) => line["work"] == work || line["kind"] == LOST_KIND,
            _ => true,
        }
    }
}

/// All lines of the trace at `path`. A broken line is one entry with its error,
/// and does not end the reading.
pub fn read_trace(path: &Path) -> Result<Vec<TraceEntry>, QueryError> {
    let bytes = std::fs::read(path).map_err(|source| QueryError::Io {
        path: path.to_path_buf(),
        source,
    })?;
    let bytes = bytes.strip_suffix(b"\n").unwrap_or(&bytes);
    if bytes.is_empty() {
        return Ok(Vec::new());
    }
    Ok(bytes
        .split(|b| *b == b'\n')
        .enumerate()
        .map(|(at, raw)| TraceEntry::parse(at + 1, raw))
        .collect())
}

/// The trace of the run `process`, or without it the one that was written last,
/// over all sessions of `target`. A run that wrote no trace does not count:
/// client commands make run directories too.
pub fn find_trace(target: &Path, process: Option<&str>) -> Result<PathBuf, QueryError> {
    let slug = target_slug(target).map_err(|e| QueryError::TargetSlug(e.to_string()))?;
    let mut searched = xdg::xdg_root()
        .map_err(|e| QueryError::XdgRoot(e.to_string()))?
        .join("sessions")
        .join("*")
        .join("targets")
        .join(slug)
        .join("runs");
    if let Some(process) = process {
        searched.push(process);
    }
    let run_dirs: Vec<PathBuf> = list_sessions(target, None)?
        .into_iter()
        .map(|session| session.path.join("runs"))
        .collect();
    newest_trace(&run_dirs, process).ok_or(QueryError::NoTrace { searched })
}

/// The newest non-empty trace below the `runs` directories.
fn newest_trace(run_dirs: &[PathBuf], process: Option<&str>) -> Option<PathBuf> {
    let mut newest: Option<(SystemTime, PathBuf)> = None;
    for runs in run_dirs {
        let candidates: Vec<PathBuf> = match process {
            Some(id) if safe_id_segment(id) => vec![runs.join(id)],
            Some(_) => Vec::new(),
            None => std::fs::read_dir(runs)
                .into_iter()
                .flatten()
                .flatten()
                .map(|entry| entry.path())
                .collect(),
        };
        for run in candidates {
            let trace = run.join(TRACE_FILENAME);
            let Ok(meta) = trace.metadata() else { continue };
            let Ok(modified) = meta.modified() else { continue };
            if meta.len() > 0 && newest.as_ref().is_none_or(|(at, _)| modified > *at) {
                newest = Some((modified, trace));
            }
        }
    }
    newest.map(|(_, path)| path)
}

#[cfg(test)]
mod tests;
