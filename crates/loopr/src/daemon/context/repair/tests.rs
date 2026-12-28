#![allow(clippy::unwrap_used)]

use domain::{AuditId, FailureCause, Plan, WorkId};
use llm::AnthropicClient;
use tempfile::TempDir;

use super::*;
use crate::daemon::context::tests::shutdown::ctx_for_test;

/// The repair of an audit that is Blocked after its last attempt, with this cause.
async fn blocked(ctx: &DaemonContext<AnthropicClient>, plan: &Plan, cause: FailureCause) -> Work {
    let mut work = Work::new(plan.id.clone(), "repair".to_string());
    work.fixes_audit = Some(AuditId::new());
    work.status = WorkStatus::Blocked;
    work.attempt_count = ctx.director_config.max_work_attempts;
    work.blocked_cause = Some(cause);
    ctx.store.works().create(work.clone()).await.unwrap();
    work
}

#[tokio::test]
async fn a_repair_that_is_over_is_abandoned_with_the_reason() {
    let dir = TempDir::new().unwrap();
    let ctx = ctx_for_test(dir.path().to_path_buf()).await;
    let plan = Plan::new("a list".to_string());
    ctx.store.plans().create(plan.clone()).await.unwrap();
    let over = blocked(&ctx, &plan, FailureCause::ChangesRequested).await;
    let of_the_machine = blocked(&ctx, &plan, FailureCause::environment("make")).await;

    ctx.give_up_ended_repairs(&plan.id).await.unwrap();
    let now = async |id: &WorkId| ctx.store.works().get(id).await.unwrap();
    let given_up = now(&over.id).await;
    assert_eq!(given_up.status, WorkStatus::Abandoned);
    let why = "loopr gave this repair up: its 3 attempts are used up".to_string();
    assert_eq!(given_up.failure_reason, Some(FailureReason::Other(why)));
    assert_eq!(now(&of_the_machine.id).await.status, WorkStatus::Blocked);
}

/// For example by the operator, who orders one more attempt.
#[tokio::test]
async fn a_repair_that_somebody_has_moved_is_left_alone() {
    let dir = TempDir::new().unwrap();
    let ctx = ctx_for_test(dir.path().to_path_buf()).await;
    let plan = Plan::new("a list".to_string());
    ctx.store.plans().create(plan.clone()).await.unwrap();
    let seen = blocked(&ctx, &plan, FailureCause::ChangesRequested).await;
    let mut moved = seen.clone();
    let (sink, role) = (&*ctx.summary_fanout, Role::Director);
    transition_and_persist_work(sink, &mut moved, WorkStatus::Ready, role, true, &ctx.snapshot)
        .await
        .unwrap();
    let given_up = ctx.give_up_repair(seen, GivenUp::AttemptsUsedUp(3)).await.unwrap();
    assert!(!given_up);
    assert_eq!(
        ctx.store.works().get(&moved.id).await.unwrap().status,
        WorkStatus::Ready
    );
}
