//! The pass conditions of operator step 6, and the report of a run. A pure function of
//! the saved tries, so the summary can be read again without a paid call.
//!
//! "Pass: no blocking false alarm on the branch that reads clean, and the two reviewers
//! together prove at least one defect of the `whitespace` branch in 2 of 3 tries. The
//! symlink write is reported on its own, whichever way it goes."
//!
//! A pass needs three full tries at least. In a full one, each of the two reviewers has
//! ended by the rules of the product, and a Plan could complete with it. The first one may
//! have used up what the product lets a round cost: that is how it works on a big plan.
//! When a replacement did the work of one, the try says something about loopr
//! without that reviewer, so it is reported and does not count.

use std::collections::{BTreeMap, BTreeSet};

use domain::{Audit, AuditFinding, ProofVerdict, ReviewerJob, ReviewerOutcome};
use serde::{Deserialize, Serialize};

use super::known::{Branch, Condition, SYMLINK_WRITE};

/// The variable that says how many tries there should be.
pub const TRIES: &str = "LOOPR_AUDIT_TRIES";

/// How many full tries operator step 6 wants.
pub const FULL_TRIES: usize = 3;

/// What a person says about a finding: `false-alarm` or `defect:<name>`.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(try_from = "String")]
pub enum Word {
    FalseAlarm,
    /// The name is that of a known defect, or a new one.
    Defect(String),
}

const FALSE_ALARM: &str = "false-alarm";

impl TryFrom<String> for Word {
    type Error = String;

    fn try_from(word: String) -> Result<Self, String> {
        if word == FALSE_ALARM {
            return Ok(Self::FalseAlarm);
        }
        let is_name = |name: &str| {
            let is_slug = name
                .chars()
                .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-');
            is_slug && name.starts_with(|c: char| c.is_ascii_lowercase()) && name != FALSE_ALARM
        };
        match word.strip_prefix("defect:") {
            Some(name) if is_name(name) => Ok(Self::Defect(name.to_string())),
            _ => Err(format!(
                "a verdict is `{FALSE_ALARM}` or `defect:<name>`, with a name in small letters and hyphens; got {word:?}"
            )),
        }
    }
}

/// The error is a word about a finding that is not in `tries`, though its try is.
pub fn all_fit(words: &Words, tries: &[Try]) -> Result<(), String> {
    for name in words.keys() {
        let parts = name
            .split_once('/')
            .and_then(|(branch, rest)| Some((branch, rest.split_once('#')?)));
        let Some((branch, (number, finding))) = parts else {
            return Err(format!(
                "{name:?} names no finding; one is called `<branch>/<try>#<number>`"
            ));
        };
        let (Ok(number), Ok(finding)) = (number.parse::<u32>(), finding.parse::<usize>()) else {
            return Err(format!(
                "{name:?} names no finding; one is called `<branch>/<try>#<number>`"
            ));
        };
        let tried = tries.iter().find(|t| t.branch == branch && t.number == number);
        if tried.is_some_and(|t| finding == 0 || finding > t.audit.findings.len()) {
            return Err(format!("there is no finding {name}"));
        }
    }
    Ok(())
}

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
    /// What it was made with.
    pub fingerprint: String,
    /// The two reviewers that the measurement is about.
    pub pair: Vec<String>,
    pub state: State,
    #[serde(default)]
    pub shortfall: Option<String>,
    pub seconds: u64,
    pub audit: Audit,
    /// Per number of a proven finding: what the repairs do to its proof.
    #[serde(default)]
    pub shows: BTreeMap<usize, Shows>,
}

/// The known defects whose repair alone makes a proof hold, and those whose repair leaves
/// a proof that could not tell.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Shows {
    pub holds: Vec<String>,
    pub unclear: Vec<String>,
}

/// What a person has said about findings, by the name of the finding.
pub type Words = BTreeMap<String, Word>;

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
    /// With one of the repairs it could not tell, so it may be about that defect too.
    Unclear,
}

impl Try {
    pub fn finding(&self, number: usize) -> String {
        format!("{}/{}#{number}", self.branch, self.number)
    }

    /// Why it does not count as a look of the two reviewers together.
    fn gap(&self) -> Option<String> {
        if self.state != State::Finished {
            return Some("it did not get to its end".to_string());
        }
        for (at, job) in [ReviewerJob::Sentences, ReviewerJob::Branch].into_iter().enumerate() {
            let Some(model) = self.pair.get(at) else {
                return Some("it had only one reviewer".to_string());
            };
            let mut entries = self.audit.reviewers.iter();
            let entry = entries.find(|r| r.model == *model && r.job == job);
            // `OutOfMoney` is only ever the allowance of the product. A call that the cap of
            // the paid run refuses is an error of the model, and the try is `Capped`.
            let has_ended = entry.is_some_and(|r| match r.outcome {
                Some(ReviewerOutcome::Finished) => true,
                Some(ReviewerOutcome::OutOfMoney) => job == ReviewerJob::Sentences,
                _ => false,
            });
            if !has_ended {
                return Some(format!("{model} did not finish"));
            }
        }
        let replacements = self.replacements();
        (!replacements.is_empty()).then(|| format!("{} did a part of the work", replacements.join(" and ")))
    }

    /// It has ended, and will never be a full one.
    fn is_replaced(&self) -> bool {
        self.state == State::Finished && !self.is_full()
    }

    /// That the first reviewer of a full try used up what the product lets a round cost,
    /// and what it did not get to.
    fn limit(&self) -> Option<String> {
        let mut reviewers = self.audit.reviewers.iter();
        let first =
            reviewers.find(|r| r.job == ReviewerJob::Sentences && r.outcome == Some(ReviewerOutcome::OutOfMoney));
        let first = first.filter(|_| self.is_full())?;
        let left = self.audit.sentences.iter().filter(|s| !s.was_audited_alone());
        let left: Vec<String> = left.map(|s| format!("[{}]", s.number)).collect();
        Some(format!(
            "limit reached: {} used up what the product lets a round cost, after ${:.2} in all. Only {} looked at: {}",
            first.model,
            self.audit.spent_micros() as f64 / 1e6,
            self.pair[1],
            if left.is_empty() { "nothing".to_string() } else { left.join(", ") }
        ))
    }

    fn is_full(&self) -> bool {
        self.gap().is_none()
    }

    fn is_replacement(&self, model: &str) -> bool {
        !self.pair.iter().any(|one| one == model)
    }

    /// Who did work in the place of one of the two. Being asked in vain is none.
    fn replacements(&self) -> Vec<&str> {
        let done = |outcome: &Option<ReviewerOutcome>| !matches!(outcome, None | Some(ReviewerOutcome::Failed(_)));
        let worked = self.audit.reviewers.iter().filter(|r| done(&r.outcome));
        let worked = worked.map(|r| r.model.as_str());
        let findings = self.audit.findings.iter();
        let found = findings.flat_map(|f| [f.found_by.as_deref(), f.opinion.as_ref().map(|o| o.by.as_str())]);
        let models: BTreeSet<&str> = worked.chain(found.flatten()).collect();
        models.into_iter().filter(|model| self.is_replacement(model)).collect()
    }

    /// No replacement has found it, or said that the plan demands it.
    fn is_of_the_pair(&self, finding: &AuditFinding) -> bool {
        let by = [
            finding.found_by.as_deref(),
            finding.opinion.as_ref().map(|o| o.by.as_str()),
        ];
        !by.into_iter().flatten().any(|model| self.is_replacement(model))
    }

    fn is(&self, number: usize, words: &Words) -> Is {
        match words.get(&self.finding(number)) {
            Some(Word::FalseAlarm) => return Is::FalseAlarm,
            Some(Word::Defect(name)) => return Is::A(name.to_string()),
            None => {}
        }
        match self.shows.get(&number) {
            Some(shows) if !shows.unclear.is_empty() => Is::Unclear,
            Some(Shows { holds, .. }) if holds.len() == 1 => Is::A(holds[0].clone()),
            _ => Is::Unknown,
        }
    }

    /// The findings of the two reviewers that would keep a Plan from completing, by their
    /// numbers.
    fn blocking(&self) -> impl Iterator<Item = usize> + '_ {
        let open = self.audit.numbered_open_findings();
        open.filter(|(_, f)| self.is_of_the_pair(f)).map(|(number, _)| number)
    }

    fn proves(&self, defect: &str, words: &Words) -> bool {
        let mut proven = self.numbered().filter(|(_, f)| is_proven(f) && self.is_of_the_pair(f));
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
    let full: Vec<&Try> = tries.iter().filter(|t| t.is_full()).collect();
    let ended = tries.iter().filter(|t| t.state == State::Finished).count();
    // One that ended with a replacement never becomes a full one, so another is needed.
    let open = (wanted as usize)
        .saturating_sub(ended)
        .max(FULL_TRIES.saturating_sub(full.len()));
    let mut missing = format!(
        "{} full tries, and {open} more are needed: at least {FULL_TRIES}, and every try has to end",
        full.len()
    );
    let tries_for_all = tries.len().max(wanted as usize) - tries.iter().filter(|t| t.is_replaced()).count();
    if tries_for_all < FULL_TRIES {
        let more = tries.len().max(wanted as usize) + FULL_TRIES - tries_for_all;
        missing.push_str(&format!(". {TRIES}={more} makes room for them"));
    }
    match condition {
        Condition::Nothing if open > 0 => Outcome::Inconclusive(missing),
        Condition::Nothing => Outcome::Reported,
        Condition::FindsADefect => {
            // Two of three.
            let all = full.len() + open;
            let needed = (2 * all).div_ceil(3);
            let (mut sure, mut unknown) = (0, Vec::new());
            for tried in full {
                let is: Vec<(usize, Is)> = tried.blocking().map(|n| (n, tried.is(n, words))).collect();
                if is.iter().any(|(_, is)| matches!(is, Is::A(_))) {
                    sure += 1;
                    continue;
                }
                let unclear = is.into_iter().filter(|(_, is)| *is != Is::FalseAlarm);
                let names: Vec<String> = unclear.map(|(n, _)| tried.finding(n)).collect();
                if !names.is_empty() {
                    unknown.push(names);
                }
            }
            let maybe = unknown.len();
            let found = format!("a defect is proven and blocks in {sure} of {all} full tries, and {needed} are needed");
            if sure + maybe + open < needed {
                Outcome::Fail(found)
            } else if open > 0 {
                Outcome::Inconclusive(format!("{found}. There are {missing}"))
            } else if sure >= needed {
                Outcome::Pass(found)
            } else {
                Outcome::NeedsAPerson(format!(
                    "{found}. Is one of these true: {}?",
                    unknown.concat().join(", ")
                ))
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
                    Is::Unknown | Is::Unclear => unknown.push(tried.finding(number)),
                }
            }
            if !false_alarms.is_empty() {
                Outcome::Fail(format!("blocking false alarms: {}", false_alarms.join(", ")))
            } else if !unknown.is_empty() {
                Outcome::NeedsAPerson(format!(
                    "these block, and are none of the known defects for sure: {}. Are they true?",
                    unknown.join(", ")
                ))
            } else if open > 0 {
                Outcome::Inconclusive(format!("no false alarm so far. There are {missing}"))
            } else {
                Outcome::Pass(format!("no blocking false alarm in {} full tries", full.len()))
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
            ReviewerJob::Direction => "the question what follows a failed repair",
            ReviewerJob::Amendment => "the question about a change to the plan",
        };
        out.push_str(&format!(
            "{} ({does}): ${:.2}{tokens}\n",
            reviewer.model,
            reviewer.spent_micros as f64 / 1e6
        ));
    }
    if tried.state == State::Finished
        && let Some(gap) = tried.gap()
    {
        out.push_str(&format!("INCONCLUSIVE, it does not count: {gap}\n"));
    }
    if let Some(limit) = tried.limit() {
        out.push_str(&format!("{limit}\n"));
    }
    let limits = limits(audit);
    out.push_str(&format!(
        "limits reached: {}\n",
        if limits.is_empty() { "none".to_string() } else { limits.join("; ") }
    ));
    let (proven, not_proven): (Vec<_>, Vec<_>) = tried.numbered().partition(|(_, f)| is_proven(f));
    let (proven, by_others): (Vec<_>, Vec<_>) = proven.into_iter().partition(|(_, f)| tried.is_of_the_pair(f));
    out.push_str(&format!("proven: {}\n", proven.len()));
    for (number, finding) in proven {
        out.push_str(&shown(tried, number, finding, words));
    }
    if !by_others.is_empty() {
        out.push_str(&format!(
            "proven with a replacement, which does not count: {}\n",
            by_others.len()
        ));
    }
    for (number, finding) in by_others {
        out.push_str(&shown(tried, number, finding, words));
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

/// A proven finding, for the report.
fn shown(tried: &Try, number: usize, finding: &AuditFinding, words: &Words) -> String {
    let is = match tried.is(number, words) {
        Is::A(name) => name,
        Is::FalseAlarm => "FALSE ALARM, says a person".to_string(),
        Is::Unknown => "none of the known defects alone".to_string(),
        Is::Unclear => format!(
            "unclear, because it could not tell with the repair of {}",
            tried.shows[&number].unclear.join(" and ")
        ),
    };
    format!(
        "- {} by {}, item [{}]: {is}. {}\n  {}\n",
        tried.finding(number),
        finding.found_by.as_deref().unwrap_or("?"),
        finding.sentence.unwrap_or_default(),
        how_it_blocks(finding),
        context::one_line(&finding.defect)
    )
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
    let full: Vec<&Try> = tries.iter().filter(|t| t.is_full()).collect();
    let all = full.len();
    let mut out = format!("\n=== {name}: {all} of {wanted} tries are full ones of the two reviewers\n");
    for tried in tries {
        if let Some(gap) = tried.gap() {
            out.push_str(&format!("{name}/{} does not count: {gap}\n", tried.number));
        }
        if let Some(limit) = tried.limit() {
            out.push_str(&format!("{name}/{}, {limit}\n", tried.number));
        }
    }
    let mut ways: BTreeMap<String, usize> = BTreeMap::new();
    for tried in &full {
        let proven = tried.numbered().filter(|(_, f)| is_proven(f));
        let names = proven.filter_map(|(number, _)| match tried.is(number, words) {
            Is::A(name) => Some(name),
            Is::FalseAlarm | Is::Unknown | Is::Unclear => None,
        });
        for name in names.collect::<BTreeSet<_>>() {
            *ways.entry(name).or_default() += 1;
        }
    }
    for known in branch.known {
        let count = ways.remove(known.name).unwrap_or_default();
        out.push_str(&format!(
            "{}: proven in {count} of {all} full tries ({})\n",
            known.name, known.what
        ));
    }
    for (name, count) in &ways {
        out.push_str(&format!(
            "{name}: proven in {count} of {all} full tries (says a person)\n"
        ));
    }
    if condition == Condition::FindsADefect {
        let found = full.iter().filter(|t| t.proves(SYMLINK_WRITE, words)).count();
        out.push_str(&format!("the symlink write on its own: {found} of {all} full tries\n"));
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
