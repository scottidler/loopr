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
    breaks(s, review);
    rules(s, &review.rules);
    if !review.breaks_notes.is_empty() {
        s.push_str("## What the breaks leave open\n");
        for note in &review.breaks_notes {
            let _ = writeln!(s, "- {}", inline(note));
        }
        s.push('\n');
    }
}

fn breaks(s: &mut String, review: &Review) {
    if review.breaks.is_empty() {
        return;
    }
    let that = |blocked: Option<bool>| -> Vec<&BreakResult> {
        let breaks = review.breaks.iter();
        breaks.filter(|brk| review.blocked(brk) == blocked).collect()
    };
    let (blocked, did_not, not_known) = (that(Some(true)), that(Some(false)), that(None));
    s.push_str("## Breaks of the new tests\n");
    let _ = write!(s, "{} blocked the accept, {} did not", blocked.len(), did_not.len());
    if !not_known.is_empty() {
        let _ = write!(s, ", and of {} it is not known", not_known.len());
    }
    s.push_str(".\n\n");
    s.push_str("### Blocked\n");
    if blocked.is_empty() {
        s.push_str("Nothing.\n");
    }
    for brk in blocked {
        weak(s, brk);
    }
    s.push('\n');

    if !not_known.is_empty() {
        s.push_str("### Not known whether it blocked\n");
        s.push_str("This review is from before loopr stored it. At least one of the weak tests did.\n");
        for brk in not_known {
            weak(s, brk);
        }
        s.push('\n');
    }

    let others = |outcome| did_not.iter().filter(move |brk| brk.outcome == outcome).peekable();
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
    s.push_str(
        "This is about the tests that this Bundle adds. UNTESTED is no gap in the merged branch: another Work can have \
         the test. The final audit looks at the branch.\n\n",
    );
    for result in rules {
        let rule = &result.rule;
        let is_shown = result.proof.as_ref().is_some_and(|p| p.outcome == BreakOutcome::Caught);
        let status = match result.status {
            Some(RuleStatus::Tested) if is_shown => "tested",
            Some(RuleStatus::Untested) => "UNTESTED",
            Some(RuleStatus::NotTestable) => "not testable",
            Some(RuleStatus::Tested) | None => "not known",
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
        let Some(proof) = &result.proof else {
            if result.status == Some(RuleStatus::Tested) {
                s.push_str("  The reviewer calls it tested, and no edit has shown it.\n");
            }
            continue;
        };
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
