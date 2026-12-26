//! The goals and non-goals of the plan that a Work owns: which test protects
//! each one, and the edit that proves it. None of this blocks a Bundle, so an
//! edit for a rule runs only while there is room left for the open tests.

use domain::{BreakOutcome, BreakResult, PlanRule, RuleResult, RuleStatus};
use serde::Deserialize;
use serde_json::Value;
use tracing::{debug, instrument, warn};

use super::ask::{recorded, unanswered};
use super::{Break, Breaks, Outcome};

pub(super) const FIELDS: [&str; 7] = ["rule", "status", "why", "test", "file", "old", "new"];

/// One entry of the reviewer's list of rules.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub(super) struct NamedRule {
    rule: String,
    status: RuleStatus,
    #[serde(default)]
    why: String,
    #[serde(default)]
    test: String,
    #[serde(default)]
    file: String,
    #[serde(default)]
    old: String,
    #[serde(default)]
    new: String,
}

/// What a reply says about the rules. An entry that cannot be read costs neither
/// the others nor the breaks of the tests.
#[derive(Debug, Default, PartialEq, Eq)]
pub(super) struct Listed {
    pub(super) named: Vec<NamedRule>,
    /// What cannot be read, with the number of its rule if that much is clear.
    faults: Vec<(Option<usize>, String)>,
}

pub(super) fn read(mut list: Value) -> Listed {
    let mut listed = Listed::default();
    if let Value::String(text) = &list {
        match serde_json::from_str(text) {
            Ok(parsed) => list = parsed,
            Err(e) => {
                listed
                    .faults
                    .push((None, format!("a string that is not valid JSON: {e}")));
                return listed;
            }
        }
    }
    let Value::Array(entries) = list else {
        listed.faults.push((None, "`rules` is no array".to_string()));
        return listed;
    };
    for entry in entries {
        let number = entry.get("rule").and_then(|rule| match rule {
            Value::String(rule) => number(rule),
            rule => number(&rule.to_string()),
        });
        match serde_json::from_value(entry) {
            Ok(named) => listed.named.push(named),
            Err(e) => listed.faults.push((number, e.to_string())),
        }
    }
    listed
}

pub(super) struct RuleEntry<'a> {
    rule: &'a PlanRule,
    /// `Tested` only when `proof` is caught.
    status: Option<RuleStatus>,
    why: String,
    /// Named, and not applied yet.
    waiting: Option<Break>,
    proof: Option<BreakResult>,
    /// What the next request says about it. `None` when it is settled.
    pub(super) open: Option<String>,
}

impl<'a> RuleEntry<'a> {
    fn new(rule: &'a PlanRule) -> Self {
        Self {
            rule,
            status: None,
            why: String::new(),
            waiting: None,
            proof: None,
            open: Some("You gave no status for it.".to_string()),
        }
    }

    /// As the measured request showed it.
    pub(super) fn line(&self) -> String {
        format!("[{}] ({}) {}", self.rule.number, self.rule.heading, self.rule.text)
    }

    /// Whether nothing is known about it, not even an edit without an answer.
    fn is_blank(&self) -> bool {
        self.status.is_none() && self.proof.is_none() && self.waiting.is_none() && self.why.is_empty()
    }

    fn take(&mut self, named: NamedRule) {
        self.status = Some(named.status).filter(|status| *status != RuleStatus::Tested);
        self.why = named.why;
        (self.proof, self.open) = (None, None);
        if named.status != RuleStatus::Tested {
            return;
        }
        // An empty name would fit every failed test.
        if named.old.is_empty() || named.test.trim().is_empty() {
            self.open = Some("You called it `tested`, and named no edit or no test.".to_string());
            self.why = format!(
                "the reviewer calls it tested, and named no edit or no test that shows it. {}",
                self.why
            );
            return;
        }
        self.waiting = Some(Break {
            test: named.test,
            file: named.file,
            old: named.old,
            new: named.new,
        });
    }

    /// When all checks pass with the edit, no test noticed that the rule was
    /// broken, whatever the reviewer called it.
    async fn prove(&mut self, brk: Break, breaks: &mut Breaks<'_>) {
        let trial = breaks.run_advisory(&brk).await;
        match &trial.outcome {
            Outcome::Caught => self.status = Some(RuleStatus::Tested),
            Outcome::Weak => self.status = Some(RuleStatus::Untested),
            Outcome::Unclear(why) if why.is_about_the_break() => {
                self.open = Some(unanswered(&brk, &trial, &why.to_string()));
            }
            Outcome::Unclear(_) => {}
        }
        let blank = BreakResult {
            test: brk.test.clone(),
            test_file: None,
            behaviour: self.rule.text.clone(),
            file: String::new(),
            old: String::new(),
            new: String::new(),
            outcome: BreakOutcome::Unclear,
            reason: None,
            withdrawn: None,
            blocking: Some(false),
            checks: Vec::new(),
            output_tail: String::new(),
        };
        self.proof = Some(recorded(blank, brk, &trial));
    }

    pub(super) fn into_result(mut self) -> RuleResult {
        if self.is_blank() {
            self.why = "the reviewer gave no status".to_string();
        }
        RuleResult {
            rule: self.rule.clone(),
            status: self.status,
            why: self.why,
            proof: self.proof,
        }
    }
}

/// What `earlier` found about `rules`, as far as it still holds: an edit that a
/// test notices now settles its rule, and so does a rule that no test can show.
/// Every other rule is open. `open_tests` still need their breaks.
#[instrument(level = "debug", skip_all, fields(rules = rules.len(), earlier = earlier.len(), open_tests))]
pub(super) async fn start<'a>(
    rules: &'a [PlanRule],
    earlier: &[RuleResult],
    open_tests: usize,
    breaks: &mut Breaks<'_>,
) -> Vec<RuleEntry<'a>> {
    let mut entries = Vec::new();
    for rule in rules {
        let mut entry = RuleEntry::new(rule);
        let known = earlier.iter().find(|known| known.rule == *rule);
        let proof = known.and_then(|known| known.proof.as_ref());
        if let Some(known) = known.filter(|known| known.status == Some(RuleStatus::NotTestable)) {
            (entry.status, entry.why, entry.open) = (known.status, known.why.clone(), None);
        } else if let (Some(known), Some(proof)) = (known, proof)
            && proof.outcome != BreakOutcome::Unclear
            && breaks.has_room_beside(open_tests)
        {
            let brk = Break {
                test: proof.test.clone(),
                file: proof.file.clone(),
                old: proof.old.clone(),
                new: proof.new.clone(),
            };
            let mut again = RuleEntry::new(rule);
            again.prove(brk, breaks).await;
            if again.status == Some(RuleStatus::Tested) {
                (again.why, again.open) = (known.why.clone(), None);
                entry = again;
            }
        }
        entries.push(entry);
    }
    let open = entries.iter().filter(|entry| entry.open.is_some()).count();
    debug!(open, "breaks: earlier answers to the rules read");
    entries
}

/// Take the reviewer's answers to the open rules, the first one for each.
pub(super) fn take(listed: Listed, entries: &mut [RuleEntry<'_>]) {
    let mut asked: Vec<usize> = entries
        .iter()
        .filter(|e| e.open.is_some())
        .map(|e| e.rule.number)
        .collect();
    for named in listed.named {
        let number = number(&named.rule);
        let at = asked.iter().position(|asked| Some(*asked) == number);
        let entry = entries.iter_mut().find(|entry| Some(entry.rule.number) == number);
        match (at, entry) {
            (Some(at), Some(entry)) => {
                asked.remove(at);
                entry.take(named);
            }
            _ => warn!(rule = %named.rule, "breaks: ignored an entry for a rule that nobody asked about"),
        }
    }
    for (number, problem) in listed.faults {
        warn!(rule = number, problem = %problem, "breaks: an entry for a rule could not be read");
        let left = entries.iter_mut().filter(|e| e.open.is_some() && e.is_blank());
        for entry in left.filter(|e| number.is_none_or(|number| number == e.rule.number)) {
            entry.open = Some(format!("What you gave for it could not be read: {problem}"));
            entry.why = format!("the entry of the reviewer could not be read: {problem}");
        }
    }
}

/// The reviewer cannot be asked about what is still open.
pub(super) fn give_up(entries: &mut [RuleEntry<'_>], why: &str) {
    for entry in entries.iter_mut().filter(|e| e.open.is_some() && e.is_blank()) {
        entry.why = format!("the reviewer could not be asked: {why}");
    }
}

/// Apply the edits that wait. With `open_tests` left, only as far as there is
/// room for them too.
pub(super) async fn prove(entries: &mut [RuleEntry<'_>], open_tests: usize, breaks: &mut Breaks<'_>) {
    for entry in entries {
        if open_tests > 0 && !breaks.has_room_beside(open_tests) {
            break;
        }
        if let Some(brk) = entry.waiting.take() {
            entry.prove(brk, breaks).await;
        }
    }
}

/// `[13] (Goals) walk`, `[13]` or `13`.
fn number(rule: &str) -> Option<usize> {
    let rule = rule.trim().trim_start_matches('[');
    let digits = rule.split(|c: char| !c.is_ascii_digit()).next()?;
    digits.parse().ok()
}

#[cfg(test)]
mod tests;
