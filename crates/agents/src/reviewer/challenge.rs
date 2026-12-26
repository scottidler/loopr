//! The step between an accept and its Review: can the tests of the Bundle fail,
//! and which goals and non-goals of the plan have one? It turns an accept into `ChangeRequested` or leaves it one.

use std::collections::BTreeSet;
use std::path::Path;

use context::{BreaksRequest, ContextBuilder, dynamic_fence, one_line};
use domain::{BreakOutcome, BreakResult, Bundle, ReviewIssue, RuleResult, RuleStatus, Severity, Verdict, Work};
use llm::LlmClient;
use store::{BundleUpdateSink, CheckRunSink, ReviewSink, WorkHistory};
use tracing::{info, instrument, warn};

use super::breaks::{
    AskError, Asker, Breaks, BreaksError, Earlier, NewTests, Round, Ruling, break_tests, new_tests, sources,
};
use super::{REJECTION_REASONS_CAP, ReviewerDeps, ReviewerError, cap_str};

/// Bytes of one edit in an issue. The Review has all of it.
const SHOWN_EDIT_CAP: usize = 4096;
/// Bytes of a text of the reviewer that a summary or a list of names quotes.
const QUOTED_CAP: usize = 300;

pub(super) struct Challenged {
    pub(super) verdict: Verdict,
    pub(super) breaks: Vec<BreakResult>,
    /// What the breaks leave open, or why none ran.
    pub(super) notes: Vec<String>,
    /// Never a reason for the verdict.
    pub(super) rules: Vec<RuleResult>,
}

impl Challenged {
    fn unchallenged(verdict: Verdict, why: Option<&str>) -> Self {
        let notes = why.map(|why| format!("no break was applied, because {why}"));
        Self {
            verdict,
            breaks: Vec::new(),
            notes: notes.into_iter().collect(),
            rules: Vec::new(),
        }
    }
}

/// `review` is the message that the verdict answers, and `breaks` what began on
/// the checkout after its checks passed.
#[instrument(level = "debug", skip_all, fields(bundle_id = %bundle.id, last_attempt = deps.last_attempt), err)]
pub(super) async fn challenge<L, S, C>(
    deps: &ReviewerDeps<L, S, C>,
    bundle: &Bundle,
    work: &Work,
    review: &str,
    breaks: Option<Result<Breaks<'_>, BreaksError>>,
    verdict: Verdict,
) -> Result<Challenged, ReviewerError>
where
    L: LlmClient,
    S: BundleUpdateSink + CheckRunSink + ReviewSink + WorkHistory,
    C: ContextBuilder,
{
    let Verdict::Accept { summary, evidence } = verdict else {
        return Ok(Challenged::unchallenged(verdict, None));
    };
    let accept = |summary| Verdict::Accept { summary, evidence };
    let (base, head) = match (&bundle.base_commit, &bundle.head_commit) {
        (Some(base), Some(head)) => (base, head),
        (_, None) => {
            return Ok(Challenged::unchallenged(
                accept(summary),
                Some("the Bundle has no commit"),
            ));
        }
        (None, _) => {
            let why = "the Bundle does not say which commit it started from";
            return Ok(Challenged::unchallenged(accept(summary), Some(why)));
        }
    };
    let Some(breaks) = breaks else {
        let why = "`check-commands` is empty";
        return Ok(Challenged::unchallenged(accept(summary), Some(why)));
    };

    let tests = new_tests(&deps.target, base, head).await?;
    let reviews = deps.store.list_reviews_by_work(&work.id).await;
    let earlier = Earlier::new(&reviews.map_err(ReviewerError::History)?, &bundle.id);
    let nothing = "the Bundle adds no test, no earlier review left a break for it, and the Work owns no goal or \
                   non-goal of the plan";
    if tests.is_empty() && earlier.is_empty() && work.rules.is_empty() {
        return Ok(Challenged::unchallenged(accept(summary), Some(nothing)));
    }
    let mut breaks = breaks?;
    let mut round = Round::start(&tests, &earlier, &mut breaks).await?;
    round.add_rules(&work.rules, &earlier, &mut breaks).await;
    if round.is_empty() {
        return Ok(Challenged::unchallenged(accept(summary), Some(nothing)));
    }
    if !round.is_settled() {
        ask(deps, work, (base, head), review, &tests, &mut round, &mut breaks).await?;
    }

    let rules = round.take_rules();
    let untested: Vec<&RuleResult> = rules
        .iter()
        .filter(|r| r.status == Some(RuleStatus::Untested))
        .collect();
    let mut ruled = round.finish();
    let blocks = |ruling| match ruling {
        Ruling::Stands => false,
        Ruling::Weak => !deps.last_attempt,
        Ruling::StillWeak | Ruling::Lost => true,
    };
    for (result, ruling) in &mut ruled {
        result.blocking = Some(blocks(*ruling));
    }
    let weak: Vec<&(BreakResult, Ruling)> = ruled.iter().filter(|(r, _)| r.blocking == Some(true)).collect();
    info!(
        bundle_id = %bundle.id,
        work_id = %work.id,
        breaks = ruled.len(),
        blocking = weak.len(),
        rules = rules.len(),
        untested_rules = untested.len(),
        "reviewer: breaks done"
    );
    let verdict = if weak.is_empty() {
        accept(accepted(&summary, &ruled))
    } else {
        warn!(
            weak = weak.len(),
            "reviewer: weak tests turn the accept into ChangeRequested"
        );
        Verdict::ChangeRequested {
            summary: format!(
                "Reviewer accepted, but {} of {} behaviours that new tests are about have no test that can fail. \
                 The review named no other defect. LLM summary: {summary}",
                weak.len(),
                ruled.len()
            ),
            reasons: issues(&deps.checkout_path, &weak, &untested),
        }
    };
    Ok(Challenged {
        verdict,
        breaks: ruled.into_iter().map(|(result, _)| result).collect(),
        notes: tests.note().into_iter().collect(),
        rules,
    })
}

/// Ask the reviewer for what `round` has no answer to.
async fn ask<L, S, C>(
    deps: &ReviewerDeps<L, S, C>,
    work: &Work,
    (base, head): (&str, &str),
    review: &str,
    tests: &NewTests,
    round: &mut Round<'_>,
    breaks: &mut Breaks<'_>,
) -> Result<(), ReviewerError>
where
    L: LlmClient,
    S: BundleUpdateSink + CheckRunSink + ReviewSink + WorkHistory,
    C: ContextBuilder,
{
    let works = deps.store.list_works_by_plan(&work.parent_id).await;
    let works = works.map_err(ReviewerError::History)?;
    let sources = sources(&deps.target, base, head, &works, deps.config.diff_byte_cap).await?;
    let request = deps.context.build_for_breaks(&BreaksRequest {
        review,
        tests: &round.open_tests(),
        unlisted: &tests.unlisted,
        sources: &sources.others,
        own_sources: &sources.own,
        left_out: &sources.left_out,
        misfits: &round.misfits(),
        lost: &round.lost(),
        green: &round.green(),
        others_settled: round.has_settled(),
        rules: &round.open_rules(),
    })?;
    let mut asker = Asker::new(&deps.llm, &deps.config, request);
    break_tests(&mut asker, breaks, round).await.map_err(|e| match e {
        unreadable @ AskError::Unreadable { .. } => ReviewerError::EscalationNeeded(unreadable.to_string()),
        AskError::Llm(e) => e.into(),
        AskError::Breaks(e) => e.into(),
    })
}

/// The summary of an accept, with what the breaks do not vouch for.
fn accepted(summary: &str, ruled: &[(BreakResult, Ruling)]) -> String {
    let unclear = ruled.iter().filter(|(r, _)| r.outcome == BreakOutcome::Unclear).count();
    let mut said = Vec::new();
    if unclear > 0 {
        said.push(format!("accepted, {unclear} of {} breaks unclear", ruled.len()));
    }
    for (result, ruling) in ruled {
        let test = one_line(&result.test);
        if let Some(reason) = &result.withdrawn {
            let reason = cap_str(&one_line(reason), QUOTED_CAP);
            said.push(format!("the break of `{test}` was withdrawn: {}", reason.trim_end()));
        } else if *ruling == Ruling::Weak {
            said.push(format!(
                "`{test}` stays green without its behaviour, which does not block in the last attempt"
            ));
        }
    }
    let said: Vec<String> = said.into_iter().map(|line| format!("[{line}]")).collect();
    if said.is_empty() {
        return summary.to_string();
    }
    format!("{summary} {}", said.join(" "))
}

/// At most as many as the next prompt shows, the rules without a test behind
/// the weak tests. When there are more, the last one says so.
fn issues(checkout: &Path, weak: &[&(BreakResult, Ruling)], untested: &[&RuleResult]) -> Vec<ReviewIssue> {
    let shown = if weak.len() > REJECTION_REASONS_CAP {
        REJECTION_REASONS_CAP - 1
    } else {
        weak.len()
    };
    let (shown, rest) = weak.split_at(shown);
    let mut issues: Vec<ReviewIssue> = shown
        .iter()
        .map(|(brk, ruling)| issue(checkout, brk, *ruling))
        .collect();
    if let Some((first, _)) = rest.first() {
        let names: BTreeSet<String> = rest.iter().map(|(brk, _)| one_line(&brk.test)).collect();
        let names = names.into_iter().collect::<Vec<_>>().join(", ");
        issues.push(ReviewIssue {
            severity: Severity::Error,
            file: first.file.clone(),
            line: None,
            message: format!(
                "{} more tests are too weak in the same way: {}. The next review runs their breaks again.",
                rest.len(),
                cap_str(&names, QUOTED_CAP).trim_end()
            ),
            suggestion: None,
        });
    }

    let room = REJECTION_REASONS_CAP - issues.len();
    let shown = if untested.len() > room { room.saturating_sub(1) } else { untested.len() };
    let (shown, rest) = untested.split_at(shown);
    issues.extend(shown.iter().map(|rule| warning(checkout, rule)));
    if !rest.is_empty() {
        let numbers: Vec<String> = rest.iter().map(|r| format!("[{}]", r.rule.number)).collect();
        let message = format!(
            "{} more goals or non-goals of the plan have no test: {}. Add one where one of your files can hold it.",
            rest.len(),
            numbers.join(", ")
        );
        match issues.last_mut().filter(|_| room == 0) {
            Some(last) => last.message.push_str(&format!("\nWarning: {message}")),
            None => issues.push(about_the_plan(message)),
        }
    }
    issues
}

fn about_the_plan(message: String) -> ReviewIssue {
    ReviewIssue {
        severity: Severity::Warning,
        file: String::new(),
        line: None,
        message,
        suggestion: None,
    }
}

fn warning(checkout: &Path, untested: &RuleResult) -> ReviewIssue {
    let rule = &untested.rule;
    let mut issue = about_the_plan(format!(
        "no test protects [{}] ({}) {}\n",
        rule.number,
        one_line(&rule.heading),
        cap_str(&one_line(&rule.text), SHOWN_EDIT_CAP).trim_end()
    ));
    match untested
        .proof
        .as_ref()
        .filter(|proof| proof.outcome == BreakOutcome::Weak)
    {
        Some(proof) => {
            let code = std::fs::read_to_string(checkout.join(&proof.file)).ok();
            let (line, diff) = diff(code.as_deref(), proof);
            let diff = dynamic_fence(&cap_str(&diff, SHOWN_EDIT_CAP));
            issue.message.push_str(&format!(
                "The edit violates it, and all checks pass, `{}` too:\n{diff}",
                one_line(&proof.test)
            ));
            (issue.file, issue.line) = (proof.file.clone(), line);
        }
        None => {
            let why = cap_str(&one_line(&untested.why), SHOWN_EDIT_CAP);
            issue.message.push_str(&format!("{}\n", why.trim_end()));
        }
    }
    issue.message.push_str("Add a test if one of your files can hold it.");
    issue
}

fn issue(checkout: &Path, brk: &BreakResult, ruling: Ruling) -> ReviewIssue {
    let test = one_line(&brk.test);
    let behaviour = one_line(&brk.behaviour);
    let code = std::fs::read_to_string(checkout.join(&brk.file)).ok();
    let (line, diff) = diff(code.as_deref(), brk);
    let diff = dynamic_fence(&cap_str(&diff, SHOWN_EDIT_CAP));
    let message = match ruling {
        Ruling::Lost => format!(
            "the test `{test}` is gone, and no other test protects what it was about: {behaviour}\n\
             All checks passed with this edit, so that test was too weak. Removing it is no answer:\n{diff}\
             Add a test that fails when this behaviour is removed."
        ),
        _ => format!(
            "the test `{test}` does not protect what it is about: {behaviour}\n\
             All checks pass with this edit:\n{diff}\
             Change the test, not the code: it has to fail with the edit and pass without it. Do not commit the \
             edit. The next review applies it again. If no test can notice it, because the removed code does \
             nothing, say so in a claim."
        ),
    };
    ReviewIssue {
        severity: Severity::Error,
        file: brk.file.clone(),
        line,
        message,
        suggestion: None,
    }
}

/// The edit in whole lines of `code`. Without its place there, only `old` and
/// `new` themselves.
fn diff(code: Option<&str>, brk: &BreakResult) -> (Option<u32>, String) {
    let whole = code.and_then(|code| {
        let at = code.find(&brk.old)?;
        let end = at + brk.old.len();
        let from = code[..at].rfind('\n').map_or(0, |newline| newline + 1);
        let to = if brk.old.ends_with('\n') {
            end
        } else {
            code[end..].find('\n').map_or(code.len(), |newline| end + newline)
        };
        let new = format!("{}{}{}", &code[from..at], brk.new, &code[end..to]);
        Some((code[..from].matches('\n').count(), &code[from..to], new))
    });
    let (before, old, new) = match &whole {
        Some((before, old, new)) => (Some(*before), *old, new.as_str()),
        None => (None, brk.old.as_str(), brk.new.as_str()),
    };
    let (old, new): (Vec<&str>, Vec<&str>) = (old.lines().collect(), new.lines().collect());
    let same = old.iter().zip(&new).take_while(|(a, b)| a == b).count();
    let (removed, added) = (&old[same..], &new[same..]);
    let tail = removed
        .iter()
        .rev()
        .zip(added.iter().rev())
        .take_while(|(a, b)| a == b)
        .count();
    let removed = &removed[..removed.len() - tail];
    let added = &added[..added.len() - tail];

    let file = one_line(&brk.file);
    let mut text = format!("--- a/{file}\n+++ b/{file}\n");
    let line = before.map(|before| before + same + 1);
    if let Some(line) = line {
        text.push_str(&format!("@@ -{line},{} +{line},{} @@\n", removed.len(), added.len()));
    }
    text.extend(removed.iter().map(|l| format!("-{l}\n")));
    text.extend(added.iter().map(|l| format!("+{l}\n")));
    (line.and_then(|line| u32::try_from(line).ok()), text)
}

#[cfg(test)]
mod tests;
