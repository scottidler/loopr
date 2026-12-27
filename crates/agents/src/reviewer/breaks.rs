//! Can a test fail? One edit that removes the behaviour a test is about is
//! applied to the Bundle's checkout, the configured checks run, and the file
//! gets its bytes back.
//!
//! The checkout is the one where the checks just passed, not a copy: a copied
//! Python environment with an editable install still tests the original.
//!
//! The parts, in the order in which a review needs them:
//!
//! - `added.rs` lists the tests that a Bundle adds.
//! - `shown.rs` reads the source files for a Bundle that changes no code.
//! - `round.rs` runs the breaks of the Work's last review again, and holds what
//!   is still to be asked.
//! - `ask.rs` asks the reviewer for the breaks, runs them here, and asks once
//!   more for what has no answer.
//! - `rules.rs` does the same for the goals and non-goals of the Work.
//! - `baseline.rs` brings the checkout to the commit of the Bundle, before the
//!   checks.
//! - `edit.rs` decides whether an edit may be applied, `source.rs` reads the
//!   source for it.
//! - `applied.rs` writes the edit and undoes it, also after a kill.
//! - `naming.rs` finds a failed test in the output of a check.
//! - `paths.rs` tells tests, manifests and code apart by their path.
//! - `trace.rs` writes the `break` line of a run.

use std::collections::{BTreeMap, BTreeSet};
use std::ffi::OsStr;
use std::fmt;
use std::io;
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::time::Duration;

use tokio::time::Instant;
use tracing::{debug, info, instrument, warn};

use crate::changes::git::{git, output};
use crate::check::{CheckOutcome, CheckRunner};
use crate::evidence::{OnDisk, on_disk};
use crate::scope;

use applied::Applied;

mod added;
mod applied;
mod ask;
mod baseline;
mod edit;
mod naming;
mod paths;
mod round;
mod rules;
mod shown;
mod source;
mod trace;

pub use added::{NewTest, NewTests, gone_tests, new_tests};
pub use applied::restore_leftover;
pub use ask::{AskError, Asker, break_tests};
pub use baseline::put_back;
pub use paths::{is_test_file, test_scope};
pub use round::{Earlier, Round, Ruling};
pub use shown::{Sources, sources};

/// An edit that should make one test fail.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Break {
    /// As the reviewer named it: a bare name, or with its module, file or suite.
    pub test: String,
    /// Relative to the repo.
    pub file: String,
    pub old: String,
    pub new: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Outcome {
    /// A check failed and named the test.
    Caught,
    /// Every check passed with the behaviour removed. The one outcome that
    /// blocks, so it reads exit codes and nothing else.
    Weak,
    Unclear(Unclear),
}

/// Why a break says nothing about its test. `Display` is written for the
/// reviewer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Unclear {
    /// Not applied. The text says what is wrong with the edit.
    Refused(String),
    /// A check failed, but not visibly in the named test: only other tests
    /// failed, or nothing compiled.
    NotNamed,
    /// A check could not run, or was stopped at the time limit of its lane.
    NoVerdict { command: String, detail: String },
    /// A check rewrote or removed the edit, so what passed is not the broken code.
    Undone { file: String },
    /// The time for all breaks of a review was used up, before or during this
    /// one.
    OutOfTime,
    /// More breaks than one review may run.
    TooMany,
    /// An edit for a goal or non-goal left the checkout in a state that no later
    /// run can count on.
    Spoiled(String),
}

impl Unclear {
    /// Whether a better break could have given an answer. A limit is not the
    /// fault of the break.
    pub fn is_about_the_break(&self) -> bool {
        !matches!(self, Self::OutOfTime | Self::TooMany | Self::Spoiled(_))
    }
}

impl fmt::Display for Unclear {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Refused(why) => write!(f, "the edit was not applied: {why}"),
            Self::NotNamed => f.write_str("a check failed, but its output does not show the named test as failed"),
            Self::NoVerdict { command, detail } => write!(f, "`{command}` gave no verdict: {detail}"),
            Self::Undone { file } => write!(
                f,
                "a check rewrote or removed the edit in `{file}` before the last check had ended"
            ),
            Self::OutOfTime => f.write_str("the time limit for the breaks of one review was reached"),
            Self::TooMany => f.write_str("the limit on breaks of one review was reached"),
            Self::Spoiled(why) => write!(f, "after an edit for a goal or non-goal, {why}"),
        }
    }
}

/// What came of one break.
#[derive(Debug, Clone)]
pub struct Trial {
    pub outcome: Outcome,
    /// Empty when nothing ran, or when the run was stopped by the time limit.
    pub checks: Vec<CheckOutcome>,
}

impl Trial {
    fn unclear(why: Unclear) -> Self {
        Self {
            outcome: Outcome::Unclear(why),
            checks: Vec::new(),
        }
    }
}

/// For all breaks of one review together.
#[derive(Debug, Clone, Copy)]
pub struct Limits {
    /// Only breaks that run count, not refused ones.
    pub max: usize,
    /// Only the runs count, not the model's time between them.
    pub timeout: Duration,
}

/// The checkout can no longer be trusted: no break of this review counts, and
/// the Work is blocked, as for a check that could not run.
#[derive(Debug, thiserror::Error)]
pub enum BreaksError {
    #[error("the checkout is at {found}, and the Bundle is {expected}")]
    WrongHead { expected: String, found: String },
    #[error("running the checks changed tracked files: {}", .0.join(", "))]
    FilesChanged(Vec<String>),
    #[error("{file} still has the edit of a break: {source}")]
    NotRestored { file: String, source: io::Error },
    /// The checks ran on the leftover of a killed review.
    #[error("{0} is left of an earlier review: restore_leftover has to run before the checks")]
    Leftover(PathBuf),
    #[error("{store} is no leftover that can be restored: {why}")]
    BadLeftover { store: PathBuf, why: String },
    #[error("io error: {0}")]
    Io(#[from] io::Error),
}

impl BreaksError {
    /// What did not work, without what differs from review to review: two that
    /// are equal are the same failure.
    pub(super) fn check(&self) -> String {
        match self {
            Self::WrongHead { .. } => "the breaks: the checkout is at another commit".to_string(),
            Self::FilesChanged(files) => format!("the breaks: the checks change {}", files.join(", ")),
            Self::NotRestored { file, .. } => format!("the breaks: {file} cannot be restored"),
            Self::Leftover(_) | Self::BadLeftover { .. } => "the breaks: a leftover is in the way".to_string(),
            Self::Io(_) => "the breaks: the files of the checkout".to_string(),
        }
    }
}

/// Runs the breaks of one review, one at a time.
pub struct Breaks<'a> {
    checkout: &'a Path,
    commit: String,
    runner: &'a dyn CheckRunner,
    commands: &'a [String],
    /// Where the original bytes wait while a break is in place.
    store: PathBuf,
    tracked: Tracked,
    left: usize,
    time_left: Duration,
    slowest: Duration,
    /// Why nothing can run any more.
    spoiled: Option<String>,
}

type Tracked = BTreeMap<PathBuf, Option<OnDisk>>;

impl<'a> Breaks<'a> {
    /// Call it right after `commands` passed in `checkout`, which `put_back` had
    /// brought to `commit` before: that run is the baseline. What the commands
    /// themselves changed belongs to it, such as a lock file, because they do the
    /// same in every run.
    #[instrument(level = "debug", skip_all, fields(checkout = %checkout.display(), commit), err)]
    pub async fn begin(
        checkout: &'a Path,
        commit: &str,
        runner: &'a dyn CheckRunner,
        commands: &'a [String],
        limits: Limits,
    ) -> Result<Self, BreaksError> {
        let store = applied::store(checkout).await?;
        if store.exists() {
            return Err(BreaksError::Leftover(store));
        }
        same_head(checkout, commit).await?;
        Ok(Self {
            checkout,
            commit: commit.to_string(),
            runner,
            commands,
            store,
            tracked: tracked(checkout).await?,
            left: limits.max,
            time_left: limits.timeout,
            slowest: Duration::ZERO,
            spoiled: None,
        })
    }

    /// Whether the limits allow `others` more breaks after the next one, when
    /// each is as slow as the slowest so far.
    fn has_room_beside(&self, others: usize) -> bool {
        let runs = u32::try_from(others.saturating_add(1)).unwrap_or(u32::MAX);
        self.left > others && self.time_left > self.slowest.saturating_mul(runs)
    }

    /// Whether the Bundle has a test that `named` can mean.
    async fn has_test(&self, named: &str) -> io::Result<bool> {
        added::has_test(self.checkout, &self.commit, named).await
    }

    /// `run` for an edit that must never block, so that an error stops the later
    /// breaks and not the review.
    async fn run_advisory(&mut self, brk: &Break) -> Trial {
        match self.run(brk).await {
            Ok(trial) => trial,
            Err(e) => {
                warn!(error = %e, "breaks: an edit for a goal or non-goal spoiled the checkout");
                let why = e.to_string();
                self.spoiled = Some(why.clone());
                Trial::unclear(Unclear::Spoiled(why))
            }
        }
    }

    /// Apply `brk`, run the checks, put the file back. Dropping the future
    /// puts it back too, after the checks were killed.
    #[instrument(level = "debug", skip_all, fields(test = %brk.test, file = %brk.file), err)]
    pub async fn run(&mut self, brk: &Break) -> Result<Trial, BreaksError> {
        if let Some(why) = &self.spoiled {
            return Ok(Trial::unclear(Unclear::Spoiled(why.clone())));
        }
        let edit = match edit::check(self.checkout, &self.commit, brk).await? {
            Ok(edit) => edit,
            Err(why) => return Ok(Trial::unclear(Unclear::Refused(why))),
        };
        if self.left == 0 {
            return Ok(Trial::unclear(Unclear::TooMany));
        }
        if self.time_left.is_zero() {
            return Ok(Trial::unclear(Unclear::OutOfTime));
        }
        self.left -= 1;

        let started = Instant::now();
        let applied = Applied::write(&self.store, &self.commit, &brk.file, edit)?;
        let run = self.runner.run_untraced(self.checkout, self.commands);
        let checks = tokio::time::timeout(self.time_left, run).await;
        let in_place = applied.is_in_place();
        let restored = applied.restore();
        let took = started.elapsed();
        self.time_left = self.time_left.saturating_sub(took);
        self.slowest = self.slowest.max(took);
        let mut trial = match checks {
            Ok(checks) => Trial {
                outcome: judge(&brk.test, &checks, self.commands.len()),
                checks,
            },
            Err(_) => Trial::unclear(Unclear::OutOfTime),
        };
        if trial.outcome == Outcome::Weak && !in_place {
            trial.outcome = Outcome::Unclear(Unclear::Undone { file: brk.file.clone() });
        }
        // Before anything that can stop the step, so that every run has its line.
        trace::record(brk, &trial, took);
        restored.map_err(|source| BreaksError::NotRestored {
            file: brk.file.clone(),
            source,
        })?;
        self.unchanged().await?;
        info!(outcome = ?trial.outcome, "reviewer: break done");
        Ok(trial)
    }

    /// After every break and not only the last one, so that no later break
    /// runs on what an earlier one changed.
    async fn unchanged(&self) -> Result<(), BreaksError> {
        same_head(self.checkout, &self.commit).await?;
        let now = tracked(self.checkout).await?;
        let paths: BTreeSet<&PathBuf> = self.tracked.keys().chain(now.keys()).collect();
        let changed: Vec<String> = paths
            .into_iter()
            .filter(|path| self.tracked.get(*path) != now.get(*path))
            .map(|path| path.to_string_lossy().into_owned())
            .collect();
        debug!(
            files = now.len(),
            changed = changed.len(),
            "breaks: tracked files compared"
        );
        if changed.is_empty() {
            Ok(())
        } else {
            Err(BreaksError::FilesChanged(changed))
        }
    }
}

fn judge(test: &str, checks: &[CheckOutcome], expected: usize) -> Outcome {
    if checks.iter().any(|c| c.is_red() && naming::shows_failure(c, test)) {
        return Outcome::Caught;
    }
    if let Some((command, detail)) = checks
        .iter()
        .find_map(|c| c.environment_error.as_ref().map(|e| (&c.command, e)))
    {
        return Outcome::Unclear(Unclear::NoVerdict {
            command: command.clone(),
            detail: detail.clone(),
        });
    }
    if checks.iter().any(CheckOutcome::is_red) {
        return Outcome::Unclear(Unclear::NotNamed);
    }
    // Zero green checks out of zero prove nothing.
    if checks.is_empty() || checks.len() != expected {
        return Outcome::Unclear(Unclear::NoVerdict {
            command: "the check runner".to_string(),
            detail: format!("{} of {expected} checks ran", checks.len()),
        });
    }
    Outcome::Weak
}

async fn same_head(checkout: &Path, commit: &str) -> Result<(), BreaksError> {
    let raw = output(git(checkout).args(["rev-parse", "--verify", "HEAD"]), Vec::new()).await?;
    let found = String::from_utf8_lossy(&raw).trim().to_string();
    if found == commit {
        return Ok(());
    }
    Err(BreaksError::WrongHead {
        expected: commit.to_string(),
        found,
    })
}

/// Every file in the index, as it is on disk. Untracked ones are not in it.
async fn tracked(checkout: &Path) -> io::Result<Tracked> {
    let raw = output(git(checkout).args(["ls-files", "-c", "-z"]), Vec::new()).await?;
    let root = checkout.to_path_buf();
    tokio::task::spawn_blocking(move || {
        raw.split(|b| *b == 0)
            .filter(|p| !p.is_empty() && !scope::is_harness_store(&String::from_utf8_lossy(p)))
            .map(|p| {
                let path = PathBuf::from(OsStr::from_bytes(p));
                let found = on_disk(&root.join(&path))?;
                Ok((path, found))
            })
            .collect()
    })
    .await
    .map_err(io::Error::other)?
}

#[cfg(test)]
mod tests;
