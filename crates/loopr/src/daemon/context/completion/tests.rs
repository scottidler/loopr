#![allow(clippy::unwrap_used)]

use std::time::Duration;

use agents::WorkSpawner;
use domain::{Plan, WorkId};
use llm::AnthropicClient;
use tempfile::TempDir;

use super::*;
use crate::daemon::context::DaemonSpawner;
use crate::daemon::context::tests::shutdown::ctx_for_test;

/// A Plan whose first Work is `first` and whose second waits on it.
async fn plan_with_dependent(ctx: &DaemonContext<AnthropicClient>, first: WorkStatus) -> (Plan, WorkId, WorkId) {
    let mut plan = Plan::new("completion".to_string());
    plan.status = PlanStatus::Active;
    let mut upstream = Work::new(plan.id.clone(), "upstream".to_string());
    upstream.status = first;
    let mut dependent = Work::new(plan.id.clone(), "dependent".to_string());
    dependent.dependencies = vec![upstream.id.clone()];
    let ids = (plan.clone(), upstream.id.clone(), dependent.id.clone());
    ctx.store.plans().create(plan).await.unwrap();
    ctx.store.works().create(upstream).await.unwrap();
    ctx.store.works().create(dependent).await.unwrap();
    ids
}

async fn wait_until<F: AsyncFn() -> bool>(what: &str, done: F) {
    for _ in 0..500 {
        if done().await {
            return;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    panic!("timed out waiting until {what}");
}

/// The Director's sweep writes `Done` before the integrator does. The
/// integrator then loses and returns, so the sweep's write must start the
/// dependent. The target is no git repo, so the attempt itself ends `Blocked`.
#[tokio::test]
async fn a_done_written_by_the_director_starts_the_dependents() {
    let td = TempDir::new().unwrap();
    let ctx = ctx_for_test(td.path().to_path_buf()).await;
    let (_, upstream, dependent) = plan_with_dependent(&ctx, WorkStatus::Integrated).await;

    DaemonSpawner(Arc::clone(&ctx)).override_work(upstream, WorkStatus::Done, "reconcile".to_string());

    wait_until("the dependent was started", async || {
        ctx.store.works().get(&dependent).await.unwrap().attempt_count == 1
    })
    .await;
}

#[tokio::test]
async fn a_done_written_by_the_director_completes_the_plan() {
    let td = TempDir::new().unwrap();
    let ctx = ctx_for_test(td.path().to_path_buf()).await;
    let mut plan = Plan::new("last-work".to_string());
    plan.status = PlanStatus::Active;
    let mut last = Work::new(plan.id.clone(), "last".to_string());
    last.status = WorkStatus::Integrated;
    ctx.store.plans().create(plan.clone()).await.unwrap();
    ctx.store.works().create(last.clone()).await.unwrap();

    DaemonSpawner(Arc::clone(&ctx)).override_work(last.id, WorkStatus::Done, "reconcile".to_string());

    wait_until("the Plan is Complete", async || {
        ctx.store.plans().get(&plan.id).await.unwrap().status == PlanStatus::Complete
    })
    .await;
}

/// A second retry order that finds the Work already `Ready` writes nothing, so
/// it must not start a second attempt next to the first.
#[tokio::test]
async fn an_override_that_changes_nothing_starts_nothing() {
    let td = TempDir::new().unwrap();
    let ctx = ctx_for_test(td.path().to_path_buf()).await;
    let (_, upstream, _) = plan_with_dependent(&ctx, WorkStatus::Ready).await;

    DaemonSpawner(Arc::clone(&ctx)).override_work(upstream.clone(), WorkStatus::Ready, "repeat".to_string());

    wait_until("the order was handled", async || {
        ctx.work_spawner_tasks.lock().await.join_next().await.is_some()
    })
    .await;
    assert!(ctx.implementer_tasks.lock().await.is_empty());
    assert_eq!(
        ctx.store.works().get(&upstream).await.unwrap().status,
        WorkStatus::Ready
    );
}

/// The daemon died after the last Work was saved as `Done` and before the Plan
/// was completed.
#[tokio::test]
async fn a_restart_completes_a_plan_whose_works_are_all_done() {
    let td = TempDir::new().unwrap();
    let init = std::process::Command::new("git")
        .arg("-C")
        .arg(td.path())
        .args(["init", "-q"])
        .status()
        .unwrap();
    assert!(init.success());
    let ctx = ctx_for_test(td.path().to_path_buf()).await;
    let mut plan = Plan::new("crashed-before-complete".to_string());
    plan.status = PlanStatus::Active;
    let mut last = Work::new(plan.id.clone(), "last".to_string());
    last.status = WorkStatus::Done;
    ctx.store.plans().create(plan.clone()).await.unwrap();
    ctx.store.works().create(last).await.unwrap();

    crate::daemon::startup::reconcile(&ctx, false).await.unwrap();

    assert_eq!(
        ctx.store.plans().get(&plan.id).await.unwrap().status,
        PlanStatus::Complete
    );
}
