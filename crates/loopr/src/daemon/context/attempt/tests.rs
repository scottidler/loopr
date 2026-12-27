#![allow(clippy::unwrap_used)]

use tempfile::TempDir;

use super::*;
use crate::daemon::context::tests::shutdown::ctx_for_test;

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

        let failure = Failure::new(FailureCause::Rejected, "no");
        let (sink, snapshot) = (&*ctx.summary_fanout, &ctx.snapshot);
        block_and_persist_work(sink, &mut work, &failure, None, Role::Reactor, snapshot)
            .await
            .unwrap();
        for (next, role) in [
            (WorkStatus::Ready, Role::Director),
            (WorkStatus::InProgress, Role::Reactor),
        ] {
            transition_and_persist_work(sink, &mut work, next, role, true, snapshot)
                .await
                .unwrap();
        }
        let new = bundle(2, BundleStatus::Reviewed);
        ctx.store.bundles().create(new.clone()).await.unwrap();
        transition_and_persist_work(sink, &mut work, WorkStatus::InReview, Role::Reactor, true, snapshot)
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

/// The Review says "nearly right", and its row does not decode for a while. The
/// Bundle alone would say "rejected".
#[tokio::test]
async fn a_review_that_cannot_be_read_does_not_become_a_cause() {
    let td = TempDir::new().unwrap();
    let ctx = ctx_for_test(td.path().to_path_buf()).await;
    let plan = domain::Plan::new("- a goal".to_string());
    ctx.store.plans().create(plan.clone()).await.unwrap();
    let mut work = Work::new(plan.id.clone(), "a Work".to_string());
    (work.status, work.attempt_count) = (WorkStatus::InReview, 1);
    ctx.store.works().create(work.clone()).await.unwrap();
    let mut bundle = Bundle::new(work.id.clone(), format!("loopr/wk-{}-1", work.id), Vec::new());
    bundle.status = BundleStatus::Rejected;
    bundle.verification = "nearly right".to_string();
    ctx.store.bundles().create(bundle.clone()).await.unwrap();
    let verdict = domain::Verdict::ChangeRequested {
        summary: "nearly right".to_string(),
        reasons: Vec::new(),
    };
    let review = domain::Review::new(
        bundle.id.clone(),
        1,
        verdict,
        "nearly right".to_string(),
        Vec::new(),
        Vec::new(),
        String::new(),
    );
    ctx.store.reviews().create(review.clone()).await.unwrap();
    drop(ctx);
    let rows = td.path().join(".loopr/taskstore/reviews.jsonl");
    let good = std::fs::read_to_string(&rows).unwrap();
    let mut broken = serde_json::to_value(&review).unwrap();
    broken["reasons"] = serde_json::json!("not a list");
    std::fs::write(&rows, format!("{broken}\n")).unwrap();

    let ctx = ctx_for_test(td.path().to_path_buf()).await;
    assert!(ctx.store.reviews().list_by_bundle(&bundle.id).await.is_err());
    ctx.repair_work_in_review(&work.id).await;
    let after = ctx.store.works().get(&work.id).await.unwrap();
    assert_eq!((after.status, after.failed_attempts.len()), (WorkStatus::InReview, 0));
    let stalled = ctx.store.plans().get(&plan.id).await.unwrap();
    let reason = stalled.stalled_reason.unwrap();
    assert_eq!(stalled.status, PlanStatus::Stalled);
    assert!(
        reason.contains(bundle.id.as_ref()) && reason.contains("cannot be read"),
        "{reason}"
    );
    drop(ctx);

    std::fs::write(&rows, good).unwrap();
    // The store reads the file again only when it is newer than at the last start.
    let later = std::time::SystemTime::now() + Duration::from_secs(60);
    let file = std::fs::File::options().write(true).open(&rows).unwrap();
    file.set_modified(later).unwrap();
    let ctx = ctx_for_test(td.path().to_path_buf()).await;
    ctx.repair_work_in_review(&work.id).await;
    let after = ctx.store.works().get(&work.id).await.unwrap();
    assert_eq!(after.blocked_cause, Some(FailureCause::ChangesRequested));
    assert_eq!(after.failed_attempts.len(), 1);
}

#[tokio::test]
async fn evidence_is_read_again_before_it_counts_as_unreadable() {
    let tries = std::sync::atomic::AtomicU32::new(0);
    let busy_until = |good: u32| {
        let tries = &tries;
        move || async move {
            match tries.fetch_add(1, std::sync::atomic::Ordering::Relaxed) + 1 {
                n if n >= good => Ok(n),
                _ => Err(StoreError::RecordNotFound {
                    collection: "reviews",
                    id: "busy".to_string(),
                }),
            }
        }
    };
    assert_eq!(read_again(busy_until(3)).await.unwrap(), 3);
    tries.store(0, std::sync::atomic::Ordering::Relaxed);
    assert!(read_again(busy_until(4)).await.is_err());
}
