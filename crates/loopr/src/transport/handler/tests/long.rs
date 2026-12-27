//! A Plan whose record is too long for one answer.

use super::*;

/// Also one that was accepted before loopr measured the record at `plan.create`.
#[tokio::test]
async fn a_plan_that_is_too_long_for_one_answer_is_shown_with_its_texts_cut() {
    let (_td, ctx) = stub_ctx().await;
    let plan = domain::Plan::new("x".repeat(ipc::MAX_LINE_BYTES));
    ctx.store.plans().create(plan.clone()).await.unwrap();
    let req = DaemonRequest {
        id: 90,
        method: "record.get".into(),
        params: serde_json::json!({ "id": plan.id.to_string() }),
    };
    let resp = dispatch(&req, &mut HandshakeState::Complete, &ctx).await;
    assert!(serde_json::to_string(&resp).unwrap().len() < ipc::MAX_LINE_BYTES);
    match serde_json::from_value(resp.result.unwrap()).unwrap() {
        RecordResult::Plan(shown) => assert!(shown.plan.goal.contains("[... cut"), "{}", shown.plan.goal.len()),
        other => panic!("{other:?}"),
    }
}

#[tokio::test]
async fn a_plan_whose_record_cannot_fit_is_not_created() {
    let (_td, ctx) = stub_ctx().await;
    let goal = format!("{}:\n{}", "l".repeat(1_100), "- a\n".repeat(1_000));
    let doc =
        format!("# A shop\n\n### Phase 1: Cart\n- Keep it\n- **Success criteria:** kept\n\n## References\n\n{goal}");
    for (method, params) in [
        ("plan.create", serde_json::json!({ "goal": goal })),
        (
            "plan.create_doc",
            serde_json::json!({ "doc": doc, "repo": "acme/shop" }),
        ),
    ] {
        let req = DaemonRequest {
            id: 91,
            method: method.into(),
            params,
        };
        let resp = dispatch(&req, &mut HandshakeState::Complete, &ctx).await;
        let error = resp.error.expect("refused").to_string();
        assert!(
            error.contains("the plan is too big: its record can grow to "),
            "{error}"
        );
    }
    assert!(ctx.store.plans().list().await.unwrap().is_empty());
}
