//! Post-merge validation runner.
//!
//! `run_validation` executes each configured shell command sequentially
//! in the target directory. The first non-zero exit stops the sequence
//! and returns `ValidationFailure`; all commands passing returns
//! `Ok(Vec<CommandOutcome>)`. Every command that was started is captured as a
//! `CommandOutcome`, so the caller (`lib.rs`) can persist a `CheckRun` per
//! command: evidence for green and red runs. A command that timed out or could
//! not be spawned has no exit code, and is captured with [`NO_EXIT_CODE`]:
//! without a record of it, an older green run of the same command would still
//! be the newest one.
//!
//! Process lifetime: `.kill_on_drop(true)` is set on every `Command` so
//! that dropping the future on timeout cancellation kills the OS process.
//! `tokio::time::timeout` wraps each command independently.
//!
//! Output cap: combined stdout+stderr is capped at `OUTPUT_CAP_BYTES`
//! (64 KiB) before being stored as the excerpt. The cap keeps a head+tail
//! split rather than the head alone: cargo/test runners put the actual
//! failure at the TAIL of their output, so a head-only truncation
//! discarded exactly the lines an operator needs. This bounds in-memory
//! accumulation for the excerpt; an infinite-output command is killed by
//! the timeout, not this cap. The digest is over the FULL combined
//! output (uncapped), so it stays a tamper-evident fingerprint even when
//! the excerpt is truncated.

use std::path::Path;
use std::time::{Duration, Instant};

use sha2::{Digest, Sha256};
use tokio::process::Command;
use tokio::time::timeout;
use tools::env::scrubbed;
use tracing::{debug, instrument, warn};

const OUTPUT_CAP_BYTES: usize = 65536; // 64 KiB

#[derive(Debug)]
pub(crate) struct ValidationError {
    pub command: String,
    pub exit_code: Option<i32>,
    pub log: String,
}

/// The exit code on record for a command that has none: it timed out, could not
/// be spawned, or was killed by a signal. It says nothing about the code.
pub(crate) const NO_EXIT_CODE: i32 = -1;

/// One validation command that was started. Carries everything
/// `domain::CheckRun::new` needs; the caller supplies the bundle/work
/// identity and `Role::Integrator`.
#[derive(Debug, Clone)]
pub(crate) struct CommandOutcome {
    pub command: String,
    pub exit_code: i32,
    pub output_digest: String,
    pub output_excerpt: String,
    pub duration_ms: u64,
}

/// `run_validation` failure: the triggering error, plus every
/// `CommandOutcome` the sequence produced, including the one of the command that
/// failed. The caller persists a `CheckRun` for each outcome.
#[derive(Debug)]
pub(crate) struct ValidationFailure {
    pub error: ValidationError,
    pub outcomes: Vec<CommandOutcome>,
}

/// What one command said about a checkout.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Validated {
    /// `None` when it says nothing about the code: it timed out, was killed, or could
    /// not be started.
    pub exit_code: Option<i32>,
    pub output: String,
}

/// Run one validation command in `checkout`, as after a merge.
pub async fn validate(command: &str, limit: Duration, checkout: &Path) -> Validated {
    let (outcome, _) = run_one(command, limit, checkout).await;
    Validated {
        exit_code: Some(outcome.exit_code).filter(|code| *code != NO_EXIT_CODE),
        output: outcome.output_excerpt,
    }
}

pub(crate) async fn run_validation(
    commands: &[String],
    cmd_timeout: Duration,
    target: &Path,
) -> Result<Vec<CommandOutcome>, ValidationFailure> {
    let mut outcomes = Vec::with_capacity(commands.len());
    for cmd in commands {
        let (outcome, error) = run_one(cmd, cmd_timeout, target).await;
        outcomes.push(outcome);
        if let Some(error) = error {
            return Err(ValidationFailure { error, outcomes });
        }
    }
    Ok(outcomes)
}

#[instrument(
    name = "integrator.validation.run_one",
    level = "debug",
    skip_all,
    fields(command = cmd, timeout_ms = cmd_timeout.as_millis() as u64, elapsed_ms = tracing::field::Empty),
)]
async fn run_one(cmd: &str, cmd_timeout: Duration, target: &Path) -> (CommandOutcome, Option<ValidationError>) {
    let started = Instant::now();
    let mut command = scrubbed(Command::new("sh"));
    command.arg("-c").arg(cmd).current_dir(target).kill_on_drop(true);
    let result = timeout(cmd_timeout, command.output()).await;
    let elapsed_ms = started.elapsed().as_millis() as u64;
    tracing::Span::current().record("elapsed_ms", elapsed_ms);

    let no_exit_code = |log: String| (NO_EXIT_CODE, log.into_bytes(), None);
    let (exit_code, output, status) = match result {
        Err(_elapsed) => {
            warn!(command = cmd, elapsed_ms, "integrator.validation: command timed out");
            no_exit_code(format!("timed out after {:.1}s", cmd_timeout.as_secs_f64()))
        }
        Ok(Err(io)) => {
            warn!(command = cmd, elapsed_ms, error = %io, "integrator.validation: spawn/io error");
            no_exit_code(format!("spawn/io error: {io}"))
        }
        Ok(Ok(out)) => {
            let mut combined = out.stdout;
            combined.extend_from_slice(&out.stderr);
            (out.status.code().unwrap_or(NO_EXIT_CODE), combined, Some(out.status))
        }
    };
    let outcome = CommandOutcome {
        command: cmd.to_string(),
        exit_code,
        output_digest: hex_encode(&Sha256::digest(&output)),
        output_excerpt: cap_head_tail(&output, OUTPUT_CAP_BYTES),
        duration_ms: elapsed_ms,
    };
    if status.is_some_and(|s| s.success()) {
        debug!(command = cmd, elapsed_ms, "integrator.validation: command ok");
        return (outcome, None);
    }
    warn!(
        command = cmd,
        elapsed_ms, exit_code, "integrator.validation: command failed"
    );
    let error = ValidationError {
        command: cmd.to_string(),
        exit_code: status.and_then(|s| s.code()),
        log: outcome.output_excerpt.clone(),
    };
    (outcome, Some(error))
}

/// Cap `bytes` to `cap`, keeping a head+tail split with an elision
/// marker when oversized (cargo/test failures live at the tail).
/// `from_utf8_lossy` makes the byte-boundary slices panic-safe.
fn cap_head_tail(bytes: &[u8], cap: usize) -> String {
    if bytes.len() <= cap {
        return String::from_utf8_lossy(bytes).into_owned();
    }
    let half = cap / 2;
    let head = &bytes[..half];
    let tail = &bytes[bytes.len() - half..];
    let omitted = bytes.len() - 2 * half;
    format!(
        "{}\n... [{omitted} bytes omitted] ...\n{}",
        String::from_utf8_lossy(head),
        String::from_utf8_lossy(tail)
    )
}

/// Lowercase-hex encode a byte slice (avoids a `hex` crate dependency for
/// the one sha256 digest site; mirrors `agents::reviewer`'s local copy).
fn hex_encode(bytes: &[u8]) -> String {
    use std::fmt::Write;
    let mut s = String::with_capacity(bytes.len() * 2);
    for b in bytes {
        let _ = write!(s, "{b:02x}");
    }
    s
}

#[cfg(test)]
mod tests;
