//! The breaks that one reviewer and one author named for the first Work of the
//! fourth `whitespace` run, on its recorded code: do they get the outcomes of
//! the measurement in `docs/plan/2026-12-26-plan-to-trusted-branch.md`?
//!
//! `fixtures/reviewer-breaks/` holds two of the ten replies. `measured` and
//! `others-failed` are the measurement's. `exit-code` and `output` are from
//! `cargo test --lib --bins --tests --no-fail-fast` with that break applied by
//! `Breaks` in a checkout of the recorded commit `da11bdb`, uncut. The runner
//! here answers with them, and only when the break is really in the file. The
//! code is that of `fixtures/reviewer-plan-text/recorded/`.

#![allow(clippy::unwrap_used)]

use std::future::Future;
use std::path::Path;
use std::pin::Pin;
use std::process::Command;
use std::time::Duration;

use agents::breaks::{Break, Breaks, Limits, Outcome, Unclear, new_tests};
use agents::{CheckOutcome, CheckRunner};
use serde::Deserialize;
use tempfile::TempDir;

const COMMAND: &str = "cargo test --lib --bins --tests --no-fail-fast";
const REVIEWER: &str = include_str!("fixtures/reviewer-breaks/reviewer-3.json");
const AUTHOR: &str = include_str!("fixtures/reviewer-breaks/author-4.json");

macro_rules! code {
    ($path:literal) => {
        (
            $path,
            include_str!(concat!("fixtures/reviewer-plan-text/recorded/", $path, ".txt")),
        )
    };
}

const CODE: [(&str, &str); 6] = [
    code!("Cargo.lock"),
    code!("Cargo.toml"),
    code!("src/cli.rs"),
    code!("src/config.rs"),
    code!("src/lib.rs"),
    code!("src/walker.rs"),
];

macro_rules! base {
    ($path:literal) => {
        (
            $path,
            include_str!(concat!("fixtures/reviewer-plan-text/base/", $path, ".txt")),
        )
    };
}

/// The code before the Work.
const BASE: [(&str, &str); 6] = [
    base!("Cargo.lock"),
    base!("Cargo.toml"),
    base!("src/cli.rs"),
    base!("src/config.rs"),
    base!("src/lib.rs"),
    base!("src/walker.rs"),
];

#[derive(Deserialize)]
#[serde(rename_all = "kebab-case")]
struct Recorded {
    test: String,
    file: String,
    old: String,
    new: String,
    /// `red` when the named test failed, `GREEN` when it passed, `build`.
    measured: String,
    others_failed: usize,
    /// `None` when the break was refused.
    exit_code: Option<i32>,
    output: Option<String>,
}

fn code_of(file: &str) -> &'static str {
    CODE.iter().find(|(path, _)| *path == file).unwrap().1
}

/// Answers with the recorded run of the break that is in the checkout.
struct Replay(Vec<Recorded>);

impl CheckRunner for Replay {
    fn run<'a>(
        &'a self,
        checkout: &'a Path,
        commands: &'a [String],
    ) -> Pin<Box<dyn Future<Output = Vec<CheckOutcome>> + Send + 'a>> {
        let applied = |r: &&Recorded| {
            CODE.iter().all(|(path, code)| {
                let expected = if *path == r.file {
                    code.replacen(&r.old, &r.new, 1)
                } else {
                    code.to_string()
                };
                std::fs::read_to_string(checkout.join(path)).unwrap() == expected
            })
        };
        let recorded = self.0.iter().find(applied).expect("a recorded break is applied");
        let outcome = CheckOutcome {
            command: commands[0].clone(),
            exit_code: recorded.exit_code.unwrap(),
            combined_output: recorded.output.clone().unwrap(),
            persisted_output_path: None,
            duration_ms: 1,
            environment_error: None,
        };
        Box::pin(async move { vec![outcome] })
    }
}

fn git(dir: &Path, args: &[&str]) -> String {
    let out = Command::new("git").arg("-C").arg(dir).args(args).output().unwrap();
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    String::from_utf8_lossy(&out.stdout).trim().to_string()
}

/// Commit `files` in `dir`, on top of what is there.
fn commit(dir: &Path, files: [(&str, &str); 6]) -> String {
    std::fs::create_dir_all(dir.join("src")).unwrap();
    for (path, code) in files {
        std::fs::write(dir.join(path), code).unwrap();
    }
    git(dir, &["init", "-q"]);
    git(dir, &["add", "-A"]);
    let name = ["-c", "user.name=t", "-c", "user.email=t@example.com"];
    git(
        dir,
        &[
            &name[..],
            &["-c", "commit.gpgsign=false", "commit", "-q", "-m", "recorded"],
        ]
        .concat(),
    );
    git(dir, &["rev-parse", "HEAD"])
}

/// The test, what was measured, and the outcome now.
async fn replay(fixture: &str) -> Vec<(String, String, Outcome)> {
    let repo = TempDir::new().unwrap();
    let dir = repo.path();
    let head = commit(dir, CODE);

    let runner = Replay(serde_json::from_str(fixture).unwrap());
    let commands = [COMMAND.to_string()];
    let limits = Limits {
        max: 40,
        timeout: Duration::from_secs(60),
    };
    let mut breaks = Breaks::begin(dir, &head, &runner, &commands, limits).await.unwrap();
    let mut outcomes = Vec::new();
    for r in &runner.0 {
        let brk = Break {
            test: r.test.clone(),
            file: r.file.clone(),
            old: r.old.clone(),
            new: r.new.clone(),
        };
        let trial = breaks.run(&brk).await.unwrap();
        assert_eq!(std::fs::read_to_string(dir.join(&r.file)).unwrap(), code_of(&r.file));
        let measured = match r.others_failed {
            0 => r.measured.clone(),
            n => format!("{}+{n}", r.measured),
        };
        outcomes.push((r.test.clone(), measured, trial.outcome));
    }
    outcomes
}

fn summary(outcomes: &[(String, String, Outcome)]) -> Vec<(&str, &str, &str)> {
    outcomes
        .iter()
        .map(|(test, measured, outcome)| {
            let outcome = match outcome {
                Outcome::Caught => "caught",
                Outcome::Weak => "weak",
                Outcome::Unclear(Unclear::NotNamed) => "not named",
                Outcome::Unclear(Unclear::Refused(why)) => why,
                Outcome::Unclear(_) => "no answer",
            };
            (test.as_str(), measured.as_str(), outcome)
        })
        .collect()
}

/// Loopr's own list has the tests that both roles named, and no other.
#[tokio::test]
async fn the_new_tests_of_the_recorded_work_are_the_measured_ones() {
    let repo = TempDir::new().unwrap();
    let base = commit(repo.path(), BASE);
    let head = commit(repo.path(), CODE);
    let found = new_tests(repo.path(), &base, &head).await.unwrap();
    assert!(found.unlisted.is_empty());
    let mut found: Vec<_> = found.tests.iter().map(|test| test.label()).collect();
    found.sort();
    let recorded: Vec<Recorded> = serde_json::from_str(REVIEWER).unwrap();
    let mut measured: Vec<_> = recorded
        .iter()
        .map(|r| format!("src/walker.rs: tests::{}", r.test))
        .collect();
    measured.sort();
    assert_eq!(found, measured);
}

#[tokio::test]
async fn the_breaks_of_a_reviewer_get_the_measured_outcomes() {
    assert_eq!(
        summary(&replay(REVIEWER).await),
        [
            ("tracked_dotfile_still_found", "red+1", "caught"),
            ("subdir_root_honors_repo_gitignore", "red", "caught"),
            ("non_git_dir_scans_everything", "GREEN", "weak"),
            ("gitignored_dir_is_skipped", "red+2", "caught"),
            ("excluded_root_yields_nothing", "GREEN", "weak"),
            ("no_gitignore_scans_ignored_dir", "red", "caught"),
            ("dash_root_is_a_path_not_stdin", "build", "not named"),
            ("tracked_ignored_file_is_still_found", "red+1", "caught"),
            ("malformed_child_gitignore_counts_an_error", "red", "caught"),
        ]
    );
}

/// One differs from the measurement, on purpose: its edit changes comments
/// only, so green checks say nothing about the test.
#[tokio::test]
async fn the_breaks_of_an_author_get_the_measured_outcomes() {
    let comments_only = "the edit changes no code, only comments or white space";
    assert_eq!(
        summary(&replay(AUTHOR).await),
        [
            ("non_git_dir_scans_everything", "GREEN", comments_only),
            ("gitignored_dir_is_skipped", "red+2", "caught"),
            ("excluded_root_yields_nothing", "GREEN", "weak"),
            ("no_gitignore_scans_ignored_dir", "red", "caught"),
            ("dash_root_is_a_path_not_stdin", "GREEN", "weak"),
            ("tracked_ignored_file_is_still_found", "red+1", "caught"),
            ("malformed_child_gitignore_counts_an_error", "GREEN+1", "not named"),
            ("tracked_dotfile_still_found", "red+1", "caught"),
            ("subdir_root_honors_repo_gitignore", "red", "caught"),
        ]
    );
}
