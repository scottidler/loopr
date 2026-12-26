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

use std::time::Duration;

use agents::breaks::{Break, Breaks, Limits, Outcome, Unclear, new_tests};
use serde::Deserialize;
use tempfile::TempDir;

use recorded::{BASE, CODE, Replay, recorded};
use repo::{commit, init};

#[path = "common/recorded.rs"]
mod recorded;
#[path = "common/repo.rs"]
mod repo;

const COMMAND: &str = "cargo test --lib --bins --tests --no-fail-fast";
const REVIEWER: &str = include_str!("fixtures/reviewer-breaks/reviewer-3.json");
const AUTHOR: &str = include_str!("fixtures/reviewer-breaks/author-4.json");

/// What the measurement said of the same break.
#[derive(Deserialize)]
#[serde(rename_all = "kebab-case")]
struct Measured {
    /// `red` when the named test failed, `GREEN` when it passed, `build`.
    measured: String,
    others_failed: usize,
}

fn code_of(file: &str) -> &'static str {
    CODE.iter().find(|(path, _)| *path == file).unwrap().1
}

/// The test, what was measured, and the outcome now.
async fn replay(fixture: &str) -> Vec<(String, String, Outcome)> {
    let repo = TempDir::new().unwrap();
    let dir = repo.path();
    init(dir);
    let head = commit(dir, &CODE, "recorded");

    let measured: Vec<Measured> = serde_json::from_str(fixture).unwrap();
    let runner = Replay {
        breaks: recorded(fixture),
        unbroken: Vec::new(),
    };
    let commands = [COMMAND.to_string()];
    let limits = Limits {
        max: 40,
        timeout: Duration::from_secs(60),
    };
    let mut breaks = Breaks::begin(dir, &head, &runner, &commands, limits).await.unwrap();
    let mut outcomes = Vec::new();
    for (r, m) in runner.breaks.iter().zip(&measured) {
        let brk = Break {
            test: r.test.clone(),
            file: r.file.clone(),
            old: r.old.clone(),
            new: r.new.clone(),
        };
        let trial = breaks.run(&brk).await.unwrap();
        assert_eq!(std::fs::read_to_string(dir.join(&r.file)).unwrap(), code_of(&r.file));
        let measured = match m.others_failed {
            0 => m.measured.clone(),
            n => format!("{}+{n}", m.measured),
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
    init(repo.path());
    let base = commit(repo.path(), &BASE, "base");
    let head = commit(repo.path(), &CODE, "recorded");
    let found = new_tests(repo.path(), &base, &head).await.unwrap();
    assert!(found.unlisted.is_empty());
    let mut found: Vec<_> = found.tests.iter().map(|test| test.label()).collect();
    found.sort();
    let mut measured: Vec<_> = recorded(REVIEWER)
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
