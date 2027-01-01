use domain::{AuditLook, PlanId};

use super::*;
use ReviewerOutcome::{CutOff, Failed, Finished, OutOfMoney};
use SentenceKind::{Amended, Criterion, Decision, Requirement, Rule};

/// In a round that follows no change to the plan.
fn conclude(audit: &mut Audit, last: Option<&Audit>) -> Result<(), String> {
    super::conclude(audit, last, false)
}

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
            was_broken: false,
        })
        .collect();
    audit
}

#[test]
fn an_audit_that_looked_at_everything_has_no_gap() {
    let mut full = audit(&[(Rule, true), (Decision, true)], Finished);
    full.degraded = vec!["from before".to_string()];
    assert_eq!(conclude(&mut full, None), Ok(()));
    assert!(full.degraded.is_empty());
}

/// It says nothing about the branch, so it does not stand in for a reviewer.
#[test]
fn an_answer_of_the_director_is_no_look() {
    let mut asked = audit(&[(Rule, true)], Failed("no key".to_string()));
    asked.reviewers.retain(|r| r.job == ReviewerJob::Sentences);
    asked.reviewer("opus", ReviewerJob::Direction).outcome = Some(Finished);
    let why = conclude(&mut asked, None).unwrap_err();
    assert!(why.contains("no reviewer finished the final audit"), "{why}");
}

#[test]
fn a_gap_outside_of_the_goals_is_named() {
    let mut gap = audit(&[(Rule, true), (Decision, false), (Criterion, false)], OutOfMoney);
    gap.sentences[1].unseen = Some("the model refused\nto look".to_string());
    assert_eq!(conclude(&mut gap, None), Ok(()));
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
    let why = conclude(&mut gap, None).unwrap_err();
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
    let why = conclude(&mut nothing, None).unwrap_err();
    assert!(why.contains("- [1] ") && why.contains("- [2] "), "{why}");
    assert!(conclude(&mut audit(&[], Finished), None).is_err());
    assert_eq!(
        conclude(
            &mut audit(&[(Requirement, true), (Requirement, false)], OutOfMoney),
            None
        ),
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
    assert_eq!(conclude(&mut seen, None), Ok(()));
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
    assert_eq!(conclude(&mut failed, None), Ok(()));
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
        assert_eq!(conclude(&mut full, None), Ok(()));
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
    assert!(with(&[])[0].contains("nobody looked at the branch as a whole"));
}

#[test]
fn only_an_audit_that_nobody_finished_stalls_for_its_reviewers() {
    let mut failed = audit(&[(Rule, true), (Decision, false)], Failed("no key".to_string()));
    failed.reviewer("codex", ReviewerJob::Branch).outcome = Some(Failed("no login".to_string()));
    assert_eq!(
        conclude(&mut failed, None).unwrap_err(),
        "no reviewer finished the final audit:\n- opus: no key\n- codex: no login"
    );
    assert_eq!(failed.sentences[1].unseen.as_deref(), Some("opus: no key"));

    failed.reviewer("sonnet", ReviewerJob::Branch).outcome = Some(Finished);
    failed.branch_was_seen("sonnet", Vec::new(), None);
    assert_eq!(conclude(&mut failed, None), Ok(()));
}

/// Each of them has looked at something, and none to its end.
#[test]
fn a_look_that_somebody_finished_is_needed_also_when_every_goal_was_seen() {
    let mut partial = audit(&[(Rule, false), (Rule, true)], OutOfMoney);
    partial.reviewers.retain(|r| r.model == "opus");
    partial.reviewer("codex", ReviewerJob::Branch).outcome = Some(Failed("no login".to_string()));
    partial.reviewer("sonnet", ReviewerJob::Branch).outcome = Some(CutOff("60 rounds".to_string()));
    let about_1 = domain::AuditFinding {
        sentence: Some(1),
        ..Default::default()
    };
    partial.branch_was_seen("sonnet", vec![about_1], Some("60 rounds".to_string()));
    let why =
        "no reviewer finished the final audit:\n- opus: its money ran out\n- codex: no login\n- sonnet: 60 rounds";
    assert_eq!(conclude(&mut partial, None).unwrap_err(), why);

    // The money may end after the first reviewer has seen every goal by itself.
    let mut degraded = audit(&[(Rule, true), (Rule, true), (Decision, false)], OutOfMoney);
    degraded.reviewers.retain(|r| r.model == "opus");
    assert_eq!(conclude(&mut degraded, None), Ok(()));
    degraded.reviewer("opus", ReviewerJob::Sentences).outcome = Some(CutOff("a limit".to_string()));
    assert!(conclude(&mut degraded, None).is_err());
}

/// Two goals, of which the second one was broken, after a round that was degraded.
fn later_round(fix: Option<ReviewerOutcome>) -> (Audit, Audit) {
    let mut last = audit(&[(Rule, true)], Finished);
    last.degraded = vec!["codex had no login".to_string(), "round 0: older".to_string()];
    let mut next = audit(&[(Rule, false), (Rule, true)], Finished);
    next.reviewers.retain(|r| r.model == "opus");
    next.follows = Some("c0".to_string());
    next.sentences[1].was_broken = true;
    if let Some(outcome) = fix {
        next.reviewer("codex", ReviewerJob::Fix).outcome = Some(outcome);
    }
    (last, next)
}

#[test]
fn in_a_later_round_the_look_at_the_change_is_enough_for_a_goal_that_was_not_broken() {
    let (last, mut next) = later_round(Some(Finished));
    next.branch_was_seen("codex", Vec::new(), None);
    assert_eq!(conclude(&mut next, Some(&last)), Ok(()));
    assert_eq!(next.degraded, ["round 1: codex had no login", "round 0: older"]);
}

#[test]
fn a_later_round_without_a_look_at_the_change_stalls() {
    let (last, mut next) = later_round(Some(CutOff("60 rounds".to_string())));
    next.branch_was_seen("codex", Vec::new(), Some("60 rounds".to_string()));
    let why = conclude(&mut next, Some(&last)).unwrap_err();
    assert!(why.ends_with(":\n- [1] sentence\\n1 (codex: 60 rounds)"), "{why}");

    // Every goal was broken, so each has a look of its own. Nobody has seen the repair.
    let (last, mut next) = later_round(Some(Failed("no login".to_string())));
    next.sentences.remove(0);
    let why = conclude(&mut next, Some(&last)).unwrap_err();
    assert!(
        why.starts_with("nobody finished the look at the last change") && why.ends_with(":\n- codex: no login"),
        "{why}"
    );
}

/// The first reviewer has seen every goal, so the first round would be degraded.
#[test]
fn after_a_change_to_the_plan_a_missing_look_at_the_branch_stalls() {
    let mut seen = audit(&[(Rule, true)], Finished);
    seen.reviewer("codex", ReviewerJob::Branch).outcome = Some(OutOfMoney);
    assert_eq!(conclude(&mut seen, None), Ok(()));
    let why = super::conclude(&mut seen, None, true).unwrap_err();
    assert_eq!(
        why,
        "nobody finished the look at the whole branch, and the plan has changed since anybody did:\n\
         - codex: its money ran out"
    );
    seen.reviewer("codex", ReviewerJob::Branch).outcome = Some(Finished);
    assert_eq!(super::conclude(&mut seen, None, true), Ok(()));
}

/// The look at everything at once can be the one of the model that let the change through.
#[test]
fn after_a_change_each_goal_and_each_changed_item_needs_a_look_of_its_own() {
    let sentences = [
        (Rule, true),
        (Rule, false),
        (Amended, false),
        (Decision, false),
        (Criterion, false),
    ];
    let mut seen = audit(&sentences, OutOfMoney);
    seen.branch_was_seen("codex", Vec::new(), None);
    seen.sentences[2].unseen = Some("the model refused".to_string());
    let mut before = seen.clone();
    let why = super::conclude(&mut seen, None, true).unwrap_err();
    assert!(
        why.ends_with(
            "nobody has looked at these by themselves:\n\
             - [2] sentence\\n2 (the money of the audit ran out before)\n\
             - [3] sentence\\n3 (the model refused)"
        ),
        "{why}"
    );
    // In any other round the look at everything is enough for them.
    assert_eq!(conclude(&mut before, None), Ok(()));

    for at in [1, 2] {
        let looks = seen.sentences[0].looks.clone();
        seen.sentences[at].looks.extend(looks);
    }
    assert_eq!(super::conclude(&mut seen, None, true), Ok(()));
    let degraded = ["only the look at the whole branch covers [4], [5]: the money of the audit ran out before"];
    assert_eq!(seen.degraded, degraded);
}

/// It follows a round, and everything is due all the same.
#[test]
fn the_round_after_a_change_is_worth_as_much_as_a_first_one() {
    let (last, mut next) = later_round(None);
    next.due = Some(AuditDue::All);
    next.reviewer("codex", ReviewerJob::Branch).outcome = Some(Finished);
    next.branch_was_seen("codex", Vec::new(), None);
    let why = super::conclude(&mut next, Some(&last), true).unwrap_err();
    assert!(
        why.contains("a look at the whole branch") && why.contains("- [1] "),
        "{why}"
    );
    let looks = next.sentences[1].looks.clone();
    next.sentences[0].looks.extend(looks);
    assert_eq!(super::conclude(&mut next, Some(&last), true), Ok(()));
    assert!(
        next.degraded.is_empty(),
        "nothing is left to the round before: {:?}",
        next.degraded
    );
}

/// Whoever only answers questions has looked at nothing.
#[test]
fn an_answer_is_no_look_and_a_missing_one_is_named() {
    let mut failed = audit(&[(Rule, true)], Failed("no key".to_string()));
    failed.reviewers.retain(|r| r.model == "opus");
    failed.reviewer("sonnet", ReviewerJob::Confirmation).outcome = Some(Finished);
    assert!(
        conclude(&mut failed, None)
            .unwrap_err()
            .starts_with("no reviewer finished")
    );

    let mut full = audit(&[(Rule, true)], Finished);
    full.reviewer("codex", ReviewerJob::Confirmation).outcome = Some(Failed("too slow".to_string()));
    assert_eq!(conclude(&mut full, None), Ok(()));
    let [line] = &full.degraded[..] else {
        panic!("{:?}", full.degraded)
    };
    assert!(line.contains("because codex could not: codex: too slow"), "{line}");
}
