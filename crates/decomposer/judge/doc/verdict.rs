//! Operator step 7 of `docs/plan/2026-12-26-plan-to-trusted-branch.md`: "every split is
//! accepted, and every shared goal has the expected Works", in three tries of each of three
//! docs. A phase without a Work fails too, and so does a Work that lacks a non-goal of the
//! doc. Who reports on a non-goal is shown and fails nothing, because every phase keeps it. A file that a phase may not change is counted and
//! shown per phase, and fails nothing: since Phase 26 the phase can ask for it.

use super::known::Case;
use super::score;
use super::tries::{Ended, Try};

/// How often each doc is tried.
pub const TRIES: u32 = 3;
/// "Three tries of each of three docs."
const DOCS: usize = 3;

#[derive(Debug, PartialEq, Eq)]
pub enum Judged {
    Passed,
    Failed(Vec<String>),
    /// The try did not get to its end, so it says nothing about the model.
    Inconclusive(String),
}

impl Judged {
    pub fn of(case: &Case, ended: &Ended) -> Self {
        match ended {
            Ended::Made(made) => match score(case, made).failures() {
                none if none.is_empty() => Self::Passed,
                failures => Self::Failed(failures),
            },
            Ended::Rejected(why) => Self::Failed(vec![format!("the Plan would stall: {why}")]),
            Ended::Cut(why) | Ended::NoReply(why) => Self::Inconclusive(why.clone()),
        }
    }
}

#[derive(Debug, PartialEq, Eq)]
pub enum Outcome {
    /// Every try of every doc passed.
    Pass,
    /// One failed try is enough, whatever the others say.
    Fail(Vec<String>),
    Inconclusive(Vec<String>),
}

/// `tries` has at most one entry per doc and number.
pub fn outcome(cases: &[Case], tries: &[Try]) -> Outcome {
    let (mut failed, mut open) = (Vec::new(), Vec::new());
    if cases.len() != DOCS {
        open.push(format!("{} docs, and the step has {DOCS}", cases.len()));
    }
    for case in cases {
        for number in 1..=TRIES {
            let name = format!("{} try {number}", case.name);
            let tried = tries.iter().find(|t| t.case == case.name && t.number == number);
            match tried.map(|tried| Judged::of(case, &tried.ended)) {
                Some(Judged::Passed) => {}
                Some(Judged::Failed(why)) => failed.push(format!("{name}: {} failures", why.len())),
                Some(Judged::Inconclusive(why)) => open.push(format!("{name}: {why}")),
                None => open.push(format!("{name}: it did not end")),
            }
        }
    }
    match (failed.is_empty(), open.is_empty()) {
        (false, _) => Outcome::Fail(failed),
        (true, false) => Outcome::Inconclusive(open),
        (true, true) => Outcome::Pass,
    }
}
