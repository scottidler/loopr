//! An order of the operator that meets a write of loopr itself.

use std::time::Duration;

use domain::{Plan, PlanStatus, Role, TargetKind, Work, WorkStatus};

use super::*;
use crate::daemon::context::{Failure, block_and_persist_work, transition_and_persist_plan};

/// Taskstore appends to the JSONL file first and commits to SQLite after that.
/// Whoever reads in between gets the old version. Holding the write lock of
/// SQLite keeps `write` in that place until `order` has read.
async fn order_during<W, O>(td: &TempDir, write: W, order: O) -> DaemonResponse
where
    W: Future<Output = ()>,
    O: Future<Output = DaemonResponse>,
{
    let db = rusqlite::Connection::open(td.path().join(".loopr/taskstore/taskstore.db")).unwrap();
    db.execute_batch("BEGIN IMMEDIATE").unwrap();
    let order = async {
        // The write has the lock of the store by then.
        tokio::time::sleep(Duration::from_millis(100)).await;
        order.await
    };
    let release = async {
        tokio::time::sleep(Duration::from_millis(400)).await;
        db.execute_batch("ROLLBACK").unwrap();
    };
    let ((), response, ()) = tokio::join!(write, order, release);
    response
}

fn request(method: &str, params: serde_json::Value) -> DaemonRequest {
    let method = method.into();
    DaemonRequest { id: 1, method, params }
}

/// The integration has failed. The operator sees `blocked`, and gives the Work up
/// or retries it, while the write of `Blocked` is not finished. A second write
/// follows at once: it waits for the lock of the store behind the read of the
/// order, and before its write. Not through the summaries, which would let the
/// order go first.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_override_of_a_work_does_not_lose_against_a_write_of_loopr() {
    for target in [WorkStatus::Abandoned, WorkStatus::Ready] {
        let (td, ctx) = stub_ctx().await;
        let plan = Plan::new("- a goal".to_string());
        let mut work = Work::new(plan.id.clone(), "a Work".to_string());
        (work.status, work.attempt_count) = (WorkStatus::InReview, 1);
        ctx.store.plans().create(plan).await.unwrap();
        ctx.store.works().create(work.clone()).await.unwrap();
        let work_id = work.id.clone();
        let params = serde_json::json!({"work_id": work_id.to_string(), "target_status": target.to_string()});
        let req = request("work.override", params);
        let mut state = HandshakeState::Complete;

        let blocks = async {
            let (sink, snapshot) = (&*ctx.store, &ctx.snapshot);
            let failure = Failure::new(domain::FailureCause::GitError, "no worktree");
            block_and_persist_work(sink, &mut work, &failure, None, Role::Reactor, snapshot)
                .await
                .unwrap();
            let version = work.updated_at;
            let works = ctx.store.works();
            works
                .update(work, version, Role::Reactor, TargetKind::Override)
                .await
                .unwrap();
        };
        let resp = order_during(&td, blocks, dispatch(&req, &mut state, &ctx)).await;

        assert!(resp.error.is_none(), "{:?}", resp.error);
        let result: ipc::WorkOverrideResult = serde_json::from_value(resp.result.unwrap()).unwrap();
        assert_eq!((result.work.id, result.work.status), (work_id, target));
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_override_of_a_plan_does_not_lose_against_a_write_of_loopr() {
    let (td, ctx) = stub_ctx().await;
    let mut plan = Plan::new("- a goal".to_string());
    ctx.store.plans().create(plan.clone()).await.unwrap();
    let plan_id = plan.id.clone();
    let params = serde_json::json!({"plan_id": plan_id.to_string(), "target_status": "abandoned"});
    let req = request("plan.override", params);
    let mut state = HandshakeState::Complete;

    let stalls = async {
        let extras = crate::daemon::context::PlanSummaryExtras::default();
        let (sink, stalled) = (&*ctx.store, PlanStatus::Stalled);
        transition_and_persist_plan(sink, &mut plan, Vec::new(), stalled, Role::Reactor, extras, false)
            .await
            .unwrap();
        let version = plan.updated_at;
        let plans = ctx.store.plans();
        plans
            .update(plan, version, Role::Reactor, TargetKind::Override)
            .await
            .unwrap();
    };
    let resp = order_during(&td, stalls, dispatch(&req, &mut state, &ctx)).await;

    assert!(resp.error.is_none(), "{:?}", resp.error);
    let after = ctx.store.plans().get(&plan_id).await.unwrap();
    assert_eq!(after.status, PlanStatus::Abandoned);
}
