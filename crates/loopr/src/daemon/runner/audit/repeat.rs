//! What a round of the audit takes over from the one before: its sentences that were
//! broken, and all its findings with their proofs, which run again without a model. They
//! also run again in the same round, when the branch has moved.
//!
//! After a change to the plan, every sentence is due again. A finding about a changed item is
//! closed by the change: it is about words that are gone.

use std::collections::BTreeSet;

use agents::proof::{Checkouts, Version};
use decomposer::amendment::goals;
use decomposer::{amended_sentences, sentences_named};
use domain::{Amendment, Audit, AuditDue, AuditFinding, AuditOutcome, AuditSentence, Plan, SentenceKind, Work};
use tracing::info;

/// How many changes to the plan the last round that reviewers have finished knew. A skipped
/// round has seen none.
pub(super) fn changes_seen(audits: &[Audit]) -> usize {
    let reviewed = audits.iter().rfind(|a| a.outcome == Some(AuditOutcome::Reviewed));
    reviewed.map_or(0, |a| a.amendments)
}

/// The items that got new words since reviewers have last finished a round, among the changes
/// that `audit` knows. `earlier` are the audits before it.
pub(super) fn changed_items(audit: &Audit, plan: &Plan, earlier: &[Audit]) -> Vec<usize> {
    let since = plan
        .applied_amendments()
        .take(audit.amendments)
        .skip(changes_seen(earlier));
    let items: BTreeSet<usize> = since.flat_map(Amendment::items).collect();
    items.into_iter().collect()
}

/// What `audit` has to look at. After an earlier round that is every goal and non-goal,
/// for the look at the last change, and each sentence that was broken, for a look of
/// its own. When the plan was changed at `changed` since, it is everything that binds, each
/// changed item and each sentence that was broken.
pub(super) fn sentences(
    audit: &Audit,
    plan: &Plan,
    works: &[Work],
    last: Option<&Audit>,
    changed: &[usize],
) -> Vec<AuditSentence> {
    let mut all = amended_sentences(&plan.goal, works, changed);
    if let Some(doc) = plan.doc.as_ref().filter(|_| !changed.is_empty()) {
        add_goals(&mut all, &plan.goal, &goals(&plan.goal, &doc.repo));
    }
    let Some(last) = last.filter(|_| audit.follows.is_some()) else {
        return all;
    };
    if audit.due() == AuditDue::Broken {
        all.retain(|s| matches!(s.kind, SentenceKind::Rule | SentenceKind::Requirement));
    }
    let broken: Vec<usize> = last.open_findings().filter_map(|f| f.sentence).collect();
    let others = sentences_named(&plan.goal, &broken);
    let others = others
        .into_iter()
        .filter(|s| all.iter().all(|known| known.number != s.number));
    let others: Vec<AuditSentence> = others.collect();
    all.extend(others);
    for sentence in &mut all {
        sentence.was_broken = broken.contains(&sentence.number);
    }
    all
}

/// Whoever let a change through was asked whether every protected goal still holds. Nobody else
/// has looked at one that the audit does not know as a goal, so each of `goals` needs a look.
fn add_goals(all: &mut Vec<AuditSentence>, plan: &str, goals: &[usize]) {
    let is_known = |number: &usize| all.iter().any(|s| s.number == *number);
    let missing: Vec<usize> = goals.iter().copied().filter(|number| !is_known(number)).collect();
    let mut missing = sentences_named(plan, &missing);
    missing.iter_mut().for_each(|s| s.kind = SentenceKind::Rule);
    let rules = all.iter().take_while(|s| s.kind == SentenceKind::Rule).count();
    all.splice(rules..rules, missing);
}

/// Whether `finding` of the round before is taken over. Not one without a proof: nothing can
/// say whether it is still there, and it never blocks. And not one about an item at `changed`,
/// also when it was dismissed: the operator has overruled it for the words that he read.
fn is_taken_over(finding: &AuditFinding, changed: &[usize]) -> bool {
    finding.proof.is_some() && finding.sentence.is_none_or(|item| !changed.contains(&item))
}

/// Whether the findings of `last` still have to be taken over. They come all at once.
pub(super) fn is_due(audit: &Audit, last: Option<&Audit>, changed: &[usize]) -> bool {
    let has_proofs = last.is_some_and(|last| last.findings.iter().any(|f| is_taken_over(f, changed)));
    audit.follows.is_some() && has_proofs && audit.findings.iter().all(|f| f.repeats.is_none())
}

/// Run the proofs of `last` on the new code. The old code is the same as before, so
/// its runs stay.
pub(super) async fn run(audit: &mut Audit, last: &Audit, changed: &[usize], checkouts: &Checkouts) {
    let mut repeated = Vec::new();
    for (number, finding) in (1..).zip(&last.findings) {
        let Some(proof) = finding.proof.as_ref().filter(|_| is_taken_over(finding, changed)) else {
            continue;
        };
        let mut finding = finding.clone();
        let mut proof = proof.clone();
        proof.new = checkouts
            .prove_on(Version::New, &proof.start_command, &proof.script)
            .await;
        finding.proof = Some(proof);
        finding.repeats = Some(last.id.clone());
        finding.repeats_finding = Some(number);
        // Words of the plan have released it, and they can be the ones that are gone. So the
        // other reviewer is asked again. What the operator has dismissed stays so.
        if !changed.is_empty() {
            finding.opinion.take_if(|opinion| !opinion.demanded);
        }
        // What blocked stays open until its proof holds, and the rest was judged.
        finding.broken_on = None;
        finding.judge();
        repeated.push(finding);
    }
    info!(
        audit_id = %audit.id,
        proofs = repeated.len(),
        changed_items = ?changed,
        still_blocking = repeated.iter().filter(|f| f.blocking && f.dismissed.is_none()).count(),
        "audit: the proofs of the round before ran again"
    );
    audit.findings.extend(repeated);
}

/// Whether the branch has moved since a proof of `audit` ran.
pub(super) fn has_moved(audit: &Audit) -> bool {
    let mut proofs = audit.findings.iter().filter_map(|f| f.proof.as_ref());
    proofs.any(|proof| proof.new.is_due())
}

/// Run the proofs of `audit` that have not run on its commit. Every finding stays where
/// it is.
pub(super) async fn run_due(audit: &mut Audit, checkouts: &Checkouts) {
    let proofs = audit.findings.iter_mut().filter_map(|f| f.proof.as_mut());
    for proof in proofs.filter(|proof| proof.new.is_due()) {
        proof.new = checkouts
            .prove_on(Version::New, &proof.start_command, &proof.script)
            .await;
    }
    info!(audit_id = %audit.id, head_commit = %audit.head_commit, "audit: the proofs ran again on the moved branch");
}

#[cfg(test)]
mod tests;
