//! What the looks of an audit are worth: whether the Plan may complete with them.

use domain::{Audit, AuditDue, AuditReviewer, AuditSentence, ReviewerJob, ReviewerOutcome, SentenceKind};
use tracing::warn;

use super::questions;

/// How much of a sentence the reason of a stall quotes.
const QUOTE_CHARS: usize = 160;

/// Say of each sentence why nobody looked at it, and mark an audit that is worth less
/// than a full one. The error is the reason why the Plan cannot complete with it: no
/// reviewer finished, or nobody looked at a goal, at a non-goal, or at anything at all. In a
/// later round also, when nobody finished the look at everything at once. `last` is the round
/// before.
///
/// `after_a_change`: the plan has new words since. Whoever let them through has the look at
/// everything at once in the default. So that look does not stand in for a look of its own at
/// a goal, a non-goal or a changed item.
pub(super) fn conclude(audit: &mut Audit, last: Option<&Audit>, after_a_change: bool) -> Result<(), String> {
    audit.degraded.clear();
    let what = at_once(audit);
    let looks = || audit.reviewers.iter().filter(|r| r.job.is_look());
    let failures: Vec<String> = looks().filter_map(failure).collect();
    let ended = looks().filter(|r| r.outcome.is_some()).count();
    let all_failed = ended > 0 && failures.len() == ended;
    let not_finished: Vec<String> = looks().filter_map(not_done).collect();
    let is_finished = |r: &AuditReviewer| r.outcome == Some(ReviewerOutcome::Finished);
    let somebody_finished = looks().any(is_finished);
    let branch_was_seen = looks().any(|r| r.job.is_at_once() && is_finished(r));
    // An audit that goes on with another model has an entry for each.
    let first = audit.reviewers.iter().rfind(|r| r.job == ReviewerJob::Sentences);
    let why = first
        .and_then(failure)
        .unwrap_or_else(|| "the money of the audit ran out before".to_string());
    // In a later round, only a broken sentence gets a look of its own.
    let is_later = audit.due() == AuditDue::Broken;
    let of_all = audit.reviewers.iter().rfind(|r| r.job.is_at_once()).and_then(not_done);
    let of_all = of_all.unwrap_or_else(|| "nobody looked at the last change".to_string());
    // The sentences that the first reviewer did not get to, by the reason.
    let mut seen_with_the_rest: Vec<(String, Vec<String>)> = Vec::new();
    for sentence in &mut audit.sentences {
        let has_own_turn = !is_later || sentence.was_broken;
        if sentence.looks.is_empty() {
            let why = if has_own_turn { &why } else { &of_all };
            sentence.unseen.get_or_insert_with(|| why.clone());
            continue;
        }
        let own = sentence.unseen.take();
        if !has_own_turn || sentence.was_audited_alone() {
            continue;
        }
        let (why, number) = (own.unwrap_or_else(|| why.clone()), format!("[{}]", sentence.number));
        match seen_with_the_rest.iter_mut().find(|(known, _)| *known == why) {
            Some((_, numbers)) => numbers.push(number),
            None => seen_with_the_rest.push((why, vec![number])),
        }
    }
    if all_failed {
        let failures = failures.join("\n- ");
        return Err(format!("no reviewer finished the final audit:\n- {failures}"));
    }

    let spent = audit.spent_micros() as f64 / 1_000_000.0;
    let nobody_looked = audit.sentences.iter().all(|s| s.looks.is_empty());
    let needed: Vec<String> = audit
        .unseen()
        .filter(|s| nobody_looked || matches!(s.kind, SentenceKind::Rule | SentenceKind::Amended))
        .map(described)
        .collect();
    if !needed.is_empty() || nobody_looked {
        return Err(format!(
            "the final audit has cost ${spent:.2}, and nobody has looked at this part of the plan:\n- {}",
            needed.join("\n- ")
        ));
    }

    let has_to_be_seen_alone = |s: &&AuditSentence| match s.kind {
        SentenceKind::Rule | SentenceKind::Amended => !s.was_audited_alone(),
        SentenceKind::Decision | SentenceKind::Criterion | SentenceKind::Requirement => false,
    };
    let only_at_once = audit.sentences.iter().filter(has_to_be_seen_alone);
    let reason_of = |s: &AuditSentence| {
        let number = format!("[{}]", s.number);
        let known = seen_with_the_rest.iter().find(|(_, numbers)| numbers.contains(&number));
        known.map_or(why.as_str(), |(why, _)| why)
    };
    let only_at_once: Vec<String> = only_at_once.map(|s| with_reason(s, reason_of(s))).collect();
    if after_a_change && !only_at_once.is_empty() {
        return Err(format!(
            "the final audit has cost ${spent:.2}, and the plan was changed before it. After a change, a look at \
             {what} is not enough for a goal, a non-goal or a changed item, and nobody has looked at these by \
             themselves:\n- {}",
            only_at_once.join("\n- ")
        ));
    }

    if !somebody_finished && !money_ended_after_the_rules(audit) {
        return Err(format!(
            "no reviewer finished the final audit:\n- {}",
            not_finished.join("\n- ")
        ));
    }
    if (is_later || after_a_change) && !branch_was_seen {
        let why = match is_later {
            true => "which can have broken something that worked",
            false => "and the plan has changed since anybody did",
        };
        return Err(format!(
            "nobody finished the look at {what}, {why}:\n- {}",
            not_finished.join("\n- ")
        ));
    }

    let mut degraded = without_a_full_look(audit, what);
    degraded.extend(questions::degraded(audit));
    degraded.extend(audit.unseen().map(|s| format!("nobody looked at {}", described(s))));
    degraded.extend(seen_with_the_rest.into_iter().map(|(why, numbers)| {
        format!(
            "only the look at {what} covers {}: {}",
            numbers.join(", "),
            context::one_line(&why)
        )
    }));
    // This round leaves most to the one before, so it is worth no more.
    let last = last.filter(|_| is_later).into_iter();
    let earlier = last.flat_map(|last| last.degraded.iter().map(|line| (last.round, line)));
    degraded.extend(earlier.map(|(round, line)| match line.starts_with("round ") {
        true => line.clone(),
        false => format!("round {round}: {line}"),
    }));
    audit.degraded = degraded;
    if !audit.degraded.is_empty() {
        warn!(audit_id = %audit.id, degraded = ?audit.degraded, "the audit is degraded");
    }
    Ok(())
}

/// The first reviewer had no money for the rest, after a look of its own at every goal
/// and non-goal. That is the one end before the last sentence that is worth an audit.
fn money_ended_after_the_rules(audit: &Audit) -> bool {
    let first = audit.reviewers.iter().rfind(|r| r.job == ReviewerJob::Sentences);
    let mut rules = audit.sentences.iter().filter(|s| s.kind == SentenceKind::Rule);
    first.is_some_and(|r| r.outcome == Some(ReviewerOutcome::OutOfMoney)) && rules.all(|s| s.was_audited_alone())
}

fn failure(reviewer: &AuditReviewer) -> Option<String> {
    match &reviewer.outcome {
        Some(ReviewerOutcome::Failed(why)) => Some(format!("{}: {why}", reviewer.model)),
        _ => None,
    }
}

/// What whoever looks at everything at once has before it.
fn at_once(audit: &Audit) -> &'static str {
    match audit.due() {
        AuditDue::Broken => "the last change",
        AuditDue::All => "the whole branch",
    }
}

/// Who did not finish, and why.
pub(super) fn not_done(reviewer: &AuditReviewer) -> Option<String> {
    let why = match reviewer.outcome.as_ref()? {
        ReviewerOutcome::Finished => return None,
        ReviewerOutcome::OutOfMoney => "its money ran out",
        ReviewerOutcome::CutOff(why) | ReviewerOutcome::Failed(why) => why,
    };
    Some(format!("{}: {why}", reviewer.model))
}

/// What is missing at the look at `what`, which is everything at once.
fn without_a_full_look(audit: &Audit, what: &str) -> Vec<String> {
    let branch = || audit.reviewers.iter().filter(|r| r.job.is_at_once());
    if branch().next().is_none() {
        return vec!["nobody looked at the branch as a whole".to_string()];
    }
    let replacement = branch().find(|r| r.outcome == Some(ReviewerOutcome::Finished));
    let missing = branch().filter_map(|r| {
        let why = match r.outcome.as_ref()? {
            ReviewerOutcome::Finished => return None,
            ReviewerOutcome::OutOfMoney => "its money ran out",
            ReviewerOutcome::CutOff(why) | ReviewerOutcome::Failed(why) => why,
        };
        let instead = match replacement {
            Some(other) => format!(", so {} did it instead", other.model),
            None => String::new(),
        };
        let why = context::one_line(why);
        Some(format!("{} did not finish its look at {what}{instead}: {why}", r.model))
    });
    missing.collect()
}

fn described(sentence: &AuditSentence) -> String {
    with_reason(sentence, sentence.unseen.as_deref().unwrap_or("nobody had the turn"))
}

fn with_reason(sentence: &AuditSentence, why: &str) -> String {
    let text = context::one_line(&sentence.text);
    let quote = match text.char_indices().nth(QUOTE_CHARS) {
        Some((end, _)) => format!("{}...", &text[..end]),
        None => text,
    };
    format!("[{}] {quote} ({})", sentence.number, context::one_line(why))
}

#[cfg(test)]
mod tests;
