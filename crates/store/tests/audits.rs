//! `AuditsStore` through JSONL and SQLite.

#![allow(clippy::unwrap_used)]

use tempfile::TempDir;

use domain::{
    Audit, AuditCheck, AuditFinding, AuditId, AuditLook, AuditOutcome, AuditSentence, Opinion, PlanId, Proof, ProofRun,
    ProofRuns, ReviewerJob, ReviewerOutcome, SentenceKind, TokenCount, Work,
};
use store::{AuditsStore, Store, StoreError, TASKSTORE_SUBPATH};

fn assert_send_sync<T: Send + Sync>() {}

#[test]
fn audits_store_is_send_sync() {
    assert_send_sync::<AuditsStore<'static>>();
}

async fn fresh_store() -> (TempDir, Store) {
    let dir = TempDir::new().unwrap();
    let store = Store::open(dir.path()).await.unwrap();
    (dir, store)
}

fn audit(plan_id: &PlanId, round: u32) -> Audit {
    Audit::new(plan_id.clone(), round, Some("c0".to_string()), format!("c{round}"))
}

#[tokio::test]
async fn a_finished_audit_survives_a_reopened_store() {
    let (dir, store) = fresh_store().await;
    let mut saved = audit(&PlanId::new(), 1);
    store.audits().create(saved.clone()).await.unwrap();
    saved.interruptions = vec!["it panicked: no".to_string()];
    saved.outcome = Some(AuditOutcome::Reviewed);
    saved.findings = vec![AuditFinding {
        defect: "it writes outside".to_string(),
        blocking: true,
        dismissed: Some("not demanded".to_string()),
        proof: Some(Proof {
            start_command: "true".to_string(),
            script: "exit 10".to_string(),
            old: ProofRuns {
                not_run: Some("it does not build".to_string()),
                runs: Vec::new(),
            },
            new: ProofRuns {
                not_run: None,
                runs: vec![ProofRun {
                    exit_code: 10,
                    output: "written".to_string(),
                }],
            },
        }),
        sentence: Some(7),
        found_by: Some("opus".to_string()),
        files: vec!["src/a.rs".to_string()],
        opinion: Some(Opinion {
            by: "codex".to_string(),
            demanded: true,
            quote: "nothing outside".to_string(),
            why: "it says so".to_string(),
        }),
        repeats: Some(AuditId::new()),
        repeats_finding: Some(4),
        broken_on: Some("c0".to_string()),
    }];
    saved.reviewer("opus", ReviewerJob::Sentences).spent_micros = 120;
    saved.reviewer("opus", ReviewerJob::Sentences).outcome = Some(ReviewerOutcome::Failed("no answer".to_string()));
    let codex = saved.reviewer("codex", ReviewerJob::Branch);
    codex.outcome = Some(ReviewerOutcome::CutOff("60 rounds".to_string()));
    codex.unpriced_tokens = Some(TokenCount {
        input: 7,
        cached_input: 5,
        output: 3,
    });
    saved.sentences = vec![AuditSentence {
        number: 7,
        kind: SentenceKind::Criterion,
        heading: "Acceptance Criteria".to_string(),
        text: "| a |\n|---|".to_string(),
        looks: vec![AuditLook {
            model: "opus".to_string(),
            job: ReviewerJob::Branch,
            cut_off: Some("20 rounds".to_string()),
        }],
        unseen: Some("no".to_string()),
        was_broken: true,
    }];
    saved.follows = Some("c0".to_string());
    saved.checks = vec![AuditCheck {
        kind: Default::default(),
        command: "make test".to_string(),
        exit_code: 2,
        output: "red".to_string(),
    }];
    saved.earlier_checks = saved.checks.clone();
    saved.degraded = vec!["the money ran out".to_string()];
    saved.updated_at = store.audits().update(saved.clone(), saved.updated_at).await.unwrap();
    store.close().await.unwrap();

    let reopened = Store::open(dir.path()).await.unwrap();
    assert_eq!(reopened.audits().get(&saved.id).await.unwrap(), saved);
}

#[tokio::test]
async fn the_audits_of_a_plan_are_listed_by_round() {
    let (_dir, store) = fresh_store().await;
    let (plan, other) = (PlanId::new(), PlanId::new());
    for audit in [audit(&plan, 2), audit(&other, 1), audit(&plan, 1)] {
        store.audits().create(audit).await.unwrap();
    }
    let rounds = store.audits().list_by_plan_id(&plan).await.unwrap();
    assert_eq!(rounds.iter().map(|a| a.round).collect::<Vec<_>>(), [1, 2]);
}

#[tokio::test]
async fn a_round_and_an_id_exist_once() {
    let (_dir, store) = fresh_store().await;
    let first = audit(&PlanId::new(), 1);
    store.audits().create(first.clone()).await.unwrap();
    let same_round = store.audits().create(audit(&first.plan_id, 1)).await;
    assert!(
        matches!(&same_round, Err(StoreError::AlreadyExists { id, .. }) if *id == first.id.to_string()),
        "{same_round:?}"
    );
    let mut same_id = audit(&PlanId::new(), 1);
    same_id.id = first.id.clone();
    let same_id = store.audits().create(same_id).await;
    assert!(matches!(same_id, Err(StoreError::AlreadyExists { .. })), "{same_id:?}");
    assert_eq!(store.audits().get(&first.id).await.unwrap(), first);
}

#[tokio::test]
async fn an_update_names_the_version_that_it_changes() {
    let (_dir, store) = fresh_store().await;
    let saved = audit(&PlanId::new(), 1);
    store.audits().create(saved.clone()).await.unwrap();
    let now = store.audits().update(saved.clone(), saved.updated_at).await.unwrap();
    assert!(now > saved.updated_at);
    let late = store.audits().update(saved.clone(), saved.updated_at).await;
    assert!(matches!(late, Err(StoreError::Stale { .. })), "{late:?}");
    let missing = store.audits().update(audit(&PlanId::new(), 1), 0).await;
    assert!(matches!(missing, Err(StoreError::RecordNotFound { .. })), "{missing:?}");
    let unknown = store.audits().get(&AuditId::new()).await;
    assert!(matches!(unknown, Err(StoreError::RecordNotFound { .. })), "{unknown:?}");
}

/// The field is newer than the Works of a Plan that runs over an update.
#[tokio::test]
async fn an_old_work_fixes_no_audit() {
    let dir = TempDir::new().unwrap();
    let mut row = serde_json::to_value(Work::new(PlanId::new(), "old".to_string())).unwrap();
    row.as_object_mut().unwrap().remove("fixes_audit").unwrap();
    let taskstore = dir.path().join(TASKSTORE_SUBPATH);
    std::fs::create_dir_all(&taskstore).unwrap();
    std::fs::write(taskstore.join("works.jsonl"), format!("{row}\n")).unwrap();
    let store = Store::open(dir.path()).await.unwrap();
    let works = store.works().list().await.unwrap();
    assert_eq!(works.len(), 1);
    assert_eq!(works[0].fixes_audit, None);
}
