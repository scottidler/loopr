//! `record.get` of a Plan with an Intent.

use super::*;

#[tokio::test]
async fn record_get_plan_has_the_items_of_its_intent() {
    let (_td, ctx) = stub_ctx().await;
    let plan = domain::Plan::new("## Intent\n- it is short\n\n## Goals\n- a list\n".to_string());
    let plan_id = plan.id.clone();
    ctx.store.plans().create(plan).await.unwrap();

    let mut state = HandshakeState::Complete;
    let req = DaemonRequest {
        id: 81,
        method: "record.get".into(),
        params: serde_json::json!({ "id": plan_id.to_string() }),
    };
    let resp = dispatch(&req, &mut state, &ctx).await;
    let result: ipc::RecordResult = serde_json::from_value(resp.result.expect("result")).unwrap();
    match result {
        ipc::RecordResult::Plan(p) => assert_eq!(p.intent, ["it is short"]),
        other => panic!("expected RecordResult::Plan, got {other:?}"),
    }
}
