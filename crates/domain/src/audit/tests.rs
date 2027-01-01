#![allow(clippy::unwrap_used)]

use super::*;
use crate::{DirectionAnswer, RedCheck};

fn finished(findings: Vec<AuditFinding>) -> Audit {
    let mut audit = Audit::new(PlanId::new(), 1, None, "c1".to_string());
    audit.outcome = Some(AuditOutcome::Reviewed);
    audit.findings = findings;
    audit
}

fn finding(blocking: bool, dismissed: Option<&str>) -> AuditFinding {
    AuditFinding {
        defect: "it writes outside of its folder".to_string(),
        blocking,
        dismissed: dismissed.map(str::to_string),
        proof: None,
        sentence: None,
        found_by: None,
        ..AuditFinding::default()
    }
}

#[test]
fn a_finished_audit_allows_the_commit_that_it_looked_at() {
    let audit = finished(vec![finding(false, None), finding(true, Some("not demanded"))]);
    assert!(audit.allows_completion_at("c1"));
    assert!(!audit.allows_completion_at("c2"), "the branch has moved");
}

#[test]
fn an_open_finding_or_a_missing_end_allows_nothing() {
    let open = finished(vec![finding(true, Some("not demanded")), finding(true, None)]);
    assert_eq!(open.open_findings().count(), 1);
    assert!(!open.allows_completion_at("c1"));

    let mut unfinished = finished(Vec::new());
    unfinished.outcome = None;
    assert!(!unfinished.allows_completion_at("c1"));
}

#[test]
fn a_row_with_the_required_fields_alone_loads() {
    let row = r#"{"id": "ad-abc12", "plan_id": "pl-abc12", "updated_at": 1, "created_at": 1,
        "round": 1, "head_commit": "c1"}"#;
    let audit: Audit = serde_json::from_str(row).unwrap();
    assert_eq!((audit.base_commit, audit.outcome), (None, None));
    assert!(audit.interruptions.is_empty() && audit.findings.is_empty());
    assert!(audit.reviewers.is_empty() && audit.sentences.is_empty() && audit.degraded.is_empty());
    assert!(audit.follows.is_none() && audit.checks.is_empty() && audit.earlier_checks.is_empty());
    assert!(audit.directions.is_empty());
    let check: AuditCheck = serde_json::from_str(r#"{"command": "make", "exit_code": 0, "output": ""}"#).unwrap();
    assert_eq!(check.kind, CheckKind::Review);
}

#[test]
fn an_old_finding_has_no_proof() {
    let row = r#"{"defect": "it writes outside of its folder", "blocking": true}"#;
    let finding: AuditFinding = serde_json::from_str(row).unwrap();
    assert_eq!((finding.dismissed, finding.proof), (None, None));
    assert_eq!((finding.sentence, finding.found_by), (None, None));
    assert_eq!((finding.opinion, finding.repeats), (None, None));
    assert_eq!((finding.repeats_finding, finding.broken_on), (None, None));
    assert!(finding.files.is_empty());
}

fn sentence(number: usize, looks: Vec<AuditLook>) -> AuditSentence {
    AuditSentence {
        number,
        kind: SentenceKind::Rule,
        heading: "Goals".to_string(),
        text: "It prints a list".to_string(),
        looks,
        unseen: None,
        was_broken: false,
    }
}

#[test]
fn an_audit_that_goes_on_keeps_what_it_saw_of_the_same_commit() {
    let look = AuditLook {
        model: "opus".to_string(),
        job: ReviewerJob::Sentences,
        cut_off: None,
    };
    let mut audit = finished(vec![finding(false, None)]);
    audit.sentences = vec![sentence(1, vec![look]), sentence(2, Vec::new())];
    audit.reviewer("opus", ReviewerJob::Sentences).spent_micros += 5;
    audit.reviewer("sonnet", ReviewerJob::Sentences).spent_micros += 2;
    audit.reviewer("opus", ReviewerJob::Sentences).spent_micros += 1;
    assert_eq!((audit.reviewers.len(), audit.spent_micros()), (2, 8));
    assert_eq!(audit.unseen().map(|s| s.number).collect::<Vec<_>>(), [2]);

    let finished = Some(ReviewerOutcome::Finished);
    audit.reviewer("codex", ReviewerJob::Branch).outcome = finished.clone();

    audit.go_on_at("c1".to_string());
    assert_eq!((audit.sentences.len(), audit.findings.len()), (2, 1));
    assert_eq!(audit.reviewer("codex", ReviewerJob::Branch).outcome, finished);
    audit.go_on_at("c2".to_string());
    assert_eq!(audit.head_commit, "c2");
    assert!(audit.sentences.is_empty());
    assert_eq!(audit.findings.len(), 1, "it can be dismissed, or have a proof");
    assert_eq!(audit.spent_micros(), 8, "it is paid for");
    assert!(audit.reviewers.iter().all(|r| r.outcome.is_none()));
}

#[test]
fn a_look_at_the_branch_counts_for_all_sentences_unless_it_was_cut_off() {
    let looks = |audit: &Audit| audit.sentences.iter().map(|s| s.looks.len()).collect::<Vec<_>>();
    let mut audit = finished(Vec::new());
    audit.sentences = vec![sentence(1, Vec::new()), sentence(4, Vec::new())];
    let mut about_4 = finding(false, None);
    about_4.sentence = Some(4);
    audit.branch_was_seen("sonnet", vec![about_4], Some("60 rounds".to_string()));
    assert_eq!(looks(&audit), [0, 1]);
    audit.branch_was_seen("codex", Vec::new(), None);
    assert_eq!((looks(&audit), audit.findings.len()), (vec![1, 2], 1));
    let look = &audit.sentences[0].looks[0];
    assert_eq!((look.model.as_str(), look.job), ("codex", ReviewerJob::Branch));
}

/// The same model can do both jobs.
#[test]
fn a_reviewer_is_a_model_and_its_job() {
    let mut audit = finished(Vec::new());
    audit.reviewer("sonnet", ReviewerJob::Branch).spent_micros = 1;
    audit.reviewer("sonnet", ReviewerJob::Sentences).spent_micros = 2;
    assert_eq!((audit.reviewers.len(), audit.spent_micros()), (2, 3));
}

#[test]
fn a_question_to_the_director_is_paid_for_and_is_no_look() {
    let mut audit = finished(Vec::new());
    audit.reviewer("opus", ReviewerJob::Direction).spent_micros = 4;
    assert_eq!(audit.spent_micros(), 4);
    let looks = |job: ReviewerJob| (job.is_look(), job.is_at_once());
    assert_eq!(looks(ReviewerJob::Direction), (false, false));
    assert_eq!(looks(ReviewerJob::Confirmation), (false, false));
    assert_eq!(looks(ReviewerJob::Sentences), (true, false));
    assert_eq!(looks(ReviewerJob::Fix), (true, true));
}

/// The stored form of each answer.
#[test]
fn an_audit_keeps_the_answers_of_the_director() {
    let mut audit = finished(vec![finding(true, None)]);
    audit.checks = vec![AuditCheck {
        command: "make".to_string(),
        kind: CheckKind::Merge,
        exit_code: 2,
        output: "red".to_string(),
    }];
    let answers = [
        DirectionAnswer::Repair {
            guidance: "test both ends".to_string(),
            files: vec!["src/git.rs".to_string()],
        },
        DirectionAnswer::Design {
            question: "which one?".to_string(),
            changes: Vec::new(),
            proof: String::new(),
        },
        DirectionAnswer::GiveUp,
    ];
    audit.directions = answers
        .map(|answer| Direction {
            findings: audit.numbered_open_findings().map(|(number, _)| number).collect(),
            red_checks: audit.red_checks().map(RedCheck::from).collect(),
            cause: "both lines are one".to_string(),
            answer,
        })
        .to_vec();
    let row = serde_json::to_value(&audit).unwrap();
    assert_eq!(
        row["directions"][0],
        serde_json::json!({
            "findings": [1],
            "red_checks": [{ "kind": "merge", "command": "make" }],
            "cause": "both lines are one",
            "answer": { "repair": { "guidance": "test both ends", "files": ["src/git.rs"] } },
        })
    );
    assert_eq!(
        row["directions"][1]["answer"],
        serde_json::json!({ "design": { "question": "which one?" } })
    );
    assert_eq!(row["directions"][2]["answer"], "give-up");
    assert_eq!(serde_json::from_value::<Audit>(row).unwrap(), audit);
}

/// Rows from before the second reviewer.
#[test]
fn an_old_reviewer_and_an_old_look_were_about_sentences() {
    let row = r#"{"model": "opus", "spent_micros": 7, "outcome": "finished"}"#;
    let reviewer: AuditReviewer = serde_json::from_str(row).unwrap();
    assert_eq!((reviewer.job, reviewer.unpriced_tokens), (ReviewerJob::Sentences, None));
    let look: AuditLook = serde_json::from_str(r#"{"model": "opus"}"#).unwrap();
    assert_eq!(look.job, ReviewerJob::Sentences);
}

#[test]
fn two_equal_runs_are_a_verdict_and_nothing_else_is() {
    let verdict = |exits: &[i32]| {
        let run = |&exit_code: &i32| ProofRun {
            exit_code,
            output: String::new(),
        };
        let runs = exits.iter().map(run).collect();
        ProofRuns { not_run: None, runs }.verdict()
    };
    assert_eq!(verdict(&[0, 0]), ProofVerdict::Holds);
    assert_eq!(verdict(&[10, 10]), ProofVerdict::Broken);
    for exits in [&[0, 10][..], &[10, 0], &[1, 1], &[101, 101], &[0], &[10], &[]] {
        assert_eq!(verdict(exits), ProofVerdict::CouldNotTell, "{exits:?}");
    }
}

// ---------- What blocks ----------

fn runs(exit_code: i32) -> ProofRuns {
    let run = ProofRun {
        exit_code,
        output: String::new(),
    };
    ProofRuns {
        not_run: None,
        runs: vec![run.clone(), run],
    }
}

/// A finding whose proof ended with these codes.
fn proven(old: i32, new: i32) -> AuditFinding {
    AuditFinding {
        proof: Some(Proof {
            start_command: "true".to_string(),
            script: "exit 10".to_string(),
            old: runs(old),
            new: runs(new),
        }),
        ..finding(false, None)
    }
}

fn opinion(demanded: bool) -> Option<Opinion> {
    Some(Opinion {
        by: "codex".to_string(),
        demanded,
        quote: "It prints a list".to_string(),
        why: String::new(),
    })
}

fn blocks(mut finding: AuditFinding) -> bool {
    finding.judge();
    finding.blocking
}

#[test]
fn a_proven_defect_blocks_when_the_old_code_held_or_the_plan_demands_it() {
    assert!(blocks(proven(0, 10)));
    assert!(!proven(0, 10).needs_opinion());
    // A missing feature is broken on the old code too, or its script cannot start there.
    for old in [10, 97] {
        assert!(proven(old, 10).needs_opinion(), "{old}");
        assert!(!blocks(proven(old, 10)), "nobody has said that the plan demands it");
        for demanded in [true, false] {
            let asked = AuditFinding {
                opinion: opinion(demanded),
                ..proven(old, 10)
            };
            assert!(!asked.needs_opinion());
            assert_eq!(blocks(asked), demanded, "{old}");
        }
    }
}

#[test]
fn what_is_not_proven_on_the_new_code_never_blocks() {
    let without_a_proof = AuditFinding {
        opinion: opinion(true),
        ..finding(true, None)
    };
    assert!(!blocks(without_a_proof));
    for (old, new) in [(0, 0), (10, 0), (0, 1), (10, 97), (1, 1)] {
        let finding = AuditFinding {
            opinion: opinion(true),
            ..proven(old, new)
        };
        assert!(!blocks(finding), "{old} {new}");
        assert!(!proven(old, new).needs_opinion(), "{old} {new}");
    }
    let dismissed = AuditFinding {
        dismissed: Some("no".to_string()),
        ..proven(10, 10)
    };
    assert!(!dismissed.needs_opinion());
}

/// A repair that breaks the script of its proof has not shown anything.
#[test]
fn a_finding_that_blocked_is_gone_only_when_its_proof_holds() {
    let again = |blocking, new| AuditFinding {
        blocking,
        repeats: Some(AuditId::new()),
        ..proven(0, new)
    };
    assert!(!blocks(again(true, 0)));
    assert!(blocks(again(true, 10)) && blocks(again(true, 97)));
    assert!(blocks(again(false, 10)), "the repair broke it");
    assert!(!blocks(again(false, 97)));
}

/// The branch moves while an audit is not finished. What was proven has to be shown to be
/// gone, and `loopr audit dismiss` takes the numbers from before.
#[test]
fn a_finding_survives_a_moved_branch_with_its_number() {
    let dismissed = AuditFinding {
        dismissed: Some("not demanded".to_string()),
        ..proven(0, 10)
    };
    let mut audit = finished(vec![proven(0, 10), dismissed, proven(10, 10), proven(0, 0)]);
    audit.outcome = None;
    audit.go_on_at("c2".to_string());
    let is_due = |f: &AuditFinding| f.proof.as_ref().unwrap().new.is_due();
    assert!(audit.findings.iter().all(is_due), "they ran on another commit");
    assert_eq!(audit.findings[1].dismissed.as_deref(), Some("not demanded"));
    let broken_on = |audit: &Audit| audit.findings.iter().map(|f| f.broken_on.clone()).collect::<Vec<_>>();
    let c1 = Some("c1".to_string());
    assert_eq!(broken_on(&audit), [c1.clone(), c1.clone(), c1.clone(), None]);

    // Its script cannot tell any more, which shows no repair.
    let ran = |finding: &AuditFinding, new: i32| {
        let mut finding = finding.clone();
        finding.proof.as_mut().unwrap().new = runs(new);
        finding
    };
    assert!(blocks(ran(&audit.findings[0], 97)) && !blocks(ran(&audit.findings[0], 0)));
    assert!(ran(&audit.findings[2], 97).needs_opinion() && !ran(&audit.findings[2], 0).needs_opinion());
    assert!(!blocks(ran(&audit.findings[3], 97)), "it was never broken");

    // Another commit before the proofs ran, and one after they held.
    audit.go_on_at("c3".to_string());
    assert_eq!(broken_on(&audit)[0], c1);
    audit.findings[0] = ran(&audit.findings[0], 0);
    audit.go_on_at("c4".to_string());
    assert_eq!(broken_on(&audit)[0], None);
}

#[test]
fn a_red_check_blocks_and_a_green_one_does_not() {
    let check = |exit_code| AuditCheck {
        kind: Default::default(),
        command: "make test".to_string(),
        exit_code,
        output: String::new(),
    };
    let mut audit = finished(Vec::new());
    audit.checks = vec![check(0)];
    assert!(audit.allows_completion_at("c1"));
    audit.checks.push(check(2));
    assert!(audit.is_blocked() && !audit.allows_completion_at("c1"));
    audit.go_on_at("c2".to_string());
    assert!(audit.checks.is_empty(), "they ran on another commit");
    assert!(
        audit.earlier_checks.is_empty(),
        "and they are no earlier results on this one"
    );
}

#[test]
fn a_later_round_owes_an_own_look_to_the_broken_sentences_alone() {
    let mut audit = finished(Vec::new());
    let mut broken = sentence(2, Vec::new());
    broken.was_broken = true;
    let other = sentence(1, Vec::new());
    assert_eq!(audit.job_at_once(), ReviewerJob::Branch);
    assert!(audit.needs_own_look(&broken) && audit.needs_own_look(&other));
    audit.follows = Some("c0".to_string());
    assert_eq!(audit.job_at_once(), ReviewerJob::Fix);
    assert!(audit.needs_own_look(&broken) && !audit.needs_own_look(&other));
    audit.sentences = vec![broken.clone()];
    audit.branch_was_seen("codex", Vec::new(), None);
    assert_eq!(audit.sentences[0].looks[0].job, ReviewerJob::Fix);
    assert!(audit.needs_own_look(&audit.sentences[0]), "that was no look of its own");
}

/// A row from before the field says it with `follows`.
#[test]
fn what_is_due_is_stored_apart_from_the_commit_before() {
    let mut row = serde_json::to_value(finished(Vec::new())).unwrap();
    for field in ["due", "amendments"] {
        row.as_object_mut().unwrap().remove(field).unwrap();
    }
    let read = |row: &serde_json::Value| serde_json::from_value::<Audit>(row.clone()).unwrap();
    assert_eq!((read(&row).due(), read(&row).amendments), (AuditDue::All, 0));
    row["follows"] = "c0".into();
    assert_eq!(read(&row).due(), AuditDue::Broken);
    row["due"] = "all".into();
    let after_a_change = read(&row);
    assert_eq!(after_a_change.due(), AuditDue::All);
    assert_eq!(after_a_change.job_at_once(), ReviewerJob::Branch);
    assert!(
        after_a_change.needs_own_look(&sentence(1, Vec::new())),
        "also one that was not broken"
    );
}

#[test]
fn an_open_finding_keeps_its_number() {
    let audit = finished(vec![
        finding(false, None),
        finding(true, Some("no")),
        finding(true, None),
    ]);
    let numbers: Vec<usize> = audit.numbered_open_findings().map(|(number, _)| number).collect();
    assert_eq!(numbers, [3]);
}
