use domain::AuditLook;

use super::*;

/// One sentence per kind, and whether the first reviewer looked at it. The second one
/// has nothing to do with it yet.
fn audit(sentences: &[(SentenceKind, bool)], outcome: ReviewerOutcome) -> Audit {
    let mut audit = Audit::new(PlanId::new(), 1, None, "c1".to_string());
    let opus = audit.reviewer("opus", ReviewerJob::Sentences);
    opus.outcome = Some(outcome);
    opus.spent_micros = 1_230_000;
    audit.reviewer("codex", ReviewerJob::Branch).outcome = Some(Finished);
    let numbered = sentences.iter().enumerate();
    audit.sentences = numbered
        .map(|(at, (kind, is_seen))| AuditSentence {
            number: at + 1,
            kind: *kind,
            heading: "Goals".to_string(),
            text: format!("sentence\n{}", at + 1),
            looks: is_seen
                .then(|| AuditLook {
                    model: "opus".to_string(),
                    job: ReviewerJob::Sentences,
                    cut_off: None,
                })
                .into_iter()
                .collect(),
            unseen: None,
        })
        .collect();
    audit
}

use ReviewerOutcome::{CutOff, Failed, Finished, OutOfMoney};
use SentenceKind::{Criterion, Decision, Requirement, Rule};

#[test]
fn an_audit_that_looked_at_everything_has_no_gap() {
    let mut full = audit(&[(Rule, true), (Decision, true)], Finished);
    full.degraded = vec!["from before".to_string()];
    assert_eq!(conclude(&mut full), Ok(()));
    assert!(full.degraded.is_empty());
}

#[test]
fn a_gap_outside_of_the_goals_is_named() {
    let mut gap = audit(&[(Rule, true), (Decision, false), (Criterion, false)], OutOfMoney);
    gap.sentences[1].unseen = Some("the model refused\nto look".to_string());
    assert_eq!(conclude(&mut gap), Ok(()));
    assert_eq!(
        gap.degraded,
        [
            "nobody looked at [2] sentence\\n2 (the model refused\\nto look)",
            "nobody looked at [3] sentence\\n3 (the money of the audit ran out before)"
        ]
    );
}

#[test]
fn a_goal_that_nobody_looked_at_keeps_the_plan() {
    let mut gap = audit(&[(Rule, true), (Rule, false), (Decision, false)], OutOfMoney);
    let why = conclude(&mut gap).unwrap_err();
    assert_eq!(
        why,
        "the final audit has cost $1.23, and nobody has looked at this part of the plan:\n\
         - [2] sentence\\n2 (the money of the audit ran out before)"
    );
    assert!(gap.degraded.is_empty());
}

/// Also in a plan without goals, and in one without any sentence.
#[test]
fn an_audit_without_a_look_is_never_clean() {
    let mut nothing = audit(&[(Requirement, false), (Decision, false)], OutOfMoney);
    let why = conclude(&mut nothing).unwrap_err();
    assert!(why.contains("- [1] ") && why.contains("- [2] "), "{why}");
    assert!(conclude(&mut audit(&[], Finished)).is_err());
    assert_eq!(
        conclude(&mut audit(&[(Requirement, true), (Requirement, false)], OutOfMoney)),
        Ok(())
    );
}

/// Codex looked at everything, so a goal that the first reviewer did not reach is no
/// reason to stall.
#[test]
fn what_only_the_second_reviewer_saw_is_a_gap_and_no_stall() {
    let sentences = [(Rule, true), (Rule, false), (Rule, false), (Decision, false)];
    let mut seen = audit(&sentences, OutOfMoney);
    seen.branch_was_seen("codex", Vec::new(), None);
    seen.sentences[2].unseen = Some("the model refused\nto look".to_string());
    assert_eq!(conclude(&mut seen), Ok(()));
    assert_eq!(
        seen.degraded,
        [
            "only the look at the whole branch covers [2], [4]: the money of the audit ran out before",
            "only the look at the whole branch covers [3]: the model refused\\nto look",
        ]
    );
    assert!(seen.sentences.iter().all(|s| s.unseen.is_none()), "somebody looked");

    let mut failed = audit(&sentences, Failed("no key".to_string()));
    failed.branch_was_seen("codex", Vec::new(), None);
    assert_eq!(conclude(&mut failed), Ok(()));
    assert_eq!(
        failed.degraded,
        ["only the look at the whole branch covers [2], [3], [4]: opus: no key"]
    );
}

/// The first reviewer did all of its part.
#[test]
fn a_missing_look_at_the_whole_branch_degrades_the_audit() {
    let with = |others: &[(&str, ReviewerOutcome)]| {
        let mut full = audit(&[(Rule, true)], Finished);
        full.reviewers.retain(|r| r.model == "opus");
        for (model, outcome) in others {
            full.reviewer(model, ReviewerJob::Branch).outcome = Some(outcome.clone());
        }
        assert_eq!(conclude(&mut full), Ok(()));
        full.degraded
    };
    let codex = ("codex", Failed("no login\nat all".to_string()));
    assert_eq!(
        with(&[codex.clone(), ("sonnet", Finished)]),
        ["codex did not finish its look at the whole branch, so sonnet did it instead: no login\\nat all"]
    );
    assert_eq!(
        with(&[codex.clone(), ("sonnet", CutOff("60 rounds".to_string()))]),
        [
            "codex did not finish its look at the whole branch: no login\\nat all",
            "sonnet did not finish its look at the whole branch: 60 rounds",
        ]
    );
    assert_eq!(
        with(&[codex, ("sonnet", OutOfMoney)])[1],
        "sonnet did not finish its look at the whole branch: its money ran out"
    );
    assert!(with(&[])[0].contains("has no second reviewer"));
}

#[test]
fn only_an_audit_that_nobody_finished_stalls_for_its_reviewers() {
    let mut failed = audit(&[(Rule, true), (Decision, false)], Failed("no key".to_string()));
    failed.reviewer("codex", ReviewerJob::Branch).outcome = Some(Failed("no login".to_string()));
    assert_eq!(
        conclude(&mut failed).unwrap_err(),
        "no reviewer finished the final audit:\n- opus: no key\n- codex: no login"
    );
    assert_eq!(failed.sentences[1].unseen.as_deref(), Some("opus: no key"));

    failed.reviewer("sonnet", ReviewerJob::Branch).outcome = Some(Finished);
    failed.branch_was_seen("sonnet", Vec::new(), None);
    assert_eq!(conclude(&mut failed), Ok(()));
}

#[test]
fn a_work_is_given_up_when_it_was_abandoned_or_replaced() {
    let work = |title: &str, status: WorkStatus| {
        let mut work = Work::new(PlanId::new(), title.to_string());
        work.status = status;
        work
    };
    let works = [
        work("built", WorkStatus::Done),
        work("abandoned", WorkStatus::Abandoned),
        work("replaced", WorkStatus::Superseded),
    ];
    assert_eq!(given_up(&works), ["abandoned", "replaced"]);
}
