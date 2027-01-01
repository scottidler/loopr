//! The changes to the text of a Plan as a person reads them: `summary.md`, `loopr show`, the
//! trace and the reason of a stall take their words from here.

use std::fmt::Write;

use context::{lines, one_line};
use domain::{AmendedBy, Amendment, AmendmentCheck, AmendmentStanding, AppliedBy, Audit, Change, Plan, ReviewerCheck};
use ipc::ShownAmendment;

use crate::summary::markdown::{block, edit, inline};

/// All of `plan`, the newest first. `audits` are those of the Plan, the first round first, or
/// `None` when they cannot be read. `tip` is as for [`Plan::standing_of`].
pub fn shown(plan: &Plan, audits: Option<&[Audit]>, tip: Option<&str>) -> Vec<ShownAmendment> {
    let newest_first = plan.amendments.iter().enumerate().rev();
    let all = newest_first.map(|(at, amendment)| {
        let is_applied = amendment.applied_at.is_some();
        let standing = match audits {
            None if !is_applied => None,
            audits => Some(plan.standing_of(amendment, audits.unwrap_or_default(), tip)),
        };
        shown_one(at + 1, amendment, standing)
    });
    all.collect()
}

fn shown_one(number: usize, amendment: &Amendment, standing: Option<AmendmentStanding>) -> ShownAmendment {
    let whole = |words: &str| lines(words).collect::<Vec<_>>().join("\n");
    let changes = amendment.changes.iter().map(|change| Change {
        item: change.item,
        was: whole(&change.was),
        now: whole(&change.now),
    });
    let state = match (standing, amendment.applied_by) {
        (Some(AmendmentStanding::Applied), Some(AppliedBy::Author)) => "applied by the author".to_string(),
        (Some(AmendmentStanding::Applied), _) => {
            "applied by loopr: everybody who checks a change said that the plan keeps its promises".to_string()
        }
        (None, _) => "not applied. The audits cannot be read, so nobody knows whether it still waits".to_string(),
        (Some(AmendmentStanding::Waiting), _) => format!("waits for you: {}", why_it_waits(amendment)),
        (Some(AmendmentStanding::Void(why)), _) => format!("void: {why}"),
    };
    ShownAmendment {
        number,
        state,
        by: match amendment.by {
            AmendedBy::Director => "the Director",
            AmendedBy::Author => "the author",
        }
        .to_string(),
        changes: changes.collect(),
        proof: whole(&amendment.proof),
        checks: amendment.checks.iter().map(checked).collect(),
    }
}

/// Why loopr has not applied a change that waits.
pub(crate) fn why_it_waits(amendment: &Amendment) -> String {
    if !amendment.protected.is_empty() {
        let items = numbers(&amendment.protected);
        return format!("only you can change {items}, because the plan promises or records something there");
    }
    if amendment.has_an_objection() {
        return "a reviewer says that the plan does not keep its promises with it".to_string();
    }
    let agrees = |check: &ReviewerCheck| check.check == AmendmentCheck::Keeps;
    if !amendment.checks.is_empty() && amendment.checks.iter().all(agrees) {
        return "everybody who was asked agrees, and after their answers less than `audit.next-round-cost-usd` is left \
                for the round that it would begin. With a higher `audit.max-cost-usd` and a restart of the daemon, a \
                revival of the Plan applies it, and nobody is asked again"
            .to_string();
    }
    if !amendment.checks.is_empty() {
        return "not everybody who checks a change gave an answer. A revival of the Plan asks again".to_string();
    }
    "`audit.max-amendments` allows loopr no other change by itself".to_string()
}

/// The command that gives `plan` the author's own words, as the daemon takes it now.
pub(crate) fn own_words_command(plan: &Plan) -> String {
    let after = plan
        .newest_applied()
        .map_or(String::new(), |number| format!(" --after {number}"));
    format!("loopr plan amend {} --doc <path>{after} --reason \"...\"", plan.id)
}

/// "[2], [5]".
pub(crate) fn numbers(items: &[usize]) -> String {
    let items: Vec<String> = items.iter().map(|item| format!("[{item}]")).collect();
    items.join(", ")
}

/// What one reviewer said, on one line.
pub(crate) fn checked(check: &ReviewerCheck) -> String {
    let says = match &check.check {
        AmendmentCheck::Keeps => "the plan keeps its promises".to_string(),
        AmendmentCheck::Changes { items, why } => {
            format!("the plan does not keep {}: {}", numbers(items), one_line(why))
        }
        AmendmentCheck::NoAnswer { why } => format!("no answer that counts: {}", one_line(why)),
        AmendmentCheck::NotAsked { why } => format!("not asked: {}", one_line(why)),
    };
    format!("{}: {says}", one_line(&check.model))
}

/// The section of the summary of a Plan. Nothing without a change.
pub(super) fn render(s: &mut String, amendments: &[ShownAmendment]) {
    if amendments.is_empty() {
        return;
    }
    s.push_str("## Changes to the plan\nThe newest first. The plan below has the words of each applied one.\n");
    for amendment in amendments {
        let _ = writeln!(
            s,
            "\n### Change {}, by {}\n\n**State:** {}",
            amendment.number,
            amendment.by,
            inline(&amendment.state)
        );
        for change in &amendment.changes {
            let _ = writeln!(s, "\n- Item {}:\n\n{}", change.item, edit(&change.was, &change.now));
        }
        let _ = writeln!(
            s,
            "What shows that the plan could not stay:\n\n{}",
            block(&amendment.proof)
        );
        for check in &amendment.checks {
            let _ = writeln!(s, "- {}", inline(check));
        }
    }
    s.push('\n');
}

/// The words of item `number` as the plan has them now. `stored` is a copy of them from an
/// earlier time. An item that got new words since says so.
pub(super) fn current(plan: &Plan, number: usize, stored: &str) -> String {
    let changes = plan.applied_amendments().flat_map(|a| &a.changes);
    match changes.filter(|change| change.item == number).last() {
        Some(change) => format!("{} (changed since the build)", change.now),
        None => stored.to_string(),
    }
}

/// `plan` with the words of today in its list of background items, for a reader.
pub fn with_current_background(mut plan: Plan) -> Plan {
    if let Some(mut background) = plan.background.take() {
        let changes: Vec<Change> = plan.applied_amendments().flat_map(|a| a.changes.clone()).collect();
        for item in &mut background {
            item.text = current(&plan, item.number, &item.text);
            for above in &mut item.context {
                // In their order: an item can have changed twice.
                for change in &changes {
                    if change.was == *above {
                        change.now.clone_into(above);
                    }
                }
            }
        }
        plan.background = Some(background);
    }
    plan
}

#[cfg(test)]
mod tests;
