//! The configured checks on the merged branch: the ones of the reviews and the ones
//! after a merge, each run in the way that it runs there and in a new checkout. The same
//! command can be in both lists, and only one of them has a shell.
//!
//! A red one is a result, and blocks. One that could not run says nothing about the
//! code, so nobody could repair it: the audit stays unfinished, the Plan stalls with
//! the reason, and its revival runs the checks again.

use std::sync::Arc;
use std::time::Instant;

use agents::{CheckOutcome, CheckRunner, ProductionCheckRunner, record_check};
use context::cut::cut;
use domain::{Audit, AuditCheck, CheckKind};
use llm::{CallContext, LlmClient};
use tracing::{info, warn};

use crate::daemon::DaemonContext;
use crate::daemon::context::checkout_for_audit;

/// Characters of an output that are kept.
const OUTPUT_CHARS: usize = 4_000;

/// A first run in a new checkout can use up its time with the build. The second one
/// finds what the first one has built.
const TRIES: u32 = 2;

/// The shell could not run the command.
const NOT_RUNNABLE: [i32; 2] = [126, 127];

fn commands<L: LlmClient + Send + Sync + 'static>(ctx: &DaemonContext<L>) -> impl Iterator<Item = (CheckKind, &str)> {
    let of_reviews = ctx.reviewer_config.check_commands.iter();
    let after_merges = ctx.integrator_config.validation_commands.iter();
    let of_reviews = of_reviews.map(|command| (CheckKind::Review, command.as_str()));
    of_reviews.chain(after_merges.map(|command| (CheckKind::Merge, command.as_str())))
}

/// Whether the results in `audit` are those of the commands that are configured now. They
/// are of its commit: `Audit::go_on_at` drops them.
pub(super) fn are_current<L: LlmClient + Send + Sync + 'static>(ctx: &DaemonContext<L>, audit: &Audit) -> bool {
    commands(ctx).eq(audit.checks.iter().map(|check| (check.kind, check.command.as_str())))
}

/// Write new results into `audit`. A check that was red on the same commit and is green
/// now makes the audit a degraded one, and so does one that is not configured any more. The
/// config belongs to the user, so that does not block.
pub(super) fn replace(audit: &mut Audit, checks: Vec<AuditCheck>) {
    let before = std::mem::replace(&mut audit.checks, checks);
    for red in before.iter().filter(|check| check.is_red()) {
        let again = audit
            .checks
            .iter()
            .find(|c| (c.kind, &c.command) == (red.kind, &red.command));
        let since = match again {
            Some(again) if again.is_red() => continue,
            Some(_) => "it passed when it ran again on the same commit",
            None => "it is not configured any more, so it did not run again on the same commit",
        };
        audit.degraded.push(format!(
            "the configured check `{}` ended with exit {}, and {since}",
            red.command, red.exit_code
        ));
    }
    audit.earlier_checks.extend(before);
}

/// Run all of them on `audit.head_commit`. The error is why one of them could not run.
pub(super) async fn run<L>(ctx: &Arc<DaemonContext<L>>, audit: &Audit) -> Result<Vec<AuditCheck>, String>
where
    L: LlmClient + Send + Sync + 'static,
{
    let runner = ProductionCheckRunner::new(ctx.router.clone(), None);
    let mut checks = Vec::new();
    for (kind, command) in commands(ctx) {
        // A command can change the code that the next one is about.
        let checkout = checkout_for_audit(&ctx.target, audit).await;
        let checkout = checkout.map_err(|e| format!("the checkout of commit {} for it: {e}", audit.head_commit))?;
        let mut ran = Err(String::new());
        for number in 1..=TRIES {
            ran = if kind == CheckKind::Review {
                let only = [command.to_string()];
                let running = runner.run(checkout.path(), &only);
                let outcomes = CallContext::scope(ctx.auditor_call(&audit.plan_id), running).await;
                match outcomes.into_iter().next() {
                    Some(outcome) => match outcome.environment_error {
                        None => Ok((outcome.exit_code, outcome.combined_output)),
                        Some(why) => Err(format!("{why}\n{}", outcome.combined_output)),
                    },
                    None => Err("it was not run".to_string()),
                }
            } else {
                let begun = Instant::now();
                let limit = ctx.integrator_config.validation_timeout;
                let validated = integrator::validate(command, limit, checkout.path()).await;
                let ran = match validated.exit_code {
                    Some(code) if !NOT_RUNNABLE.contains(&code) => Ok((code, validated.output)),
                    _ => Err(validated.output),
                };
                // The other checks write this line themselves.
                let traced = CheckOutcome {
                    command: command.to_string(),
                    exit_code: validated.exit_code.unwrap_or(-1),
                    combined_output: ran.as_ref().map_or_else(String::clone, |(_, output)| output.clone()),
                    persisted_output_path: None,
                    duration_ms: begun.elapsed().as_millis() as u64,
                    environment_error: ran.as_ref().err().cloned(),
                    overruled: None,
                };
                let record = async { record_check(&traced) };
                CallContext::scope(ctx.auditor_call(&audit.plan_id), record).await;
                ran
            };
            match &ran {
                Ok(_) => break,
                Err(why) => warn!(%command, number, %why, "audit: a configured check could not run"),
            }
        }
        let (exit_code, output) =
            ran.map_err(|why| format!("`{command}`: {}", cut(why.trim_end(), OUTPUT_CHARS, "")))?;
        info!(audit_id = %audit.id, %command, exit_code, "audit: a configured check ran on the merged branch");
        checks.push(AuditCheck {
            command: command.to_string(),
            kind,
            exit_code,
            output: cut(&output, OUTPUT_CHARS, ""),
        });
    }
    Ok(checks)
}

#[cfg(test)]
mod tests;
