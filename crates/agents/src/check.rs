//! `CheckRunner`: executes the configured `reviewer.check-commands` in a
//! Bundle's checkout and returns typed outcomes.
//!
//! Phase 10 of `docs/design/2026-07-11-verified-swarm.md`. The Reviewer runs
//! these checks BEFORE the LLM turn and code-gates the verdict on their exit
//! codes: the LLM never overrides a red check. Persisted evidence is a
//! `domain::CheckRun` per command (written by `run_reviewer`).
//!
//! ## Failure taxonomy (the load-bearing distinction)
//!
//! Each command is run by spawning its program DIRECTLY (argv[0] + args), not
//! via `sh -c`, so the check tool itself sits at the OS spawn boundary:
//!
//! - **No verdict** (`environment_error: Some`): the program could not be
//!   spawned (`command not found`), or it ran past the lane's wall-clock
//!   limit and was killed. Neither says anything about the code, so the
//!   Reviewer maps it to a Blocked Work with no LLM turn. Asking the LLM to
//!   fix infra burns `max_work_attempts` at max cost. A timeout can also be
//!   an infinite loop in the code; the Director decides whether to retry.
//! - **Ran to exit, nonzero** (`environment_error: None`, `exit_code != 0`): a
//!   CODE signal. The deterministic accept gate overrides an LLM `Accept` to
//!   `ChangeRequested`.
//! - **Ran to exit, zero**: green.
//!
//! Execution reuses the tools crate's heavy-lane spawn infrastructure
//! (`LaneRouter::spawn` with `Lane::Heavy`): existing wall-clock timeout,
//! bounded/persisted output, process-group kill on timeout.

use std::future::Future;
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::sync::Arc;

use serde_json::{Value, json};
use tracing::{debug, warn};
use uuid::Uuid;

use llm::CallContext;
use tools::{Lane, LaneRouter, PersistConfig};

/// Kind of the trace line of one executed check.
const CHECK_KIND: &str = "check";

/// One executed (or attempted) check command and its outcome.
///
/// `environment_error` is the sole discriminant between an environment failure
/// and a code signal: `Some` means the check gave no verdict (it never spawned,
/// or it timed out); `None` means it ran to exit and `exit_code` is
/// authoritative.
#[derive(Debug, Clone)]
pub struct CheckOutcome {
    /// The command as configured / executed (argv joined for display).
    pub command: String,
    /// Process exit code. `0` = green; nonzero = red (code signal). `-1` is
    /// the placeholder when `environment_error` is set.
    pub exit_code: i32,
    /// Combined stdout+stderr, already bounded by the tools spawn layer's
    /// `MAX_INLINE_OUTPUT`. Empty if the process never spawned; partial if it
    /// timed out.
    pub combined_output: String,
    /// The file with the whole output, when `combined_output` was cut.
    pub persisted_output_path: Option<PathBuf>,
    /// Wall-clock duration in milliseconds.
    pub duration_ms: u64,
    /// `Some(detail)` iff the check gave no verdict: the spawn failed, or the
    /// process timed out. Environment problem -> Blocked, no LLM turn.
    pub environment_error: Option<String>,
    /// It did not run, because the operator has overruled what it is about, for this
    /// reason. `exit_code` is `-1` then.
    pub overruled: Option<String>,
}

impl CheckOutcome {
    /// The command ran to exit with a nonzero exit code: a code signal the deterministic accept gate acts on.
    pub fn is_red(&self) -> bool {
        self.environment_error.is_none() && self.overruled.is_none() && self.exit_code != 0
    }
}

/// Executes check commands against a checkout and returns one outcome per
/// command. Named as `Arc<dyn CheckRunner>` in `ReviewerDeps` per the design
/// doc's API Design; the boxed-future signature keeps the trait
/// dyn-compatible without pulling in `async_trait`.
pub trait CheckRunner: Send + Sync {
    fn run<'a>(
        &'a self,
        checkout_path: &'a Path,
        commands: &'a [String],
    ) -> Pin<Box<dyn Future<Output = Vec<CheckOutcome>> + Send + 'a>>;

    /// `run` without the `check` lines of the trace, for a run on broken code:
    /// a nonzero exit is wanted there, and the caller writes its own line. A
    /// runner that writes to the trace overrides it.
    fn run_untraced<'a>(
        &'a self,
        checkout_path: &'a Path,
        commands: &'a [String],
    ) -> Pin<Box<dyn Future<Output = Vec<CheckOutcome>> + Send + 'a>> {
        self.run(checkout_path, commands)
    }
}

/// Production `CheckRunner`: shells each command through the tools crate's
/// heavy-lane spawn path (`LaneRouter::spawn`), inheriting its timeout,
/// output bounding, and process-group kill.
pub struct ProductionCheckRunner {
    router: Arc<LaneRouter>,
    persist_base: Option<PathBuf>,
}

impl ProductionCheckRunner {
    pub fn new(router: Arc<LaneRouter>, persist_base: Option<PathBuf>) -> Self {
        Self { router, persist_base }
    }
}

impl CheckRunner for ProductionCheckRunner {
    fn run<'a>(
        &'a self,
        checkout_path: &'a Path,
        commands: &'a [String],
    ) -> Pin<Box<dyn Future<Output = Vec<CheckOutcome>> + Send + 'a>> {
        Box::pin(self.run_all(checkout_path, commands, record))
    }

    fn run_untraced<'a>(
        &'a self,
        checkout_path: &'a Path,
        commands: &'a [String],
    ) -> Pin<Box<dyn Future<Output = Vec<CheckOutcome>> + Send + 'a>> {
        Box::pin(self.run_all(checkout_path, commands, |_| {}))
    }
}

/// Write one check to the trace, as soon as it ended: a later one can hang. For
/// whoever runs a check in another way than [`ProductionCheckRunner`].
pub fn record(outcome: &CheckOutcome) {
    CallContext::current().record(CHECK_KIND, trace_data(outcome));
}

/// What a trace line says about one check.
pub(crate) fn trace_data(outcome: &CheckOutcome) -> Value {
    json!({
        "command": outcome.command,
        "exit_code": outcome.exit_code,
        "duration_ms": outcome.duration_ms,
        "output": outcome.combined_output,
        "output_file": outcome.persisted_output_path.as_ref().map(|p| p.display().to_string()),
        "environment_error": outcome.environment_error,
        "overruled": outcome.overruled,
    })
}

impl ProductionCheckRunner {
    async fn run_all(&self, checkout_path: &Path, commands: &[String], done: fn(&CheckOutcome)) -> Vec<CheckOutcome> {
        let mut outcomes = Vec::with_capacity(commands.len());
        for command in commands {
            let outcome = self.run_one(checkout_path, command).await;
            done(&outcome);
            outcomes.push(outcome);
        }
        outcomes
    }

    async fn run_one(&self, checkout_path: &Path, command: &str) -> CheckOutcome {
        debug!(command = %command, checkout = %checkout_path.display(), "check: running");

        // Tokenize the command into argv and spawn the program directly, so a
        // missing tool surfaces as a genuine OS spawn error (the env-vs-code
        // boundary) rather than a shell's 127 exit code.
        let argv: Vec<String> = command.split_whitespace().map(str::to_string).collect();
        let Some((program, args)) = argv.split_first() else {
            return CheckOutcome {
                command: command.to_string(),
                exit_code: -1,
                combined_output: String::new(),
                persisted_output_path: None,
                duration_ms: 0,
                environment_error: Some("empty check command".to_string()),
                overruled: None,
            };
        };

        let mut cmd = tokio::process::Command::new(program);
        cmd.args(args);
        cmd.current_dir(checkout_path);
        cmd.stdout(std::process::Stdio::piped());
        cmd.stderr(std::process::Stdio::piped());

        let persist = PersistConfig {
            base: self.persist_base.as_deref(),
            invocation_id: Some(Uuid::now_v7()),
        };

        match self.router.spawn(cmd, Lane::Heavy, checkout_path, None, persist).await {
            Ok(result) => {
                let environment_error = result.timed_out.then(|| {
                    warn!(command = %command, duration_ms = result.duration_ms, "check: timed out (environment)");
                    format!("timed out; killed after {}ms", result.duration_ms)
                });
                CheckOutcome {
                    command: command.to_string(),
                    exit_code: result.exit_code,
                    combined_output: result.combined_output,
                    persisted_output_path: result.persisted_output_path,
                    duration_ms: result.duration_ms,
                    environment_error,
                    overruled: None,
                }
            }
            Err(e) => {
                // `LaneRouter::spawn` only errors on a spawn-level failure
                // (program not found / exec failure) or a closed lane; both
                // are environment problems, not code signals.
                warn!(command = %command, error = %e, "check: spawn-level failure (environment)");
                CheckOutcome {
                    command: command.to_string(),
                    exit_code: -1,
                    combined_output: String::new(),
                    persisted_output_path: None,
                    duration_ms: 0,
                    environment_error: Some(format!("could not be spawned: {e}")),
                    overruled: None,
                }
            }
        }
    }
}

#[cfg(test)]
mod tests;
