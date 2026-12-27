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
