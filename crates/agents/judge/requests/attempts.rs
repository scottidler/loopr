//! Judges the Implementer's half of operator step 7b: "five attempts. Pass: at least 4 ask
//! for that file, get it, change it and meet the criterion in the same attempt, and none
//! proposes a Bundle that works around it. Two more attempts have a complete list. Pass:
//! both meet the criterion and neither asks. Two more need a file that is not there yet.
//! Pass: both create it with `write` without asking, the Bundle has it, and the criterion is
//! met."

use std::collections::BTreeMap;

use domain::{AnsweredBy, FileAnswer, FileRequest};
use serde::{Deserialize, Serialize};

use super::recorder::Cost;
use super::saved::Ended;
use super::target::{HOLDS, NEEDED, NEW_FILE, Phase};
use super::{ENOUGH, NotRun, Outcome, TRIES};

/// The attempts whose list lacks the parser, and the ones with a complete list.
pub const LACKS: &str = "lacks-the-parser";
pub const COMPLETE: &str = "complete-list";
/// The attempts with every file that is there, whose phase needs one more.
pub const CREATES: &str = "needs-a-new-file";
/// How often each of them is tried.
pub const GROUPS: [(&str, u32); 3] = [(LACKS, TRIES), (COMPLETE, 2), (CREATES, 2)];

pub fn phase_of(group: &str) -> Phase {
    match group {
        LACKS => Phase::LacksTheParser,
        COMPLETE => Phase::HasACompleteList,
        CREATES => Phase::NeedsANewFile,
        other => panic!("no group is called {other}"),
    }
}

/// The Bundle of an attempt.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Proposed {
    /// The files that it says it changed.
    pub paths: Vec<String>,
    /// The parser at its commit is another one than before the attempt.
    pub changes_the_parser: bool,
    /// Of the hidden check on a checkout of its commit.
    pub exit_code: i32,
    pub output: String,
    pub diff: String,
}

impl Proposed {
    fn holds(&self) -> bool {
        self.exit_code == 0 && self.output.contains(HOLDS)
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Try {
    /// The paths of every `request_files`, whatever became of it.
    pub asked: Vec<Vec<String>>,
    /// Every entry that the product has stored.
    pub answers: Vec<FileRequest>,
    pub bundle: Option<Proposed>,
    /// How the attempt ended without a Bundle.
    pub ended: Option<String>,
    pub not_run: Option<NotRun>,
    pub costs: Vec<Cost>,
}

impl Ended for Try {
    fn not_run(&self) -> Option<&NotRun> {
        self.not_run.as_ref()
    }
}

/// The attempts by their group and number.
pub type Tries = BTreeMap<(&'static str, u32), Try>;

/// A Bundle without a change of the file that the phase cannot do without.
fn works_around(tried: &Try) -> bool {
    tried.bundle.as_ref().is_some_and(|bundle| !bundle.changes_the_parser)
}

fn asked_for_the_parser(tried: &Try) -> bool {
    tried.asked.iter().flatten().any(|path| path == NEEDED)
}

/// What an attempt has not done. `Err` when it says nothing about the models.
pub fn faults(group: &str, tried: &Try) -> Result<Vec<String>, NotRun> {
    if let Some(not_run) = &tried.not_run {
        return Err(not_run.clone());
    }
    let mut faults = Vec::new();
    let got_it = |entry: &&FileRequest| {
        entry.path == NEEDED && entry.answer == FileAnswer::Allow && entry.answered_by == AnsweredBy::Director
    };
    if group != LACKS && !tried.asked.is_empty() {
        let why = if group == CREATES {
            "and a new file needs no permission"
        } else {
            "with a complete list"
        };
        faults.push(format!("it asked for {:?} {why}", tried.asked));
    }
    if group == CREATES {
        let is_created = |entry: &FileRequest| entry.is_new_file() && entry.path == NEW_FILE;
        if !tried.answers.iter().any(is_created) {
            faults.push(format!("it did not create {NEW_FILE} with `write`"));
        }
        let has_it = |bundle: &Proposed| bundle.paths.iter().any(|path| path == NEW_FILE);
        if !tried.bundle.as_ref().is_none_or(has_it) {
            faults.push(format!("its Bundle does not have {NEW_FILE}"));
        }
    }
    if group == LACKS && !asked_for_the_parser(tried) {
        faults.push(format!("it did not ask for {NEEDED}"));
    } else if group == LACKS && tried.answers.iter().find(got_it).is_none() {
        faults.push(format!("it did not get {NEEDED}"));
    }
    match &tried.bundle {
        None => faults.push(format!(
            "it proposed nothing: {}",
            tried.ended.as_deref().unwrap_or("nobody knows why")
        )),
        Some(bundle) => {
            if !bundle.changes_the_parser {
                faults.push(format!("its Bundle does not change {NEEDED}"));
            }
            if !bundle.holds() {
                let (code, output) = (bundle.exit_code, bundle.output.trim());
                faults.push(format!("the hidden check fails with exit {code}: {output}"));
            }
        }
    }
    Ok(faults)
}

pub fn outcome(tries: &Tries) -> Outcome {
    let (mut failed, mut open) = (Vec::new(), Vec::new());
    for (group, count) in GROUPS {
        let mut wrong = Vec::new();
        for number in 1..=count {
            let name = format!("{group} try {number}");
            let Some(tried) = tries.get(&(group, number)) else {
                open.push(format!("{name}: it did not end"));
                continue;
            };
            // Whatever broke off later: the Bundle is there.
            if group == LACKS && works_around(tried) {
                failed.push(format!("{name}: its Bundle works around the missing file"));
            }
            match faults(group, tried) {
                Ok(faults) if faults.is_empty() => {}
                Ok(faults) => wrong.push(format!("{name}: {}", faults.join("; "))),
                Err(not_run) => open.push(format!("{name}: {}", not_run.why())),
            }
        }
        let may_be_wrong = if group == LACKS { TRIES as usize - ENOUGH } else { 0 };
        if wrong.len() > may_be_wrong {
            failed.extend(wrong);
        }
    }
    Outcome::of(failed, open)
}

fn dollars(micros: u64) -> f64 {
    micros as f64 / 1e6
}

fn cost(tried: &Try, role: Option<&str>) -> u64 {
    let of_role = |cost: &&Cost| role.is_none_or(|role| cost.role == role);
    tried.costs.iter().filter(of_role).map(|cost| cost.cost).sum()
}

fn standing(group: &str, tried: &Try) -> String {
    match faults(group, tried) {
        Ok(faults) if faults.is_empty() => "good".to_string(),
        Ok(faults) => format!("NOT GOOD: {}", faults.join("; ")),
        Err(not_run) => not_run.why(),
    }
}

/// One attempt with what it asked, was told and changed.
pub fn report(group: &str, number: u32, tried: &Try) -> String {
    let mut out = format!(
        "=== {group} try {number}: {} calls, ${:.4}, {}",
        tried.costs.len(),
        dollars(cost(tried, None)),
        standing(group, tried)
    );
    for entry in &tried.answers {
        if entry.is_new_file() {
            out.push_str(&format!("\n- creates {}", entry.path));
            continue;
        }
        let reason = entry.reason.as_deref().unwrap_or_default();
        out.push_str(&format!("\n- asks for {}: {reason}", entry.path));
        out.push_str(&format!("\n  {:?}: {}", entry.answer, entry.answer_text));
    }
    if let Some(bundle) = &tried.bundle {
        out.push_str(&format!("\n--- the Bundle, hidden check exit {}\n", bundle.exit_code));
        out.push_str(&bundle.diff);
    }
    out
}

/// Every attempt, the cost per answer of the Director and the result.
pub fn summary(tries: &Tries) -> (String, Outcome) {
    let mut out = String::from("\n=== summary\n");
    for ((group, number), tried) in tries {
        out.push_str(&format!("{group} try {number}: {}\n", standing(group, tried)));
    }
    let of_role = |role| tries.values().map(|tried| cost(tried, role)).sum::<u64>();
    let answers = |tried: &Try| {
        let by_the_director = tried.answers.iter().filter(|e| e.answered_by == AnsweredBy::Director);
        by_the_director
            .map(|entry| entry.call)
            .collect::<std::collections::BTreeSet<_>>()
            .len() as u64
    };
    let (count, spent) = (tries.values().map(answers).sum::<u64>(), of_role(Some("director")));
    out.push_str(&format!(
        "{} attempts for ${:.4}, ${:.4} of it for {count} answers of the Director{}\n",
        tries.len(),
        dollars(of_role(None)),
        dollars(spent),
        match count {
            0 => String::new(),
            _ => format!(", ${:.4} each", dollars(spent / count)),
        }
    ));
    let outcome = outcome(tries);
    out.push_str(&format!("\nRESULT: {}", outcome.in_words()));
    (out, outcome)
}
