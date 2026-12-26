//! The goals and non-goals of the plan that a Work owns: which test protects
//! each one, and the edit that proves it. None of this blocks a Bundle, so an
//! edit for a rule runs only while there is room left for the open tests.

use domain::{BreakOutcome, BreakResult, PlanRule, RuleResult, RuleStatus};
use serde::Deserialize;
use tracing::{debug, instrument, warn};

use super::ask::{recorded, unanswered};
use super::{Break, Breaks, BreaksError, Outcome};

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

pub(super) struct RuleEntry<'a> {
    rule: &'a PlanRule,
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

    fn take(&mut self, named: NamedRule) {
        self.status = Some(named.status);
        self.why = named.why;
        (self.proof, self.open) = (None, None);
        if named.status != RuleStatus::Tested {
            return;
        }
        // An empty name would fit every failed test.
        if named.old.is_empty() || named.test.trim().is_empty() {
            self.open = Some("You called it `tested`, and named no edit or no test.".to_string());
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
    async fn prove(&mut self, brk: Break, breaks: &mut Breaks<'_>) -> Result<(), BreaksError> {
        let trial = breaks.run(&brk).await?;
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
            blocking: false,
            checks: Vec::new(),
            output_tail: String::new(),
        };
        self.proof = Some(recorded(blank, brk, &trial));
        Ok(())
    }

    pub(super) fn into_result(self) -> RuleResult {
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
#[instrument(level = "debug", skip_all, fields(rules = rules.len(), earlier = earlier.len(), open_tests), err)]
pub(super) async fn start<'a>(
    rules: &'a [PlanRule],
    earlier: &[RuleResult],
    open_tests: usize,
    breaks: &mut Breaks<'_>,
) -> Result<Vec<RuleEntry<'a>>, BreaksError> {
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
            again.prove(brk, breaks).await?;
            if again.status == Some(RuleStatus::Tested) {
                (again.why, again.open) = (known.why.clone(), None);
                entry = again;
            }
        }
        entries.push(entry);
    }
    let open = entries.iter().filter(|entry| entry.open.is_some()).count();
    debug!(open, "breaks: earlier answers to the rules read");
    Ok(entries)
}

/// Take the reviewer's answers to the open rules, the first one for each.
pub(super) fn take(named: Vec<NamedRule>, entries: &mut [RuleEntry<'_>]) {
    let mut asked: Vec<usize> = entries
        .iter()
        .filter(|e| e.open.is_some())
        .map(|e| e.rule.number)
        .collect();
    for named in named {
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
}

/// Apply the edits that wait. With `open_tests` left, only as far as there is
/// room for them too.
pub(super) async fn prove(
    entries: &mut [RuleEntry<'_>],
    open_tests: usize,
    breaks: &mut Breaks<'_>,
) -> Result<(), BreaksError> {
    for entry in entries {
        if open_tests > 0 && !breaks.has_room_beside(open_tests) {
            break;
        }
        if let Some(brk) = entry.waiting.take() {
            entry.prove(brk, breaks).await?;
        }
    }
    Ok(())
}

/// `[13] (Goals) walk`, `[13]` or `13`.
fn number(rule: &str) -> Option<usize> {
    let rule = rule.trim().trim_start_matches('[');
    let digits = rule.split(|c: char| !c.is_ascii_digit()).next()?;
    digits.parse().ok()
}

#[cfg(test)]
mod tests;
