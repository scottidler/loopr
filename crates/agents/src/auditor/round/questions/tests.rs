use domain::{AuditFinding, PlanId, Proof, ProofRun, ProofRuns};

use super::*;

const OPUS: &str = "opus";
const SONNET: &str = "sonnet";

#[test]
fn the_other_reviewer_is_asked_and_then_the_replacement() {
    let others = |finder, codex_can| others(Some(finder), OPUS, codex_can, SONNET);
    assert_eq!(others(OPUS, true), [CODEX, SONNET]);
    // A degraded audit.
    assert_eq!(others(OPUS, false), [SONNET]);
    assert_eq!(others(CODEX, true), [OPUS, SONNET]);
    assert_eq!(
        others(SONNET, false),
        [OPUS],
        "nobody confirms what it has found itself"
    );
    assert_eq!(super::others(None, OPUS, true, SONNET), [OPUS, SONNET]);
    assert_eq!(super::others(Some(CODEX), OPUS, true, OPUS), [OPUS]);
}

#[test]
fn a_question_without_an_answer_stalls_and_names_the_finding() {
    let run = ProofRun {
        exit_code: 10,
        output: String::new(),
    };
    let runs = ProofRuns {
        not_run: None,
        runs: vec![run.clone(), run],
    };
    let mut audit = Audit::new(PlanId::new(), 1, None, "c1".to_string());
    let missing = AuditFinding {
        defect: "no table".to_string(),
        proof: Some(Proof {
            start_command: String::new(),
            script: String::new(),
            old: runs.clone(),
            new: runs,
        }),
        ..AuditFinding::default()
    };
    audit.findings = vec![AuditFinding::default(), missing];
    audit.reviewer(CODEX, ReviewerJob::Confirmation).outcome = Some(ReviewerOutcome::Failed("no login".to_string()));
    let why = all_are_known(&audit).unwrap_err();
    assert!(
        why.contains(":\n- [2] no table\nWho was asked:\n- codex: no login\n"),
        "{why}"
    );
    assert!(
        why.contains(&format!("`loopr audit dismiss {} <finding>", audit.id)),
        "{why}"
    );
    assert_eq!(degraded(&audit).count(), 1);
    assert!(!why.contains("max-cost-usd"), "{why}");
    audit.reviewer(SONNET, ReviewerJob::Confirmation).outcome = Some(ReviewerOutcome::OutOfMoney);
    let why = all_are_known(&audit).unwrap_err();
    assert!(
        why.contains("- sonnet: its money ran out\n") && why.contains("raise `audit.max-cost-usd`"),
        "{why}"
    );

    audit.findings[1].dismissed = Some("no".to_string());
    assert!(all_are_known(&audit).is_ok());
}
