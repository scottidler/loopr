//! What is left of an integration that did not finish: whether the merge landed
//! on the Plan's branch, what the validation said of it, and how to finish it.

use std::path::Path;
use std::time::Duration;

use domain::{Bundle, CheckRun, Plan, Role, Tick, own_plan_branch};
use store::{BundleUpdateSink, CheckRunSink};
use tracing::{info, instrument};

use crate::validation::NO_EXIT_CODE;
use crate::{IntegrationError, IntegratorConfig, IntegratorDeps, TickSink, WorkLookup, commit, git};

/// The branch that the Works of `plan` start from and are merged into. A Plan
/// from before `Plan.branch` has its own branch, or without an integration
/// branch the one that is checked out now.
pub async fn branch_of(plan: &Plan, target: &Path, config: &IntegratorConfig) -> Result<String, IntegrationError> {
    match &plan.branch {
        Some(branch) => Ok(branch.clone()),
        None if config.integration_branch => Ok(own_plan_branch(&plan.id)),
        None => git::current_branch(target, config.git_timeout).await,
    }
}

/// Whether the merge of a Bundle is on the Plan's branch.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Landed {
    No,
    At { merge_commit: String },
}

/// Ask git whether `bundle` was merged into `branch`. An error means that it
/// cannot be told. Call it under the git lock.
#[instrument(name = "integrator.find_landed", level = "debug", skip_all, fields(bundle_id = %bundle.id, branch))]
pub async fn find_landed(
    bundle: &Bundle,
    branch: &str,
    target: &Path,
    config: &IntegratorConfig,
) -> Result<Landed, IntegrationError> {
    // Without a commit there was nothing to merge.
    let Some(head) = bundle.head_commit.as_deref() else {
        return Ok(Landed::No);
    };
    Ok(match merge_of(target, head, branch, config.git_timeout).await? {
        Some(merge_commit) => Landed::At { merge_commit },
        None => Landed::No,
    })
}

/// The commit on `ref_name` that merged `head`. `is_ancestor` alone takes a head
/// that is the base, or that came in with another Bundle, for merged.
pub(crate) async fn merge_of(
    target: &Path,
    head: &str,
    ref_name: &str,
    git_timeout: Duration,
) -> Result<Option<String>, IntegrationError> {
    if !git::is_ancestor(target, head, ref_name, git_timeout).await? {
        return Ok(None);
    }
    git::find_adopting_merge(target, head, ref_name, git_timeout).await
}

/// What the stored runs say about a merge that landed. No run is made here.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Validation {
    /// Every configured command passed, or none is configured.
    Green,
    Red {
        command: String,
    },
    /// The newest run of this command did not finish, or there is none.
    Unknown {
        command: String,
    },
}

/// Read the validation of a Bundle from its `check_runs`. The newest run of a
/// command counts, also when it did not finish. A merge that failed its validation is rolled back, so a green
/// run is never about an earlier merge.
pub fn validation_of(check_runs: &[CheckRun], commands: &[String]) -> Validation {
    for command in commands {
        let newest = check_runs
            .iter()
            .filter(|r| r.executor == Role::Integrator && r.command == *command)
            .max_by_key(|r| r.created_at);
        match newest {
            Some(run) if run.passed() => {}
            Some(run) if run.exit_code == NO_EXIT_CODE => {
                return Validation::Unknown {
                    command: command.clone(),
                };
            }
            Some(_) => {
                return Validation::Red {
                    command: command.clone(),
                };
            }
            None => {
                return Validation::Unknown {
                    command: command.clone(),
                };
            }
        }
    }
    Validation::Green
}

/// "exited 2", or that a validation run has no exit code.
pub fn how_it_ended(run: &CheckRun) -> String {
    match run.exit_code {
        NO_EXIT_CODE => "did not finish".to_string(),
        code => format!("exited {code}"),
    }
}

/// Finish the integration of a Bundle that landed and is green: write its Tick
/// and set it to `Merged`. Call it under the git lock.
#[instrument(name = "integrator.adopt", level = "info", skip_all, fields(bundle_id = %bundle.id, merge_commit), err)]
pub async fn adopt<U, W, T>(
    bundle: &Bundle,
    plan: &Plan,
    branch: String,
    merge_commit: String,
    deps: &IntegratorDeps<U, W, T>,
) -> Result<Tick, IntegrationError>
where
    U: BundleUpdateSink + CheckRunSink,
    W: WorkLookup,
    T: TickSink,
{
    info!("integrator: adopting a merge that landed");
    let merges = vec![(bundle.id.clone(), merge_commit.clone())];
    commit(plan, std::slice::from_ref(bundle), merges, branch, merge_commit, deps).await
}

#[cfg(test)]
mod tests;
