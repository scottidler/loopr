//! Whether a repair holds: the whole suite of the target passes on it, and every row of
//! the table is right. No model is asked.

use std::path::Path;
use std::time::Duration;

use serde::{Deserialize, Serialize};
use tools::jail::{Jail, JailRun, Packages, ReviewedCheckout};

use crate::repo::git;

use super::case::{Folder, copy};

/// A suite can have a test that depends on the time.
const SUITE_RUNS: usize = 3;

/// A row prints it as soon as the code under test has answered. Before that, only the
/// setup of the row can have failed.
const ANSWER: &str = "ANSWER ";

/// `SUITE` is replaced. All red tests, and then the end of the output.
const RUN_SUITE: &str = r"
( SUITE ) > /tmp/suite 2>&1
code=$?
grep -E '^test .* \.\.\. FAILED$' /tmp/suite
echo ---
tail -c 6000 /tmp/suite
exit $code
";

pub struct Row {
    pub name: String,
    pub command: String,
}

pub struct Grader {
    pub suite: String,
    pub suite_limit: Duration,
    /// Path and content of a file that the rows need. The repair is graded without it first.
    pub file: (String, String),
    /// Path and text to put at its end, when the rows need that.
    pub appended: Option<(String, String)>,
    pub rows: Vec<Row>,
    pub row_limit: Duration,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum Verdict {
    Right,
    Wrong,
    /// It did not get as far as an answer.
    Unclear,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GradedRow {
    pub name: String,
    pub verdict: Verdict,
    pub answer: Option<String>,
    pub output: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SuiteRun {
    pub passed: bool,
    pub red: Vec<String>,
    pub timed_out: bool,
    pub output: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Grade {
    pub suite: Vec<SuiteRun>,
    pub rows: Vec<GradedRow>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Outcome {
    Holds,
    DoesNotHold(String),
    /// It cannot be told. This is no repair that failed.
    Unclear(String),
}

impl Grade {
    pub fn outcome(&self) -> Outcome {
        let mut wrong: Vec<String> = Vec::new();
        if let Some(last) = self.suite.last().filter(|run| !run.passed) {
            wrong.push(match last.timed_out {
                true => "the suite did not end".to_string(),
                false => format!("the suite is red {} times: {:?}", self.suite.len(), last.red),
            });
        }
        let of = |verdict: Verdict| self.rows.iter().filter(move |row| row.verdict == verdict);
        wrong.extend(of(Verdict::Wrong).map(|row| format!("{} is wrong", row.name)));
        let unclear: Vec<&str> = of(Verdict::Unclear).map(|row| row.name.as_str()).collect();
        match (wrong.is_empty(), unclear.is_empty()) {
            (false, _) => Outcome::DoesNotHold(wrong.join("; ")),
            (true, false) => Outcome::Unclear(format!("no answer from {}", unclear.join(", "))),
            (true, true) => Outcome::Holds,
        }
    }
}

fn verdict_of(run: &JailRun) -> Verdict {
    match (run.output.contains(ANSWER), run.exit_code) {
        (true, 0) => Verdict::Right,
        (true, _) if !run.timed_out => Verdict::Wrong,
        _ => Verdict::Unclear,
    }
}

impl Grader {
    /// `commit` of `source` with `diff` on it, built in a jail without a network.
    pub async fn grade(&self, source: &Path, commit: &str, diff: Option<&Path>) -> Grade {
        let folder = Folder::new();
        let (checkout, changes) = (folder.path().join("checkout"), folder.path().join("changes"));
        copy(source, commit, &checkout);
        if let Some(diff) = diff.filter(|diff| std::fs::metadata(diff).unwrap().len() > 0) {
            git(&checkout, &["apply", "--binary", diff.to_str().unwrap()]);
        }
        let packages = Packages::new(folder.path().join("packages")).unwrap();
        packages.lend_repositories(&checkout).unwrap();
        let reviewed = ReviewedCheckout {
            checkout: &checkout,
            changes: &changes,
        };
        let jail = Jail::to_review(reviewed, None, &folder.path().join("scratch"), &packages).unwrap();

        let mut suite = Vec::new();
        for _ in 0..SUITE_RUNS {
            let script = RUN_SUITE.replace("SUITE", &self.suite);
            let run = jail.run(&script, &[], self.suite_limit).await.unwrap();
            let names = run.output.split("---").next().unwrap_or_default().lines();
            let red = names.filter_map(|line| line.strip_prefix("test ")?.strip_suffix(" ... FAILED"));
            suite.push(SuiteRun {
                passed: run.exit_code == 0 && !run.timed_out,
                red: red.map(str::to_string).collect(),
                timed_out: run.timed_out,
                output: run.output,
            });
            // Without a red test it was not built, and that does not depend on the time.
            if suite
                .last()
                .is_some_and(|run| run.passed || run.red.is_empty() || run.timed_out)
            {
                break;
            }
        }

        // The jail that ran before does not use the folder any more.
        let (path, content) = &self.file;
        let path = checkout.join(path);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, content).unwrap();
        if let Some((path, text)) = &self.appended {
            // Without this file the rows are not built, so they stay without an answer.
            let before = std::fs::read_to_string(checkout.join(path)).unwrap_or_default();
            std::fs::write(checkout.join(path), before + text).unwrap();
        }
        let mut rows = Vec::new();
        for row in &self.rows {
            let run = jail.run(&row.command, &[], self.row_limit).await.unwrap();
            let answer = run.output.lines().find_map(|line| line.split_once(ANSWER));
            rows.push(GradedRow {
                name: row.name.clone(),
                verdict: verdict_of(&run),
                answer: answer.map(|(_, answer)| answer.to_string()),
                output: run.output,
            });
        }
        Grade { suite, rows }
    }
}
