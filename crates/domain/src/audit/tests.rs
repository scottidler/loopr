#![allow(clippy::unwrap_used)]

use super::*;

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
}

#[test]
fn an_old_finding_has_no_proof() {
    let row = r#"{"defect": "it writes outside of its folder", "blocking": true}"#;
    let finding: AuditFinding = serde_json::from_str(row).unwrap();
    assert_eq!((finding.dismissed, finding.proof), (None, None));
    assert_eq!((finding.sentence, finding.found_by), (None, None));
}

fn sentence(number: usize, looks: Vec<AuditLook>) -> AuditSentence {
    AuditSentence {
        number,
        kind: SentenceKind::Rule,
        heading: "Goals".to_string(),
        text: "It prints a list".to_string(),
        looks,
        unseen: None,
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
    assert!(audit.sentences.is_empty() && audit.findings.is_empty());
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
