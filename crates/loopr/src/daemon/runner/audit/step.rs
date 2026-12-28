//! What the audit of a Plan does next, from the records, the config and the tip of its
//! branch alone. So a restart and a revival go on where the last write left it.

use agents::auditor::{AuditConfig, listed};
use context::indented;
use domain::{Audit, Direction, DirectionAnswer, RedCheck, Work, WorkStatus};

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
    Complete,
    Stall(String),
}

impl Step {
    /// It follows from something that blocks. A red check can have been an accident.
    pub(super) fn is_about_a_blocked_audit(&self) -> bool {
        match self {
            Self::Repair { .. } | Self::Ask(_) | Self::Stall(_) => true,
            Self::Build | Self::Begin { .. } | Self::BeginAgain(_) | Self::Complete => false,
        }
    }
}

/// `audits` are those of the Plan, the first round first, and `works` its Works.
pub(super) fn next_step(audits: &[Audit], works: &[Work], tip: &str, config: &AuditConfig) -> Step {
    if works.iter().any(|w| !w.status.is_terminal()) {
        return Step::Build;
    }
    let Some(last) = audits.last() else {
        return Step::Begin { round: 1 };
    };
    if last.outcome.is_none() {
        return Step::BeginAgain(last.clone());
    }
    if last.allows_completion_at(tip) {
        return Step::Complete;
    }
    // Nobody knows whether a finding is still there. A repair that was merged leads here.
    if last.head_commit != tip {
        return Step::Begin { round: last.round + 1 };
    }
    after_a_finding(audits, last, works, config)
}

/// Something in `last` blocks, and it is about the tip of the branch.
fn after_a_finding(audits: &[Audit], last: &Audit, works: &[Work], config: &AuditConfig) -> Step {
    let stall = |why: String| Step::Stall(why_it_stalls(&why, audits, last, works));
    let answer = waiting_answer(last, works);
    if let Some((_, answer)) = answer
        && let Some(why) = words_of_an_end(answer)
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
    if !config.next_round_is_paid(spent) {
        return stall(money_is_short(config, spent));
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

/// The Works of the Plan that repair an audit, merged or given up, in the order in which
/// they were ordered. The store lists them by their last change.
pub(super) fn repairs<'a>(audits: &[Audit], works: &'a [Work]) -> Vec<&'a Work> {
    let round = |work: &Work| audits.iter().find(|a| Some(&a.id) == work.fixes_audit.as_ref());
    let mut repairs: Vec<&Work> = works.iter().filter(|w| w.fixes_audit.is_some()).collect();
    repairs.sort_by_key(|work| (round(work).map(|audit| audit.round), work.direction));
    repairs
}

/// The last answer of the Director about `audit`, with its place, while nothing has come of
/// it. Not one that is void, because something else is open now.
fn waiting_answer<'a>(audit: &'a Audit, works: &[Work]) -> Option<(usize, &'a Direction)> {
    let at = audit.directions.len().checked_sub(1)?;
    let is_used = |w: &Work| w.fixes_audit.as_ref() == Some(&audit.id) && w.direction == Some(at);
    let answer = &audit.directions[at];
    (!works.iter().any(is_used) && is_about_what_is_open(answer, audit)).then_some((at, answer))
}

fn is_about_what_is_open(answer: &Direction, audit: &Audit) -> bool {
    let findings = audit.numbered_open_findings().map(|(number, _)| number);
    let red: Vec<RedCheck> = audit.red_checks().map(RedCheck::from).collect();
    // The config can have them in another order now.
    let same_checks = red.len() == answer.red_checks.len() && red.iter().all(|c| answer.red_checks.contains(c));
    findings.eq(answer.findings.iter().copied()) && same_checks
}

/// Why the Plan stalls with this answer. `None` when it orders a repair.
fn words_of_an_end(direction: &Direction) -> Option<String> {
    let (says, question) = match &direction.answer {
        DirectionAnswer::Repair { .. } => return None,
        DirectionAnswer::Design { question } => ("the Director says that the plan is the cause", Some(question)),
        DirectionAnswer::GiveUp => ("the Director has given up", None),
    };
    let mut words = format!(
        "{says}. Why the last repair has failed:\n{}",
        indented(&direction.cause)
    );
    if let Some(question) = question {
        words.push_str(&format!("\nIts question to you:\n{}", indented(question)));
    }
    Some(words)
}

fn money_is_short(config: &AuditConfig, spent: u64) -> String {
    format!(
        "no money is left for another repair: the audits have cost ${:.2} of `audit.max-cost-usd`, which is ${}, and \
         ${} of it have to be there for the audit after a repair (`audit.next-round-cost-usd`). With a higher \
         `audit.max-cost-usd` and a restart of the daemon, a revival goes on",
        spent as f64 / 1_000_000.0,
        config.max_cost_usd,
        config.next_round_cost_usd
    )
}

/// `why`, what is open in `last`, and what the operator can do.
pub(super) fn why_it_stalls(why: &str, audits: &[Audit], last: &Audit, works: &[Work]) -> String {
    let mut reason = format!(
        "{why}\nThe last audit ({}, round {}) of commit {} has blocking findings that are still open:",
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
        "\n{after} a repair by hand on the branch of the Plan, `loopr plan override {} --to active` goes on\n\
         Or change the plan, and create a new Plan from it",
        last.plan_id
    ));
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

#[cfg(test)]
mod tests;
