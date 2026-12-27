//! What a round of the audit takes over from the one before: its sentences that were
//! broken, and all its findings with their proofs, which run again without a model. They
//! also run again in the same round, when the branch has moved.

use agents::proof::{Checkouts, Version};
use decomposer::{binding_sentences, sentences_named};
use domain::{Audit, AuditSentence, Plan, SentenceKind, Work};
use tracing::info;

/// What `audit` has to look at. After an earlier round that is every goal and non-goal,
/// for the look at the last change, and each sentence that was broken, for a look of
/// its own.
pub(super) fn sentences(audit: &Audit, plan: &Plan, works: &[Work], last: Option<&Audit>) -> Vec<AuditSentence> {
    let mut all = binding_sentences(&plan.goal, works);
    let Some(last) = last.filter(|_| audit.follows.is_some()) else {
        return all;
    };
    all.retain(|s| matches!(s.kind, SentenceKind::Rule | SentenceKind::Requirement));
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

/// Whether the findings of `last` still have to be taken over. They come all at once.
pub(super) fn is_due(audit: &Audit, last: Option<&Audit>) -> bool {
    let has_proofs = last.is_some_and(|last| last.findings.iter().any(|f| f.proof.is_some()));
    audit.follows.is_some() && has_proofs && audit.findings.iter().all(|f| f.repeats.is_none())
}

/// Run every proof of `last` on the new code. The old code is the same as before, so
/// its runs stay. A finding without a proof is not taken over: nothing can say whether
/// it is still there, and it never blocks.
pub(super) async fn run(audit: &mut Audit, last: &Audit, checkouts: &Checkouts) {
    let mut repeated = Vec::new();
    for (number, finding) in (1..).zip(&last.findings) {
        let Some(proof) = &finding.proof else { continue };
        let mut finding = finding.clone();
        let mut proof = proof.clone();
        proof.new = checkouts
            .prove_on(Version::New, &proof.start_command, &proof.script)
            .await;
        finding.proof = Some(proof);
        finding.repeats = Some(last.id.clone());
        finding.repeats_finding = Some(number);
        // What blocked stays open until its proof holds, and the rest was judged.
        finding.broken_on = None;
        finding.judge();
        repeated.push(finding);
    }
    info!(
        audit_id = %audit.id,
        proofs = repeated.len(),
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
