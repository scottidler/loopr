//! The part of a Bundle summary about its last Review: what blocked the accept,
//! and what did not.

use std::fmt::Write;

use domain::{BreakOutcome, BreakResult, Review, RuleResult, RuleStatus, Verdict};

use crate::summary::markdown::{code, edit, inline};

pub(super) fn render(s: &mut String, review: &Review) {
    let verdict = match review.verdict {
        Verdict::Accept { .. } => "accept",
        Verdict::ChangeRequested { .. } => "change requested",
        Verdict::Reject { .. } => "reject",
    };
    s.push_str("## Review\n");
    let _ = writeln!(s, "**Verdict:** {verdict}, round {}", review.round);
    let _ = writeln!(s, "**Summary:** {}", inline(&review.summary));
    s.push('\n');
    breaks(s, &review.breaks);
    rules(s, &review.rules);
    if !review.breaks_notes.is_empty() {
        s.push_str("## What the breaks leave open\n");
        for note in &review.breaks_notes {
            let _ = writeln!(s, "- {}", inline(note));
        }
        s.push('\n');
    }
}

fn breaks(s: &mut String, breaks: &[BreakResult]) {
    if breaks.is_empty() {
        return;
    }
    let blocked: Vec<&BreakResult> = breaks.iter().filter(|brk| brk.blocking).collect();
    s.push_str("## Breaks of the new tests\n");
    let _ = writeln!(
        s,
        "{} blocked the accept, {} did not.\n",
        blocked.len(),
        breaks.len() - blocked.len()
    );
    s.push_str("### Blocked\n");
    if blocked.is_empty() {
        s.push_str("Nothing.\n");
    }
    for brk in blocked {
        weak(s, brk);
    }
    s.push('\n');

    let others = |outcome| {
        breaks
            .iter()
            .filter(move |brk| !brk.blocking && brk.outcome == outcome)
            .peekable()
    };
    let mut green = others(BreakOutcome::Weak);
    if green.peek().is_some() {
        s.push_str("### Did not block: weak\n");
        for brk in green {
            weak(s, brk);
            match &brk.withdrawn {
                Some(reason) => {
                    let _ = writeln!(s, "  Withdrawn by the reviewer: {}", inline(reason));
                }
                None => s.push_str("  Green for the first time in the last attempt, so nobody could answer it.\n"),
            }
        }
        s.push('\n');
    }
    let mut unclear = others(BreakOutcome::Unclear);
    if unclear.peek().is_some() {
        s.push_str("### Did not block: unclear\n");
        for brk in unclear {
            let reason = brk.reason.as_deref().unwrap_or("no reason recorded");
            let _ = writeln!(s, "- {}: {}", named(brk), inline(reason));
        }
        s.push('\n');
    }
    let mut caught = others(BreakOutcome::Caught);
    if caught.peek().is_some() {
        s.push_str("### Did not block: caught\n");
        for brk in caught {
            let _ = writeln!(s, "- {}", named(brk));
        }
        s.push('\n');
    }
}

fn named(brk: &BreakResult) -> String {
    match &brk.test_file {
        Some(file) => format!("{} in {}", code(&brk.test), code(file)),
        None => code(&brk.test),
    }
}

/// A test that no check noticed, with the edit.
fn weak(s: &mut String, brk: &BreakResult) {
    let _ = writeln!(s, "- {}: {}", named(brk), inline(&brk.behaviour));
    if let Some(reason) = &brk.reason {
        let _ = writeln!(s, "  {}", inline(reason));
    }
    let _ = writeln!(s, "  All checks pass with this edit of {}:", code(&brk.file));
    s.push_str(&edit(&brk.old, &brk.new));
}

fn rules(s: &mut String, rules: &[RuleResult]) {
    if rules.is_empty() {
        return;
    }
    s.push_str("## Goals and non-goals of the plan (never block)\n");
    for result in rules {
        let rule = &result.rule;
        let status = match result.status {
            Some(RuleStatus::Tested) => "tested",
            Some(RuleStatus::Untested) => "UNTESTED",
            Some(RuleStatus::NotTestable) => "not testable",
            None => "no answer",
        };
        let _ = writeln!(
            s,
            "- {status}: [{}] ({}) {}",
            rule.number,
            inline(&rule.heading),
            inline(&rule.text)
        );
        if !result.why.is_empty() {
            let _ = writeln!(s, "  {}", inline(&result.why));
        }
        let Some(proof) = &result.proof else { continue };
        match proof.outcome {
            BreakOutcome::Caught => {
                let _ = writeln!(s, "  {} fails when the rule is violated.", code(&proof.test));
            }
            BreakOutcome::Weak => {
                let _ = writeln!(
                    s,
                    "  {} and all checks pass with this edit of {}:",
                    code(&proof.test),
                    code(&proof.file)
                );
                s.push_str(&edit(&proof.old, &proof.new));
            }
            BreakOutcome::Unclear => {
                let reason = proof.reason.as_deref().unwrap_or("no reason recorded");
                let _ = writeln!(
                    s,
                    "  The edit for {} gave no answer: {}",
                    code(&proof.test),
                    inline(reason)
                );
            }
        }
    }
    s.push('\n');
}

#[cfg(test)]
mod tests;
