use std::path::PathBuf;
use std::time::Instant;

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use tracing::{debug, instrument};

use crate::builtin::path::{PathError, atomic_write, resolve};
use crate::error::ToolError;
use crate::syntax::{self, Before};
use crate::tool::ToolContext;

pub const DESCRIPTION: &str = "Replace a unique occurrence of `old_string` with `new_string` in \
a file. Fails if `old_string` appears zero or more than one time; the agent must include enough \
surrounding context to make the match unique.";

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Input {
    pub path: PathBuf,
    pub old_string: String,
    pub new_string: String,
}

#[derive(Debug, Serialize)]
pub struct Output {
    pub path: PathBuf,
    pub bytes_written: usize,
    pub replacements: usize,
    /// What is wrong with the syntax of a config file that was fine before.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
}

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("path escapes sandbox: {0}")]
    SandboxViolation(String),
    #[error("path denied: {0}")]
    PathDenied(String),
    #[error("failed to read {path}: {source}")]
    ReadIo { path: PathBuf, source: std::io::Error },
    #[error("failed to write {path}: {source}")]
    WriteIo { path: PathBuf, source: std::io::Error },
    #[error("file is not valid UTF-8: {0}")]
    NonUtf8(PathBuf),
    #[error("old_string did not match any occurrence in {0}")]
    NoMatch(PathBuf),
    #[error("old_string matched {count} occurrences in {path}; agent must disambiguate")]
    MultipleMatches { path: PathBuf, count: usize },
}

impl From<Error> for ToolError {
    fn from(e: Error) -> Self {
        match e {
            Error::SandboxViolation(s) => Self::SandboxViolation(s),
            Error::PathDenied(s) => Self::PathDenied(s),
            Error::ReadIo { path, source } | Error::WriteIo { path, source } => Self::Io(std::io::Error::new(
                source.kind(),
                format!("{}: {}", path.display(), source),
            )),
            Error::NoMatch(p) => {
                Self::ExecutionFailed(format!("old_string did not match any occurrence in {}", p.display()))
            }
            Error::MultipleMatches { path, count } => Self::ExecutionFailed(format!(
                "old_string matched {count} occurrences in {}; agent must disambiguate",
                path.display()
            )),
            Error::NonUtf8(p) => Self::ExecutionFailed(format!("file is not valid UTF-8: {}", p.display())),
        }
    }
}

#[instrument(
    name = "tool.edit",
    level = "debug",
    skip_all,
    fields(
        tool_name = "edit",
        lane = "local",
        path = %input.path.display(),
        old_chars = input.old_string.len(),
        new_chars = input.new_string.len(),
        working_dir = %ctx.working_dir.display(),
    ),
    err,
)]
pub async fn execute(input: Input, ctx: &ToolContext) -> Result<Output, Error> {
    let started = Instant::now();
    let resolved = resolve(&input.path, ctx).map_err(|e| match e {
        PathError::Escape(s) => Error::SandboxViolation(s),
        PathError::Denied(s) => Error::PathDenied(s),
    })?;

    let bytes = tokio::fs::read(&resolved).await.map_err(|source| Error::ReadIo {
        path: resolved.clone(),
        source,
    })?;
    // Finding 5: reject non-UTF8 files instead of round-tripping through
    // `from_utf8_lossy`, which silently replaces invalid bytes with U+FFFD
    // and would destroy the file's binary content on write-back.
    let before = String::from_utf8(bytes).map_err(|_| Error::NonUtf8(resolved.clone()))?;

    let count = before.matches(&input.old_string).count();
    match count {
        0 => return Err(Error::NoMatch(resolved)),
        1 => {}
        n => {
            return Err(Error::MultipleMatches {
                path: resolved,
                count: n,
            });
        }
    }

    let after = before.replacen(&input.old_string, &input.new_string, 1);
    let after_bytes = after.as_bytes();
    // Finding 5: temp-then-rename so a crash mid-write never truncates the
    // existing file.
    atomic_write(&resolved, after_bytes)
        .await
        .map_err(|source| Error::WriteIo {
            path: resolved.clone(),
            source,
        })?;

    debug!(
        elapsed_ms = started.elapsed().as_millis() as u64,
        bytes = after_bytes.len(),
        replacements = 1,
        "tool: ok"
    );
    let note = syntax::note(&resolved, &Before::Text(before.into_bytes()), after_bytes);
    Ok(Output {
        path: resolved,
        bytes_written: after_bytes.len(),
        replacements: 1,
        note,
    })
}

#[cfg(test)]
mod tests;
