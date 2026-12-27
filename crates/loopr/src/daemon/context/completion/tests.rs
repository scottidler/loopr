#![allow(clippy::unwrap_used)]

use std::time::Duration;

use agents::WorkSpawner;
use domain::{Plan, WorkId};
use llm::AnthropicClient;
use tempfile::TempDir;

use super::*;
use crate::daemon::context::DaemonSpawner;
use crate::daemon::context::tests::shutdown::{ctx_for_test, one_commit_repo};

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

/// A repo with one commit, and a Plan on its `main` with a Work per status.
async fn finished_but_for(statuses: &[WorkStatus]) -> (TempDir, Arc<DaemonContext<AnthropicClient>>, Plan, Vec<Work>) {
    let td = TempDir::new().unwrap();
    let base = one_commit_repo(td.path());
    let ctx = ctx_for_test(td.path().to_path_buf()).await;
    let mut plan = Plan::new("last-work".to_string());
    plan.branch = Some("main".to_string());
    plan.base_commit = Some(base);
    ctx.store.plans().create(plan.clone()).await.unwrap();
    let mut works = Vec::new();
    for status in statuses {
        let mut work = Work::new(plan.id.clone(), status.to_string());
        work.status = *status;
        ctx.store.works().create(work.clone()).await.unwrap();
        works.push(work);
    }
    (td, ctx, plan, works)
}

async fn is_now(ctx: &DaemonContext<AnthropicClient>, plan: &Plan, status: PlanStatus) {
    wait_until(&format!("the Plan is {status}"), async || {
        ctx.store.plans().get(&plan.id).await.unwrap().status == status
    })
    .await;
}

/// `end` ends the last open Work. The registry is held meanwhile, so no runner
/// can take the Plan further than to its audit.
async fn leads_to_the_audit(
    ctx: &Arc<DaemonContext<AnthropicClient>>,
    plan: &Plan,
    end: impl Future<Output = ()> + Send + 'static,
) {
    let registry = ctx.runners.lock().await;
    let ending = tokio::spawn(end);
    is_now(ctx, plan, PlanStatus::Auditing).await;
    drop(registry);
    ending.await.unwrap();
    is_now(ctx, plan, PlanStatus::Complete).await;
    let audits = ctx.store.audits().list_by_plan_id(&plan.id).await.unwrap();
    assert_eq!(audits.len(), 1);
    // No Work changed anything, so the audited commit is the first one.
    assert_eq!(Some(&audits[0].head_commit), plan.base_commit.as_ref());
    assert_eq!(audits[0].base_commit, plan.base_commit);
    assert_eq!(audits[0].outcome, Some(domain::AuditOutcome::Skipped));
}

#[tokio::test]
async fn a_done_written_by_the_director_leads_to_the_audit() {
    let (_td, ctx, plan, works) = finished_but_for(&[WorkStatus::Integrated]).await;
    let spawner = DaemonSpawner(Arc::clone(&ctx));
    let last = works[0].id.clone();
    let end = async move { spawner.override_work(last, WorkStatus::Done, "reconcile".to_string()) };
    leads_to_the_audit(&ctx, &plan, end).await;
}

/// It completed nothing before. The Plan waited for the next pass of a Director,
/// and without one for the next start of the daemon.
#[tokio::test]
async fn giving_up_the_last_open_work_leads_to_the_audit() {
    for given_up in [WorkStatus::Abandoned, WorkStatus::Superseded] {
        let (_td, ctx, plan, works) = finished_but_for(&[WorkStatus::Done, WorkStatus::Blocked]).await;
        let spawner = DaemonSpawner(Arc::clone(&ctx));
        let last = works[1].id.clone();
        let end = async move { spawner.override_work(last, given_up, "not worth it".to_string()) };
        leads_to_the_audit(&ctx, &plan, end).await;
    }
}

#[tokio::test]
async fn an_open_work_or_no_result_begins_no_audit() {
    for statuses in [
        &[WorkStatus::Done, WorkStatus::Blocked][..],
        &[WorkStatus::Abandoned][..],
        &[][..],
    ] {
        let (_td, ctx, plan, _) = finished_but_for(statuses).await;
        assert_eq!(begin_audit_if_finished(&ctx, &plan.id).await, Ok(false), "{statuses:?}");
        let status = ctx.store.plans().get(&plan.id).await.unwrap().status;
        assert_eq!(status, PlanStatus::Active, "{statuses:?}");
    }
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

/// The daemon died after the last Work was saved as `Done` and before the audit
/// began.
#[tokio::test]
async fn a_restart_completes_a_plan_whose_works_are_all_done() {
    let (_td, ctx, plan, _) = finished_but_for(&[WorkStatus::Done]).await;
    crate::daemon::startup::reconcile(&ctx, false).await.unwrap();
    is_now(&ctx, &plan, PlanStatus::Complete).await;
}
