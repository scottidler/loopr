//! The tests that one review asks about, and what earlier reviews of the same
//! Work left for them: a review runs the stored breaks again and asks only for
//! what is new or fits no longer, so that its demands do not change.

use std::collections::BTreeSet;

use context::{EarlierBreak, dynamic_fence, one_line};
use domain::{BreakOutcome, BreakResult, BundleId, PlanRule, Review, RuleResult};
use tracing::{debug, instrument, warn};

use super::added::{NewTest, NewTests};
use super::ask::{Entry, Match, Name, Named, find};
use super::rules::{self, RuleEntry};
use super::{Breaks, BreaksError};

/// The same edit in another review is the same break, whatever its test is
/// called by then.
type Edit = (String, String, String);

fn edit(brk: &BreakResult) -> Edit {
    (brk.file.clone(), brk.old.clone(), brk.new.clone())
}

/// The breaks of the earlier reviews of a Work.
#[derive(Debug, Default)]
pub struct Earlier {
    /// Of the last review that has any.
    breaks: Vec<BreakResult>,
    /// Those that no test caught on another Bundle, so that the author has had
    /// a try at them. A review of the same Bundle was repeated after a crash.
    answered: BTreeSet<Edit>,
    /// Of the last review that has any.
    rules: Vec<RuleResult>,
}

impl Earlier {
    /// `reviews` are all of the Work, the oldest first.
    pub fn new(reviews: &[Review], bundle: &BundleId) -> Self {
        let last = reviews.iter().rev().find(|review| !review.breaks.is_empty());
        let last_rules = reviews.iter().rev().find(|review| !review.rules.is_empty());
        let others = reviews.iter().filter(|review| review.bundle_id != *bundle);
        Self {
            breaks: last.map(|review| review.breaks.clone()).unwrap_or_default(),
            answered: others
                .flat_map(|review| &review.breaks)
                .filter(|brk| brk.outcome == BreakOutcome::Weak)
                .map(edit)
                .collect(),
            rules: last_rules.map(|review| review.rules.clone()).unwrap_or_default(),
        }
    }

    /// Whether no break of a test is left.
    pub fn is_empty(&self) -> bool {
        self.breaks.is_empty()
    }
}

/// A behaviour whose weak test is gone.
pub(super) struct Lost {
    pub(super) label: String,
    was: BreakResult,
    /// What came of an entry that should take over.
    pub(super) open: Option<String>,
}

impl Lost {
    pub(super) fn name(&self) -> Name<'_> {
        Name {
            label: &self.label,
            test: &self.was.test,
            open: true,
        }
    }
}

/// What a break means for the accept.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Ruling {
    Stands,
    /// No check fails, and the author does not know yet.
    Weak,
    /// The same after another attempt.
    StillWeak,
    /// Its weak test is gone, and no other one took over.
    Lost,
}

pub struct Round<'a> {
    pub(super) entries: Vec<Entry<'a>>,
    pub(super) lost: Vec<Lost>,
    pub(super) unlisted: &'a [String],
    pub(super) rules: Vec<RuleEntry<'a>>,
    answered: &'a BTreeSet<Edit>,
    /// The entries that the last request offers for withdrawal, and those that
    /// any request offered.
    on_offer: Vec<usize>,
    offered: BTreeSet<usize>,
}

impl<'a> Round<'a> {
    /// Runs the breaks of the last review again, the weak ones first, because
    /// the limits can stop the rest.
    #[instrument(level = "debug", skip_all, fields(tests = tests.tests.len(), unlisted = tests.unlisted.len(), earlier = earlier.breaks.len()), err)]
    pub async fn start(
        tests: &'a NewTests,
        earlier: &'a Earlier,
        breaks: &mut Breaks<'_>,
    ) -> Result<Self, BreaksError> {
        let mut round = Self {
            entries: Vec::new(),
            lost: Vec::new(),
            unlisted: &tests.unlisted,
            rules: Vec::new(),
            answered: &earlier.answered,
            on_offer: Vec::new(),
            offered: BTreeSet::new(),
        };
        let mut stored: Vec<Vec<&BreakResult>> = vec![Vec::new(); tests.tests.len()];
        let mut unlisted = Vec::new();
        for brk in &earlier.breaks {
            let has_edit = !brk.old.is_empty();
            match position(&tests.tests, brk) {
                Some(at) if has_edit => stored[at].push(brk),
                Some(_) => {}
                None if has_edit && brk.test_file.is_none() && !tests.unlisted.is_empty() => unlisted.push(brk),
                None if brk.outcome == BreakOutcome::Weak && brk.withdrawn.is_none() => {
                    round.lost.push(Lost {
                        label: label(brk),
                        was: brk.clone(),
                        open: None,
                    });
                }
                None => {}
            }
        }

        let mut again = Vec::new();
        for (test, stored) in tests.tests.iter().zip(stored) {
            if stored.is_empty() {
                round.entries.push(Entry::listed(test));
            }
            for brk in stored {
                again.push((round.entries.len(), brk));
                round.entries.push(Entry::listed(test));
            }
        }
        for brk in unlisted {
            again.push((round.entries.len(), brk));
            round.entries.push(Entry::only_named(&brk.test));
        }
        again.sort_by_key(|(_, brk)| brk.outcome != BreakOutcome::Weak);
        for (at, brk) in again {
            let named = Named {
                test: brk.test.clone(),
                behaviour: brk.behaviour.clone(),
                file: brk.file.clone(),
                old: brk.old.clone(),
                new: brk.new.clone(),
                ..Named::default()
            };
            let entry = &mut round.entries[at];
            entry.try_break(named, breaks).await?;
            if let Some(result) = &mut entry.result
                && result.outcome == BreakOutcome::Weak
            {
                result.withdrawn = brk.withdrawn.clone();
            }
        }
        debug!(
            entries = round.entries.len(),
            lost = round.lost.len(),
            "breaks: earlier ones run again"
        );
        Ok(round)
    }

    /// The goals and non-goals of the Work, after `start`: a test can block, and
    /// a rule never does, so the tests get the limits first.
    pub async fn add_rules(&mut self, plan_rules: &'a [PlanRule], earlier: &Earlier, breaks: &mut Breaks<'_>) {
        // Each unlisted file has at least one test.
        let open_tests = self.count_open_tests() + self.unlisted.len();
        self.rules = rules::start(plan_rules, &earlier.rules, open_tests, breaks).await;
    }

    /// Tests and lost behaviours that still need a break.
    pub(super) fn count_open_tests(&self) -> usize {
        self.entries.iter().filter(|entry| entry.open.is_some()).count() + self.lost.len()
    }

    pub(super) fn has_open_rules(&self) -> bool {
        self.rules.iter().any(|rule| rule.open.is_some())
    }

    /// A result that sends the Work back, or that the accept has to name.
    pub(super) fn has_weak(&self) -> bool {
        let mut results = self.entries.iter().filter_map(|entry| entry.result.as_ref());
        !self.lost.is_empty() || results.any(|r| r.outcome == BreakOutcome::Weak && r.withdrawn.is_none())
    }

    /// Nothing to break, now or before.
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty() && self.lost.is_empty() && self.unlisted.is_empty() && self.rules.is_empty()
    }

    /// Nothing to ask the reviewer.
    pub fn is_settled(&self) -> bool {
        self.count_open_tests() == 0 && self.unlisted.is_empty() && !self.has_green() && !self.has_open_rules()
    }

    fn ruling(&self, result: &BreakResult) -> Ruling {
        if result.outcome != BreakOutcome::Weak || result.withdrawn.is_some() {
            Ruling::Stands
        } else if self.answered.contains(&edit(result)) {
            Ruling::StillWeak
        } else {
            Ruling::Weak
        }
    }

    fn is_green(&self, entry: &Entry<'_>) -> bool {
        entry
            .result
            .as_ref()
            .is_some_and(|result| self.ruling(result) == Ruling::StillWeak)
    }

    pub(super) fn has_green(&self) -> bool {
        self.entries.iter().any(|entry| self.is_green(entry))
    }

    /// Put every green break that no request offered yet on offer, and say
    /// whether there is one. An edit that a renamed test repeats turns out green
    /// only after the first request.
    pub(super) fn offer(&mut self) -> bool {
        self.on_offer = (0..self.entries.len())
            .filter(|at| self.is_green(&self.entries[*at]) && !self.offered.contains(at))
            .collect();
        self.offered.extend(&self.on_offer);
        !self.on_offer.is_empty()
    }

    pub(super) fn on_offer(&self) -> Vec<EarlierBreak> {
        let entries = self.on_offer.iter().map(|at| &self.entries[*at]);
        entries
            .filter_map(|entry| Some(shown(&entry.label, entry.result.as_ref()?)))
            .collect()
    }

    /// Only a break that is still green after another attempt can be withdrawn,
    /// and only with a reason.
    pub(super) fn withdraw(&mut self, test: &str, reason: &str) {
        let green = &self.on_offer;
        let names: Vec<Name<'_>> = green.iter().map(|at| self.entries[*at].name(true)).collect();
        let reason = one_line(reason.trim());
        let found = match find(&names, test) {
            Match::One(at) if !reason.is_empty() => green[at],
            _ => {
                warn!(
                    test,
                    reason, "breaks: ignored a withdrawal, it has no reason or no break to withdraw"
                );
                return;
            }
        };
        if let Some(result) = &mut self.entries[found].result {
            result.withdrawn = Some(reason);
        }
    }

    /// The lines of the tests that need a break.
    pub fn open_tests(&self) -> Vec<String> {
        let open = self.entries.iter().filter(|entry| entry.open.is_some());
        open.map(|entry| entry.label.clone()).collect()
    }

    /// Breaks of the last review that give no answer on this version.
    pub fn misfits(&self) -> Vec<EarlierBreak> {
        let misfits = self.entries.iter().filter_map(|entry| {
            let (result, open) = (entry.result.as_ref()?, entry.open.as_ref()?);
            Some(EarlierBreak {
                test: entry.label.clone(),
                behaviour: result.behaviour.clone(),
                detail: open.clone(),
            })
        });
        misfits.collect()
    }

    pub fn lost(&self) -> Vec<EarlierBreak> {
        let lost = self.lost.iter().map(|lost| shown(&lost.label, &lost.was));
        lost.collect()
    }

    pub fn green(&self) -> Vec<EarlierBreak> {
        let green = self.entries.iter().filter(|entry| self.is_green(entry));
        green
            .filter_map(|entry| Some(shown(&entry.label, entry.result.as_ref()?)))
            .collect()
    }

    pub fn has_settled(&self) -> bool {
        self.entries.iter().any(|entry| entry.open.is_none())
    }

    /// The lines of the rules that need a status.
    pub fn open_rules(&self) -> Vec<String> {
        let open = self.rules.iter().filter(|rule| rule.open.is_some());
        open.map(RuleEntry::line).collect()
    }

    /// What was found about the rules, in the order of the plan. Call it before
    /// `finish`.
    pub fn take_rules(&mut self) -> Vec<RuleResult> {
        self.rules.drain(..).map(RuleEntry::into_result).collect()
    }

    pub fn finish(self) -> Vec<(BreakResult, Ruling)> {
        let rulings: Vec<Ruling> = self
            .entries
            .iter()
            .map(|entry| {
                entry
                    .result
                    .as_ref()
                    .map_or(Ruling::Stands, |result| self.ruling(result))
            })
            .collect();
        let results = self.entries.into_iter().map(Entry::into_result).zip(rulings);
        let lost = self.lost.into_iter().map(|lost| {
            let result = BreakResult {
                reason: Some("the test is gone, and no other one protects the behaviour".to_string()),
                checks: Vec::new(),
                output_tail: String::new(),
                ..lost.was
            };
            (result, Ruling::Lost)
        });
        results.chain(lost).collect()
    }
}

/// By file and name, else by the name alone when only one has it: a test that
/// moved is the same test.
fn position(tests: &[NewTest], brk: &BreakResult) -> Option<usize> {
    let file = brk.test_file.as_ref()?;
    let exact = tests
        .iter()
        .position(|test| test.file == *file && test.name == brk.test);
    exact.or_else(|| {
        let mut same = (0..tests.len()).filter(|at| tests[*at].name == brk.test);
        same.next().filter(|_| same.next().is_none())
    })
}

fn label(brk: &BreakResult) -> String {
    match &brk.test_file {
        Some(file) => NewTest {
            file: file.clone(),
            name: brk.test.clone(),
        }
        .label(),
        None => one_line(&brk.test),
    }
}

fn shown(label: &str, brk: &BreakResult) -> EarlierBreak {
    EarlierBreak {
        test: label.to_string(),
        behaviour: brk.behaviour.clone(),
        detail: format!(
            "file:\n{}old:\n{}new:\n{}",
            dynamic_fence(&brk.file),
            dynamic_fence(&brk.old),
            dynamic_fence(&brk.new)
        ),
    }
}

#[cfg(test)]
mod tests;
