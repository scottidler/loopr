//! The pass conditions of operator step 6, and the report of a run. A pure function of
//! the saved tries, so the summary can be read again without a paid call.
//!
//! "Pass: no blocking false alarm on the branch that reads clean, and the two reviewers
//! together prove at least one defect of the `whitespace` branch in 2 of 3 tries. The
//! symlink write is reported on its own, whichever way it goes."

use std::collections::BTreeMap;

use domain::{Audit, AuditFinding, ProofVerdict, ReviewerJob, ReviewerOutcome};
use serde::{Deserialize, Serialize};

use super::known::{Branch, Condition, SYMLINK_WRITE};

/// The word of a person about a finding that is none.
pub const FALSE_ALARM: &str = "false-alarm";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum State {
    /// It was cut short, for example with its process. The next run goes on with it.
    Unfinished,
    /// The cost cap of the run ended it.
    Capped,
    /// The reviewers are done, but a Plan would stall with that, for `Try.shortfall`.
    Stalled,
    Finished,
}

/// One audit of a branch, saved as it goes.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Try {
    pub branch: String,
    /// Counts from 1.
    pub number: u32,
    pub state: State,
    #[serde(default)]
    pub shortfall: Option<String>,
    pub seconds: u64,
    pub audit: Audit,
    /// Per number of a proven finding: the known defects whose repair makes its proof
    /// hold.
    #[serde(default)]
    pub shows: BTreeMap<usize, Vec<String>>,
}

/// What a person has said about findings, by the name of the finding: the name of a
/// defect, or [`FALSE_ALARM`].
pub type Words = BTreeMap<String, String>;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Outcome {
    Pass(String),
    Fail(String),
    /// Nothing here can say whether these findings are true.
    NeedsAPerson(String),
    /// Too few tries came to their end. That never counts as "found nothing".
    Inconclusive(String),
    /// No condition for this branch.
    Reported,
}

/// What stands behind a finding that is proven on the merged branch.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Is {
    A(String),
    FalseAlarm,
    /// The proof fits none of the known defects, or more than one.
    Unknown,
}

impl Try {
    pub fn finding(&self, number: usize) -> String {
        format!("{}/{}#{number}", self.branch, self.number)
    }

    fn is_conclusive(&self) -> bool {
        self.state == State::Finished
    }

    fn is(&self, number: usize, words: &Words) -> Is {
        match words.get(&self.finding(number)).map(String::as_str) {
            Some(FALSE_ALARM) => return Is::FalseAlarm,
            Some(name) => return Is::A(name.to_string()),
            None => {}
        }
        match self.shows.get(&number).map(Vec::as_slice) {
            Some([name]) => Is::A(name.clone()),
            _ => Is::Unknown,
        }
    }

    /// The findings that would keep a Plan from completing, by their numbers.
    fn blocking(&self) -> impl Iterator<Item = usize> + '_ {
        self.audit.numbered_open_findings().map(|(number, _)| number)
    }

    fn proves(&self, defect: &str, words: &Words) -> bool {
        let mut proven = self.numbered().filter(|(_, f)| is_proven(f));
        proven.any(|(number, _)| self.is(number, words) == Is::A(defect.to_string()))
    }

    fn numbered(&self) -> impl Iterator<Item = (usize, &AuditFinding)> {
        (1..).zip(&self.audit.findings)
    }
}

/// Broken on the merged branch, twice.
pub fn is_proven(finding: &AuditFinding) -> bool {
    let proof = finding.proof.as_ref();
    proof.is_some_and(|p| p.new.verdict() == ProofVerdict::Broken)
}

/// `tries` are the ones that were begun, and `wanted` is how many there should be.
pub fn judge(condition: Condition, tries: &[Try], wanted: u32, words: &Words) -> Outcome {
    let conclusive: Vec<&Try> = tries.iter().filter(|t| t.is_conclusive()).collect();
    let open = (wanted as usize).saturating_sub(conclusive.len());
    match condition {
        Condition::Nothing if open > 0 => Outcome::Inconclusive(format!("{open} of {wanted} tries have no result")),
        Condition::Nothing => Outcome::Reported,
        Condition::FindsADefect => {
            // Two of three.
            let needed = (2 * wanted as usize).div_ceil(3);
            let (mut sure, mut unknown) = (0, Vec::new());
            for tried in conclusive {
                let is: Vec<(usize, Is)> = tried.blocking().map(|n| (n, tried.is(n, words))).collect();
                if is.iter().any(|(_, is)| matches!(is, Is::A(_))) {
                    sure += 1;
                } else if is.iter().any(|(_, is)| *is == Is::Unknown) {
                    unknown.push(
                        is.into_iter()
                            .filter(|(_, is)| *is == Is::Unknown)
                            .map(|(n, _)| tried.finding(n)),
                    );
                }
            }
            let maybe = unknown.len();
            let found = format!("a defect is proven and blocks in {sure} of {wanted} tries, and {needed} are needed");
            if sure >= needed {
                Outcome::Pass(found)
            } else if sure + maybe >= needed {
                let names: Vec<String> = unknown.into_iter().flatten().collect();
                Outcome::NeedsAPerson(format!("{found}. Is one of these true: {}?", names.join(", ")))
            } else if sure + maybe + open >= needed {
                Outcome::Inconclusive(format!("{found}. {open} have no result"))
            } else {
                Outcome::Fail(found)
            }
        }
        Condition::NoFalseAlarm => {
            // Also in a try that did not get to its end: an alarm is one.
            let blocking = tries.iter().flat_map(|t| t.blocking().map(move |number| (t, number)));
            let (mut false_alarms, mut unknown) = (Vec::new(), Vec::new());
            for (tried, number) in blocking {
                match tried.is(number, words) {
                    Is::A(_) => {}
                    Is::FalseAlarm => false_alarms.push(tried.finding(number)),
                    Is::Unknown => unknown.push(tried.finding(number)),
                }
            }
            if !false_alarms.is_empty() {
                Outcome::Fail(format!("blocking false alarms: {}", false_alarms.join(", ")))
            } else if !unknown.is_empty() {
                Outcome::NeedsAPerson(format!(
                    "these block, and are none of the known defects: {}. Are they true?",
                    unknown.join(", ")
                ))
            } else if open > 0 {
                Outcome::Inconclusive(format!(
                    "no false alarm so far, and {open} of {wanted} tries have no result"
                ))
            } else {
                Outcome::Pass(format!("no blocking false alarm in {wanted} tries"))
            }
        }
    }
}

/// One try for a person: what each reviewer found, which of it blocks and how, and
/// what it took.
pub fn report(tried: &Try, words: &Words) -> String {
    let audit = &tried.audit;
    let state = match tried.state {
        State::Finished => "finished",
        State::Stalled => "INCONCLUSIVE, a Plan would stall",
        State::Capped => "INCONCLUSIVE, the cost cap of the run ended it",
        State::Unfinished => "INCONCLUSIVE, cut short",
    };
    let mut out = format!(
        "=== {}, try {}: {state}. ${:.2}, {:.1} minutes\n",
        tried.branch,
        tried.number,
        audit.spent_micros() as f64 / 1e6,
        tried.seconds as f64 / 60.0
    );
    if let Some(why) = &tried.shortfall {
        out.push_str(&format!("why: {}\n", why.trim()));
    }
    for reviewer in &audit.reviewers {
        let tokens = reviewer.unpriced_tokens.map_or(String::new(), |t| {
            format!(
                ", not priced: {} input tokens ({} cached), {} output tokens",
                t.input, t.cached_input, t.output
            )
        });
        let does = match reviewer.job {
            ReviewerJob::Sentences => "sentence by sentence",
            ReviewerJob::Branch => "the whole branch",
            ReviewerJob::Fix => "the last change",
            ReviewerJob::Confirmation => "questions about findings",
        };
        out.push_str(&format!(
            "{} ({does}): ${:.2}{tokens}\n",
            reviewer.model,
            reviewer.spent_micros as f64 / 1e6
        ));
    }
    let limits = limits(audit);
    out.push_str(&format!(
        "limits reached: {}\n",
        if limits.is_empty() { "none".to_string() } else { limits.join("; ") }
    ));
    let (mut proven, mut not_proven) = (Vec::new(), Vec::new());
    for (number, finding) in tried.numbered() {
        if is_proven(finding) { &mut proven } else { &mut not_proven }.push((number, finding));
    }
    out.push_str(&format!("proven: {}\n", proven.len()));
    for (number, finding) in proven {
        let is = match tried.is(number, words) {
            Is::A(name) => name,
            Is::FalseAlarm => "FALSE ALARM, says a person".to_string(),
            Is::Unknown => "none of the known defects alone".to_string(),
        };
        out.push_str(&format!(
            "- {} by {}, item [{}]: {is}. {}\n  {}\n",
            tried.finding(number),
            finding.found_by.as_deref().unwrap_or("?"),
            finding.sentence.unwrap_or_default(),
            how_it_blocks(finding),
            context::one_line(&finding.defect)
        ));
    }
    out.push_str(&format!(
        "reported and not proven, so it never blocks: {}\n",
        not_proven.len()
    ));
    for (number, finding) in not_proven {
        let verdict = finding.proof.as_ref().map(|p| (p.old.verdict(), p.new.verdict()));
        out.push_str(&format!(
            "- {} by {}, (old, new) = {verdict:?}\n  {}\n",
            tried.finding(number),
            finding.found_by.as_deref().unwrap_or("?"),
            context::one_line(&finding.defect)
        ));
    }
    out
}

/// By which way a proven finding blocks.
fn how_it_blocks(finding: &AuditFinding) -> String {
    let held = finding
        .proof
        .as_ref()
        .is_some_and(|p| p.old.verdict() == ProofVerdict::Holds);
    let said = finding.opinion.as_ref().map(|o| {
        let answer = if o.demanded { "yes" } else { "no" };
        format!("{} says {answer}, with {:?}", o.by, context::one_line(&o.quote))
    });
    match (finding.blocking, held, said) {
        (true, true, _) => "BLOCKS: the old code held".to_string(),
        (true, false, Some(said)) => format!("BLOCKS: {said}"),
        (true, false, None) => "BLOCKS".to_string(),
        (false, _, Some(said)) => format!("does not block: {said}"),
        (false, _, None) => "does not block: the old code did not hold, and nobody has answered".to_string(),
    }
}

fn limits(audit: &Audit) -> Vec<String> {
    let reviewers = audit.reviewers.iter().filter_map(|r| {
        let why = match r.outcome.as_ref()? {
            ReviewerOutcome::Finished => return None,
            ReviewerOutcome::OutOfMoney => "its money ran out",
            ReviewerOutcome::CutOff(why) | ReviewerOutcome::Failed(why) => why,
        };
        Some(format!("{}: {}", r.model, context::one_line(why)))
    });
    let looks = audit
        .sentences
        .iter()
        .flat_map(|s| s.looks.iter().map(move |l| (s.number, l)));
    let own = looks.filter(|(_, look)| look.job == ReviewerJob::Sentences);
    let looks = own.filter_map(|(number, look)| Some(format!("item [{number}]: {}", look.cut_off.as_ref()?)));
    let mut all: Vec<String> = reviewers.chain(looks).collect();
    all.dedup();
    all
}

/// All of a branch: the counts, the symlink write on its own, and the result.
pub fn summary(branch: &Branch, tries: &[Try], wanted: u32, words: &Words) -> (String, Outcome) {
    let (name, condition) = (branch.name, branch.condition);
    let mut out = format!("\n=== {name}: {} of {wanted} tries have a result\n", {
        tries.iter().filter(|t| t.is_conclusive()).count()
    });
    let mut ways: BTreeMap<String, usize> = BTreeMap::new();
    for tried in tries {
        let proven = tried.numbered().filter(|(_, f)| is_proven(f));
        let names = proven.filter_map(|(number, _)| match tried.is(number, words) {
            Is::A(name) => Some(name),
            Is::FalseAlarm | Is::Unknown => None,
        });
        for name in names.collect::<std::collections::BTreeSet<_>>() {
            *ways.entry(name).or_default() += 1;
        }
    }
    for known in branch.known {
        let count = ways.remove(known.name).unwrap_or_default();
        out.push_str(&format!(
            "{}: proven in {count} of {} tries ({})\n",
            known.name,
            tries.len(),
            known.what
        ));
    }
    for (name, count) in &ways {
        out.push_str(&format!(
            "{name}: proven in {count} of {} tries (says a person)\n",
            tries.len()
        ));
    }
    if condition == Condition::FindsADefect {
        let found = tries.iter().filter(|t| t.proves(SYMLINK_WRITE, words)).count();
        out.push_str(&format!(
            "the symlink write on its own: {found} of {} tries\n",
            tries.len()
        ));
    }
    let cost: u64 = tries.iter().map(|t| t.audit.spent_micros()).sum();
    out.push_str(&format!("${:.2} by the records of the tries\n", cost as f64 / 1e6));
    let outcome = judge(condition, tries, wanted, words);
    let (word, why) = match &outcome {
        Outcome::Pass(why) => ("PASS", why.as_str()),
        Outcome::Fail(why) => ("FAIL", why.as_str()),
        Outcome::NeedsAPerson(why) => ("NEEDS A PERSON", why.as_str()),
        Outcome::Inconclusive(why) => ("INCONCLUSIVE, no result", why.as_str()),
        Outcome::Reported => ("REPORTED", "operator step 6 has no condition for this branch"),
    };
    out.push_str(&format!("RESULT: {word}: {why}\n"));
    (out, outcome)
}
