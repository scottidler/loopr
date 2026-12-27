//! `work.override`: what follows an order of the operator.

use domain::{FailureCause, Plan, Work, WorkStatus};

use llm::LlmClient;

use super::*;

async fn order<L: LlmClient + Send + Sync + 'static>(ctx: &Arc<DaemonContext<L>>, work: &Work, status: &str) -> Work {
    let req = DaemonRequest {
        id: 90,
        method: "work.override".into(),
        params: serde_json::json!({ "work_id": work.id.to_string(), "target_status": status }),
    };
    let resp = dispatch(&req, &mut HandshakeState::Complete, ctx).await;
    assert!(resp.error.is_none(), "{:?}", resp.error);
    let answered: ipc::WorkOverrideResult = serde_json::from_value(resp.result.unwrap()).unwrap();
    let saved = ctx.store.works().get(&work.id).await.unwrap();
    assert_eq!(
        (answered.work.status, answered.work.updated_at),
        (saved.status, saved.updated_at)
    );
    saved
}

/// Without it, they wait as `Pending` until the next start of the daemon.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn giving_up_a_work_blocks_what_depends_on_it() {
    for status in ["abandoned", "superseded"] {
        let (_td, ctx) = stub_ctx().await;
        let plan = Plan::new("- a goal".to_string());
        let mut given_up = Work::new(plan.id.clone(), "first".to_string());
        given_up.status = WorkStatus::Blocked;
        let mut second = Work::new(plan.id.clone(), "second".to_string());
        second.dependencies = vec![given_up.id.clone()];
        let mut third = Work::new(plan.id.clone(), "third".to_string());
        third.dependencies = vec![second.id.clone()];
        ctx.store.plans().create(plan).await.unwrap();
        for work in [&given_up, &second, &third] {
            ctx.store.works().create(work.clone()).await.unwrap();
        }
        order(&ctx, &given_up, status).await;
        for dependent in [second, third] {
            let after = ctx.store.works().get(&dependent.id).await.unwrap();
            assert_eq!(after.status, WorkStatus::Blocked, "{status}: {}", after.title);
            assert_eq!(after.blocked_cause, Some(FailureCause::DependencyGaveUp));
            assert!(after.blocked_reason.unwrap().contains(given_up.id.as_ref()));
        }
    }
}
