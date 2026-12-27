//! The proofs of an audit as checks of the Work that repairs what it found. They run
//! on the commit of the Bundle, built as the audit builds it, beside the configured
//! checks. So a repair that repairs nothing is a red check and no opinion.

use std::future::Future;
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::sync::Arc;
use std::time::Instant;

use domain::{AuditId, ProofRuns, ProofVerdict};
use tracing::{info, instrument};

use super::{Checkouts, ProofConfig, Version};
use crate::check::{CheckOutcome, CheckRunner, record};

/// The exit code of a proof that could not run, because the code does not build.
const DID_NOT_RUN: i32 = 1;

/// The exit code of a proof that nobody asked for any more. It is no result.
const NOT_ASKED_FOR: i32 = -1;

/// One proof, for the Work that has to make it hold.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FixProof {
    /// Names it for the reviewer and in the records.
    pub name: String,
    pub start_command: String,
    pub script: String,
    /// Why the operator overruled the finding meanwhile. Then the proof does not run, and
    /// nothing says that it holds.
    pub overruled: Option<String>,
}

/// The configured checks, and the proofs behind them.
pub struct WithProofs {
    pub configured: Arc<dyn CheckRunner>,
    pub target: PathBuf,
    /// The commit of the Bundle.
    pub commit: String,
    pub audit: AuditId,
    pub config: ProofConfig,
    pub proofs: Vec<FixProof>,
}

impl CheckRunner for WithProofs {
    fn run<'a>(
        &'a self,
        checkout_path: &'a Path,
        commands: &'a [String],
    ) -> Pin<Box<dyn Future<Output = Vec<CheckOutcome>> + Send + 'a>> {
        Box::pin(async move {
            let mut outcomes = self.configured.run(checkout_path, commands).await;
            // The review ends there, and a build can take long.
            if outcomes.iter().all(|o| o.environment_error.is_none()) {
                outcomes.extend(self.prove().await);
            }
            outcomes
        })
    }

    /// Without the proofs: a break is about a test, and each run would build the code
    /// again.
    fn run_untraced<'a>(
        &'a self,
        checkout_path: &'a Path,
        commands: &'a [String],
    ) -> Pin<Box<dyn Future<Output = Vec<CheckOutcome>> + Send + 'a>> {
        self.configured.run_untraced(checkout_path, commands)
    }
}

impl WithProofs {
    #[instrument(name = "proof.checks", level = "info", skip_all, fields(audit_id = %self.audit, commit = %self.commit, proofs = self.proofs.len()))]
    async fn prove(&self) -> Vec<CheckOutcome> {
        if self.proofs.iter().all(|p| p.overruled.is_some()) {
            let outcomes: Vec<CheckOutcome> = self.proofs.iter().map(|p| outcome(p, None, 0)).collect();
            outcomes.iter().for_each(record);
            return outcomes;
        }
        let checkouts = Checkouts::of_head(&self.target, &self.audit, &self.commit, self.config.clone()).await;
        let checkouts = match checkouts {
            Ok(checkouts) => checkouts,
            Err(e) => {
                let mut failed = outcome(&self.proofs[0], None, 0);
                failed.environment_error = Some(e.to_string());
                return vec![failed];
            }
        };
        let mut outcomes = Vec::new();
        for proof in &self.proofs {
            let begun = Instant::now();
            let runs = match proof.overruled {
                Some(_) => None,
                None => Some(
                    checkouts
                        .prove_on(Version::New, &proof.start_command, &proof.script)
                        .await,
                ),
            };
            let outcome = outcome(proof, runs.as_ref(), begun.elapsed().as_millis() as u64);
            info!(name = %proof.name, exit_code = outcome.exit_code, "proof: checked for the review");
            record(&outcome);
            outcomes.push(outcome);
        }
        outcomes
    }
}

/// Green only when the proof holds, and never when it did not run. `runs` is `None` for one that did not have to run.
fn outcome(proof: &FixProof, runs: Option<&ProofRuns>, duration_ms: u64) -> CheckOutcome {
    let (exit_code, combined_output) = match (runs, &proof.overruled) {
        (Some(runs), _) => (exit_code(runs), output(runs)),
        (None, Some(why)) => (
            NOT_ASKED_FOR,
            format!(
                "This proof did not run, and does not have to hold: the operator has overruled its finding. Cite \
                 this check for the criterion that names it. The reason: {why}"
            ),
        ),
        (None, None) => (DID_NOT_RUN, String::new()),
    };
    CheckOutcome {
        command: proof.name.clone(),
        exit_code,
        combined_output,
        persisted_output_path: None,
        duration_ms,
        environment_error: None,
        overruled: runs.is_none().then(|| proof.overruled.clone()).flatten(),
    }
}

fn exit_code(runs: &ProofRuns) -> i32 {
    if runs.verdict() == ProofVerdict::Holds {
        return 0;
    }
    let failed = runs.runs.iter().map(|r| r.exit_code).find(|code| *code != 0);
    failed.unwrap_or(DID_NOT_RUN)
}

fn output(runs: &ProofRuns) -> String {
    let mut output = String::new();
    for (number, run) in (1..).zip(&runs.runs) {
        output.push_str(&format!(
            "run {number}: exit {}\n{}\n",
            run.exit_code,
            run.output.trim_end()
        ));
    }
    if let Some(why) = &runs.not_run {
        output.push_str(why);
    }
    output
}

#[cfg(test)]
mod tests;
