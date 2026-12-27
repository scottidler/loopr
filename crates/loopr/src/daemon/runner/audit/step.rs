//! What the audit of a Plan does next, from the records and the tip of its branch
//! alone. So a restart and a revival go on where the last write left it.

use agents::auditor::listed;
use domain::{Audit, Work};

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Step {
    /// A Work is open, for example a fix. The Plan goes back to `Active`.
    Build,
    /// Begin the audit of this round.
    Begin {
        round: u32,
    },
    /// The last audit was cut short.
    BeginAgain(Audit),
    /// Order the Work that fixes what this audit has found.
    Fix(Audit),
    Complete,
    Stall(String),
}

/// `audits` are those of the Plan, the first round first, and `works` its Works.
pub(super) fn next_step(audits: &[Audit], works: &[Work], tip: &str, max_rounds: u32) -> Step {
    if works.iter().any(|w| !w.status.is_terminal()) {
        return Step::Build;
    }
    let Some(last) = audits.last() else {
        return Step::Begin { round: 1 };
    };
    let next_round = Step::Begin { round: last.round + 1 };
    if last.outcome.is_none() {
        return Step::BeginAgain(last.clone());
    }
    if last.allows_completion_at(tip) {
        return Step::Complete;
    }
    // Nothing is open, but the branch has moved, or a fix is there to look at.
    if !last.is_blocked() || is_fixed_by_any(last, works) {
        return next_round;
    }
    if last.round < max_rounds {
        return Step::Fix(last.clone());
    }
    // Loopr orders no fix after the last round, so somebody else changed the branch.
    if last.head_commit != tip {
        return next_round;
    }
    Step::Stall(why_it_stalls(audits, last, works))
}

fn is_fixed_by_any(audit: &Audit, works: &[Work]) -> bool {
    works.iter().any(|w| w.fixes_audit.as_ref() == Some(&audit.id))
}

fn why_it_stalls(audits: &[Audit], last: &Audit, works: &[Work]) -> String {
    let mut reason = format!(
        "the last audit ({}, round {}) of commit {} has blocking findings that are still open:",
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
    reason.push_str(&format!(
        "\n`loopr plan override {} --to active` goes on, also after a repair on the branch of the Plan",
        last.plan_id
    ));
    if let Some(fixed) = audits.iter().rev().find(|a| is_fixed_by_any(a, works)) {
        reason.push_str(&format!("\nThe commit before the last fix is {}", fixed.head_commit));
    }
    reason
}

#[cfg(test)]
mod tests;
