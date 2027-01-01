//! What the audit of a Plan does next, from the records, the config and the tip of its
//! branch alone. So a restart and a revival go on where the last write left it.

use std::collections::BTreeSet;

use agents::auditor::{AuditConfig, listed};
use agents::tests_asked_back;
use context::indented;
use decomposer::amendment::{apply, protected};
use domain::{
    AmendedBy, Amendment, AppliedBy, Audit, Direction, DirectionAnswer, Plan, ProposedChange, SourceDoc, Work,
    WorkStatus, repairs,
};

use self::named::named_findings;
use super::is_skipped;
use super::repeat::changes_seen;
use crate::summary::amendment::{checked, numbers, why_it_waits};

/// The Director can write words that leave no place for a test, and its review asks each one
/// back that a repair removes.
const NO_TEST_IS_REMOVED: &str = "No repair of loopr removes a test. When one holds the code to the old words, \
                                  remove it on the branch of the Plan yourself";

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Step {
    /// A Work is open, for example a repair. The Plan goes back to `Active`.
    Build,
    /// Begin the audit of this round.
    Begin {
        round: u32,
    },
    /// The last audit was cut short.
    BeginAgain(Audit),
    /// Order the Work that repairs what this audit has found. `direction` is the answer of
    /// the Director that orders it, as its place in `Audit.directions`. The first repair of
    /// a Plan has none.
    Repair {
        audit: Audit,
        direction: Option<usize>,
    },
    /// Ask the Director what follows a repair that failed.
    Ask(Audit),
    /// The Director has given the plan new words, in its last answer about this audit.
    /// `waits`: save the change for the author. Otherwise ask whoever checks a change, and
    /// apply it when all of them agree.
    Amend {
        audit: Audit,
        amendment: Amendment,
        waits: bool,
    },
    Complete,
    Stall(String),
}

impl Step {
    /// It follows from something that blocks. A red check can have been an accident.
    pub(super) fn is_about_a_blocked_audit(&self) -> bool {
        match self {
            Self::Repair { .. } | Self::Ask(_) | Self::Amend { .. } | Self::Stall(_) => true,
            Self::Build | Self::Begin { .. } | Self::BeginAgain(_) | Self::Complete => false,
        }
    }
}

/// `audits` are those of the Plan, the first round first, and `works` its Works.
pub(super) fn next_step(plan: &Plan, audits: &[Audit], works: &[Work], tip: &str, config: &AuditConfig) -> Step {
    if works.iter().any(|w| !w.status.is_terminal()) {
        return Step::Build;
    }
    let Some(last) = audits.last() else {
        return Step::Begin { round: 1 };
    };
    let has_an_unseen_change = plan.applied_amendments().count() > changes_seen(audits);
    if has_an_unseen_change && nobody_would_look(audits, last, config) {
        return Step::Stall(words_of_an_unseen_change(plan, audits));
    }
    if last.outcome.is_none() {
        return Step::BeginAgain(last.clone());
    }
    // Before anybody asks whether the audit allows completion: it is about the old words.
    if has_an_unseen_change {
        return Step::Begin { round: last.round + 1 };
    }
    if last.allows_completion_at(tip) {
        return Step::Complete;
    }
    // Nobody knows whether a finding is still there. A repair that was merged leads here.
    if last.head_commit != tip {
        return Step::Begin { round: last.round + 1 };
    }
    after_a_finding(plan, audits, last, works, config)
}

/// Whether the round that is next, or that goes on, would be skipped.
fn nobody_would_look(audits: &[Audit], last: &Audit, config: &AuditConfig) -> bool {
    match last.outcome {
        Some(_) => is_skipped(config, None, Some(last)),
        None => is_skipped(config, Some(last), audits.iter().rfind(|a| a.id != last.id)),
    }
}

/// A Plan does not complete with words that no reviewer has compared with the branch.
fn words_of_an_unseen_change(plan: &Plan, audits: &[Audit]) -> String {
    let unseen = plan.applied_amendments().skip(changes_seen(audits));
    let items: BTreeSet<usize> = unseen.flat_map(Amendment::items).collect();
    let items: Vec<usize> = items.into_iter().collect();
    format!(
        "{} got new words, and nobody has compared them with the branch. `audit.enabled` is false, so nobody would, \
         and a Plan does not complete without that look. Set `audit.enabled: true` and restart the daemon. Then \
         `loopr plan override {} --to active` goes on with another round of the audit",
        numbers(&items),
        plan.id
    )
}

/// Something in `last` blocks, and it is about the tip of the branch.
fn after_a_finding(plan: &Plan, audits: &[Audit], last: &Audit, works: &[Work], config: &AuditConfig) -> Step {
    let stall = |why: String| Step::Stall(why_it_stalls(&why, plan, audits, last, works));
    let answer = waiting_answer(last, works);
    if let Some((at, answer)) = answer
        && let Some(step) = with_a_change(plan, audits, last, at, answer, config)
    {
        return step.unwrap_or_else(stall);
    }
    if let Some((_, answer)) = answer
        && let Some(why) = words_of_an_end(answer, audits)
    {
        return stall(why);
    }
    let repairs = repairs(audits, works).len();
    if repairs >= config.max_repairs as usize {
        return stall(match config.max_repairs {
            0 => "loopr repairs nothing, because `audit.max-repairs` is 0".to_string(),
            max => format!("no repair is left: `audit.max-repairs` is {max}, and {repairs} were ordered"),
        });
    }
    let spent = audits.iter().map(Audit::spent_micros).sum();
    if !config.next_round_is_paid(last, spent) {
        return stall(money_is_short(config, last, spent));
    }
    match answer {
        Some((at, _)) => Step::Repair {
            audit: last.clone(),
            direction: Some(at),
        },
        None if repairs > 0 => Step::Ask(last.clone()),
        None => Step::Repair {
            audit: last.clone(),
            direction: None,
        },
    }
}

/// What follows an answer that gives the plan new words. `None` for any other answer, and the
/// error is why the Plan stalls with this one.
///
/// Nobody is asked about a change that waits for the author anyway.
fn with_a_change(
    plan: &Plan,
    audits: &[Audit],
    last: &Audit,
    at: usize,
    direction: &Direction,
    config: &AuditConfig,
) -> Option<Result<Step, String>> {
    let (DirectionAnswer::Design { changes, proof, .. }, Some(doc)) = (&direction.answer, &plan.doc) else {
        return None;
    };
    if changes.is_empty() {
        return None;
    }
    // Also when it is saved already: an older daemon can have read the plan in another way.
    let mut amendment = match written(plan, doc, last, at, changes, proof) {
        Ok(amendment) => amendment,
        Err(fault) => return Some(Err(words_of_a_fault(direction, audits, changes, proof, &fault))),
    };
    let known = plan.amendments.iter().find(|a| a.is_from(&last.id, at));
    if let Some(known) = known {
        amendment.checks.clone_from(&known.checks);
    }
    let by_loopr = plan
        .applied_amendments()
        .filter(|a| a.applied_by == Some(AppliedBy::Loopr));
    let none_is_left = by_loopr.count() >= config.max_amendments.unwrap_or_default() as usize;
    let waits = !amendment.protected.is_empty() || none_is_left || amendment.has_an_objection();
    Some(if waits && known.is_some() {
        Err(words_of_a_change(direction, &amendment, plan, audits))
    } else {
        Ok(Step::Amend {
            audit: last.clone(),
            amendment,
            waits,
        })
    })
}

/// The amendment of the answer at `at` in `last.directions`, or why the plan cannot take it.
fn written(
    plan: &Plan,
    doc: &SourceDoc,
    last: &Audit,
    at: usize,
    changes: &[ProposedChange],
    proof: &str,
) -> Result<Amendment, String> {
    let applied = apply(&plan.goal, &doc.repo, changes).map_err(|fault| fault.to_string())?;
    let items: Vec<usize> = applied.changes.iter().map(|change| change.item).collect();
    Ok(Amendment {
        protected: protected(&plan.goal, &doc.repo, &items),
        changes: applied.changes,
        proof: proof.to_string(),
        by: AmendedBy::Director,
        audit: Some(last.id.clone()),
        direction: Some(at),
        tip: Some(last.head_commit.clone()),
        after: plan.applied_amendments().count(),
        checks: Vec::new(),
        applied_at: None,
        applied_by: None,
    })
}

/// Why the Plan stalls with `amendment`, which came from `direction`.
pub(super) fn words_of_a_change(direction: &Direction, amendment: &Amendment, plan: &Plan, audits: &[Audit]) -> String {
    let number = plan.number_of(amendment);
    let mut words = words_of_an_end(direction, audits).unwrap_or_default();
    words.push_str("\nIt gives the plan new words:");
    for change in &amendment.changes {
        words.push_str(&format!(
            "\n[{0}] was:\n{1}\n[{0}] would be:\n{2}",
            change.item,
            indented(&change.was),
            indented(&change.now)
        ));
    }
    words.push_str(&format!(
        "\nIts proof:\n{}\nThis is change {number}, and it waits for you: {}.",
        indented(&amendment.proof),
        why_it_waits(amendment)
    ));
    for check in &amendment.checks {
        words.push_str(&format!("\n- {}", checked(check)));
    }
    words.push_str(&format!(
        "\n`loopr plan amend {0} --accept {number}` applies it, and after that `loopr plan override {0} --to active` goes on. \
         {NO_TEST_IS_REMOVED}",
        plan.id
    ));
    words
}

/// The Director's own words, because nothing could say what the items are afterwards.
fn words_of_a_fault(
    direction: &Direction,
    audits: &[Audit],
    changes: &[ProposedChange],
    proof: &str,
    fault: &str,
) -> String {
    let mut words = words_of_an_end(direction, audits).unwrap_or_default();
    words.push_str("\nIt gives the plan new words:");
    for change in changes {
        words.push_str(&format!("\n[{}] would be:\n{}", change.item, indented(&change.text)));
    }
    words.push_str(&format!(
        "\nIts proof:\n{}\nThe plan cannot take this change:\n{}",
        indented(proof),
        indented(fault)
    ));
    words
}

/// The last answer of the Director about `audit`, with its place, while nothing has come of
/// it. Not one that is void, because something else is open now.
fn waiting_answer<'a>(audit: &'a Audit, works: &[Work]) -> Option<(usize, &'a Direction)> {
    let at = audit.directions.len().checked_sub(1)?;
    let is_used = |w: &Work| w.fixes_audit.as_ref() == Some(&audit.id) && w.direction == Some(at);
    let answer = &audit.directions[at];
    (!works.iter().any(is_used) && answer.is_about_what_is_open(audit)).then_some((at, answer))
}

/// Why the Plan stalls with this answer. `None` when it orders a repair.
fn words_of_an_end(direction: &Direction, audits: &[Audit]) -> Option<String> {
    let (says, question) = match &direction.answer {
        DirectionAnswer::Repair { .. } => return None,
        DirectionAnswer::Design { question, .. } => ("the Director says that the plan is the cause", Some(question)),
        DirectionAnswer::GiveUp => ("the Director has given up", None),
    };
    let mut words = format!(
        "{says}. Why the last repair has failed:\n{}",
        indented(&direction.cause)
    );
    if let Some(question) = question {
        words.push_str(&format!("\nIts question to you:\n{}", indented(question)));
    }
    words.push_str(&named_findings(direction, audits));
    Some(words)
}

fn money_is_short(config: &AuditConfig, last: &Audit, spent: u64) -> String {
    format!(
        "no money is left for another repair: the audits have cost ${:.2} of {}, and \
         ${} of it have to be there for the audit after a repair (`audit.next-round-cost-usd`). With a higher \
         `audit.max-cost-usd` and a restart of the daemon, a revival goes on",
        spent as f64 / 1_000_000.0,
        config.limit_in_words(last),
        config.next_round_cost_usd
    )
}

/// `why`, what is open in `last`, and what the operator can do.
pub(super) fn why_it_stalls(why: &str, plan: &Plan, audits: &[Audit], last: &Audit, works: &[Work]) -> String {
    let gone = tests_of_the_old_words(plan, audits, works);
    // Also with another change that waits.
    let is_said = gone.is_some() || why.contains(NO_TEST_IS_REMOVED);
    let changed = words_of_the_last_change(plan, audits, last, is_said).unwrap_or_default();
    let gone = gone.unwrap_or_default();
    let mut reason = format!(
        "{why}{changed}{gone}\nThe last audit ({}, round {}) of commit {} has blocking findings that are still open:",
        last.id, last.round, last.head_commit
    );
    let open: Vec<_> = last.numbered_open_findings().collect();
    if !open.is_empty() {
        reason.push_str(&format!("\n{}", listed(&open)));
    }
    for check in last.red_checks() {
        reason.push_str(&format!(
            "\n- the configured check `{}` ended with exit {}. It cannot be overruled",
            check.command, check.exit_code
        ));
    }
    if !open.is_empty() {
        reason.push_str(&format!(
            "\n`loopr audit dismiss {} <finding> --reason \"...\"` overrules the one with that number",
            last.id
        ));
    }
    let after = if open.is_empty() { "After" } else { "After that, or after" };
    reason.push_str(&format!(
        "\n{after} a repair by hand on the branch of the Plan, `loopr plan override {} --to active` goes on",
        plan.id
    ));
    if plan.doc.is_some() {
        reason.push_str(&format!(
            "\nOr give the plan your own words: change them in a copy of its text, and \
             `loopr plan amend {} --doc <path> --reason \"...\"` reads it, before the same command",
            plan.id
        ));
    }
    reason.push_str("\nOr change the plan, and create a new Plan from it");
    let is_merged = |w: &&&Work| w.status == WorkStatus::Done;
    let merged = repairs(audits, works)
        .iter()
        .rfind(is_merged)
        .and_then(|w| w.fixes_audit.clone());
    if let Some(before) = audits.iter().find(|a| Some(&a.id) == merged.as_ref()) {
        reason.push_str(&format!(
            "\nThe commit before the last repair is {}",
            before.head_commit
        ));
    }
    reason
}

/// The plan that `last` looked at is not the one that was built. `is_said`: the stall says
/// already what to do about a test of the old words.
fn words_of_the_last_change(plan: &Plan, audits: &[Audit], last: &Audit, is_said: bool) -> Option<String> {
    let newest = plan.applied_amendments().take(last.amendments).last()?;
    let round = audits.iter().find(|a| a.amendments == last.amendments)?.round;
    let by = match newest.by {
        AmendedBy::Director => "in the words of the Director",
        AmendedBy::Author => "in your words",
    };
    let about_tests = if is_said { String::new() } else { format!(". {NO_TEST_IS_REMOVED}") };
    Some(format!(
        "\nThe plan was changed before round {round}: {}, {by}. `loopr show {}` has the old and the new \
         ones{about_tests}",
        numbers(&newest.items()),
        plan.id
    ))
}

/// The last repair was given up, and its review had asked for tests back that it removed.
/// After a change to the plan, such a test can hold the code to the old words. Loopr removes
/// none, so somebody has to know about it.
fn tests_of_the_old_words(plan: &Plan, audits: &[Audit], works: &[Work]) -> Option<String> {
    let repair = repairs(audits, works).pop()?;
    let is_given_up = matches!(repair.status, WorkStatus::Abandoned | WorkStatus::Superseded);
    let its_audit = audits.iter().find(|a| Some(&a.id) == repair.fixes_audit.as_ref())?;
    let reasons = repair.failed_attempts.iter().map(|attempt| attempt.reason.as_str());
    let tests: BTreeSet<&str> = reasons.flat_map(tests_asked_back).collect();
    let changes: Vec<_> = plan.applied_amendments().take(its_audit.amendments).collect();
    if !is_given_up || tests.is_empty() || changes.is_empty() {
        return None;
    }
    let mut words = format!(
        "\nThe repair {} removed these tests, and its review asked for them back, because no repair may remove a test:",
        repair.id
    );
    for test in tests {
        words.push_str(&format!("\n- {}", context::one_line(test)));
    }
    words.push_str("\nThey can hold the code to words that the plan does not have any more:");
    for change in changes.into_iter().flat_map(|amendment| &amendment.changes) {
        words.push_str(&format!(
            "\n[{0}] was:\n{1}\n[{0}] is now:\n{2}",
            change.item,
            indented(&change.was),
            indented(&change.now)
        ));
    }
    words.push_str("\nWhen they do, remove them on the branch of the Plan yourself");
    Some(words)
}

mod named;
#[cfg(test)]
mod tests;
