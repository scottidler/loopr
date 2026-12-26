#![allow(clippy::unwrap_used)]

use tempfile::TempDir;

use super::*;
use crate::daemon::context::tests::shutdown::ctx_for_test;

/// Every way a Bundle can end gives a cause, also when the crash came before the
/// reason was written.
#[test]
fn the_cause_of_a_repaired_work_comes_from_the_records() {
    let bundle = |status, verification: &str, reason: Option<FailureReason>| {
        let mut bundle = Bundle::new(WorkId::new(), "loopr/wk-wk-abcde-1".to_string(), Vec::new());
        bundle.status = status;
        bundle.verification = verification.to_string();
        bundle.failure_reason = reason;
        bundle
    };
    let failed_run = |b: &Bundle| {
        CheckRun::new(
            b.id.clone(),
            b.work_id.clone(),
            "make".to_string(),
            2,
            String::new(),
            String::new(),
            Role::Integrator,
            1,
        )
    };

    let rejected = bundle(BundleStatus::Rejected, "Rejected: no", None);
    let expected = (FailureReason::ReviewerRejection, "Rejected: no".to_string());
    assert_eq!(cause_of(&rejected, &[]), expected);
    let silent = bundle(BundleStatus::Rejected, "", None);
    assert!(cause_of(&silent, &[]).1.contains("no reason is recorded"));

    let failed = bundle(BundleStatus::IntegrationFailed, "Reviewer approved: fine", None);
    assert_eq!(
        cause_of(&failed, &[]).1,
        "the Bundle is integrationfailed, and no reason is recorded"
    );
    let detail = cause_of(&failed, &[failed_run(&failed)]).1;
    assert!(detail.contains("`make` exited 2"), "{detail}");
    let mut timed_out = failed_run(&failed);
    timed_out.exit_code = -1;
    let detail = cause_of(&failed, &[timed_out]).1;
    assert!(detail.contains("`make` did not finish"), "{detail}");

    let told = FailureReason::Other("a conflict".to_string());
    let superseded = bundle(BundleStatus::Superseded, "", Some(told.clone()));
    assert_eq!(cause_of(&superseded, &[]), (told, "a conflict".to_string()));
}

/// A repair has read attempt 1. Then another repair ends it, and a retry gets as
/// far as its own Bundle before the first repair goes on.
#[tokio::test]
async fn a_repair_that_comes_late_leaves_the_next_attempt_alone() {
    for status in [BundleStatus::Rejected, BundleStatus::Merged] {
        let td = TempDir::new().unwrap();
        let ctx = ctx_for_test(td.path().to_path_buf()).await;
        let plan = domain::Plan::new("- a goal".to_string());
        ctx.store.plans().create(plan.clone()).await.unwrap();
        let mut work = Work::new(plan.id, "a Work".to_string());
        (work.status, work.attempt_count) = (WorkStatus::InReview, 1);
        ctx.store.works().create(work.clone()).await.unwrap();
        let id = work.id.clone();
        let bundle = |attempt: u32, status| {
            let mut bundle = Bundle::new(id.clone(), format!("loopr/wk-{id}-{attempt}"), Vec::new());
            bundle.status = status;
            bundle
        };
        let old = bundle(1, status);
        ctx.store.bundles().create(old.clone()).await.unwrap();
        let seen = (work.clone(), vec![old]);

        for (next, role) in [
            (WorkStatus::Blocked, Role::Reactor),
            (WorkStatus::Ready, Role::Director),
            (WorkStatus::InProgress, Role::Reactor),
        ] {
            ctx.move_work(&mut work, next, role).await.unwrap();
        }
        let new = bundle(2, BundleStatus::Reviewed);
        ctx.store.bundles().create(new.clone()).await.unwrap();
        ctx.move_work(&mut work, WorkStatus::InReview, Role::Reactor)
            .await
            .unwrap();

        ctx.finish_ended_attempt(seen.0, seen.1, &[]).await;

        let after = ctx.store.works().get(&work.id).await.unwrap();
        assert_eq!(
            (after.status, after.attempt_count),
            (WorkStatus::InReview, 2),
            "{status}"
        );
        assert_eq!(after.updated_at, work.updated_at);
        let new = ctx.store.bundles().get(&new.id).await.unwrap();
        assert_eq!(new.status, BundleStatus::Reviewed);
    }
}
