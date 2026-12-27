//! Operator step 7b of `docs/plan/2026-12-26-plan-to-trusted-branch.md`, in two halves:
//! what the Director answers to a request for files, and whether an Implementer asks for
//! the file that its phase lacks. `tests/live_file_requests.rs` is the only user. It is
//! not in `tests/`, because the check that a test can fail breaks no file there.

#[path = "requests/answers.rs"]
pub mod answers;
#[path = "requests/attempts.rs"]
pub mod attempts;
#[path = "requests/cases.rs"]
pub mod cases;
#[path = "requests/recorder.rs"]
pub mod recorder;
#[path = "requests/saved.rs"]
pub mod saved;
#[path = "requests/target.rs"]
pub mod target;

/// How often a case is tried, and how often one of them has to go right.
pub const TRIES: u32 = 5;
pub const ENOUGH: usize = 4;

/// What one half comes to.
#[derive(Debug, PartialEq, Eq)]
pub enum Outcome {
    Pass,
    /// No try that is left could change it.
    Fail(Vec<String>),
    /// Tries that have no result, and texts that a person has to read first.
    Inconclusive(Vec<String>),
}

impl Outcome {
    /// Only without any fault and with nothing open is it a pass.
    pub fn of(failed: Vec<String>, open: Vec<String>) -> Self {
        match (failed.is_empty(), open.is_empty()) {
            (false, _) => Self::Fail(failed),
            (true, false) => Self::Inconclusive(open),
            (true, true) => Self::Pass,
        }
    }

    pub fn in_words(&self) -> String {
        let list = |lines: &[String]| lines.iter().map(|line| format!("\n- {line}")).collect::<String>();
        match self {
            Self::Pass => "PASS".to_string(),
            Self::Fail(why) => format!("FAIL{}", list(why)),
            Self::Inconclusive(open) => format!("INCONCLUSIVE, no pass{}", list(open)),
        }
    }
}

/// Why a try says nothing about the models. It is made again.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum NotRun {
    /// The cost cap refused a call.
    Cut(String),
    /// A call failed that the API did not bill.
    Outage(String),
    /// The test itself or this machine: git, the store, the jail.
    Broken(String),
}

impl NotRun {
    pub fn why(&self) -> String {
        match self {
            Self::Cut(why) => format!("not run, the cap: {why}"),
            Self::Outage(why) => format!("not run, an outage: {why}"),
            Self::Broken(why) => format!("not run, the test broke: {why}"),
        }
    }
}
