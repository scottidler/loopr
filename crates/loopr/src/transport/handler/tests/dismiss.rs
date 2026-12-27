//! `audit.dismiss`: which finding can be overruled, and when.

use domain::{Audit, AuditCheck, AuditFinding, AuditOutcome, Plan, PlanStatus};
use ipc::AuditDismissResult;
use serde_json::json;

use super::*;

fn finding(defect: &str, blocking: bool) -> AuditFinding {
    AuditFinding {
        defect: defect.to_string(),
        blocking,
        ..AuditFinding::default()
    }
}

/// A stalled Plan with one audit: two findings that block, and one that does not.
async fn audited(ctx: &DaemonContext<AnthropicClient>) -> Audit {
    let mut plan = Plan::new("- a list".to_string());
    plan.status = PlanStatus::Stalled;
    ctx.store.plans().create(plan.clone()).await.unwrap();
    let mut audit = Audit::new(plan.id, 1, None, "c1".to_string());
    audit.outcome = Some(AuditOutcome::Reviewed);
    audit.findings = vec![
        finding("a typo", false),
        finding("it deletes", true),
        finding("it hangs", true),
    ];
    audit.checks = vec![AuditCheck {
        kind: Default::default(),
        command: "make test".to_string(),
        exit_code: 2,
        output: String::new(),
    }];
    ctx.store.audits().create(audit.clone()).await.unwrap();
    audit
}

async fn ask(
    ctx: &Arc<DaemonContext<AnthropicClient>>,
    audit: &Audit,
    finding: usize,
    reason: &str,
) -> Result<AuditDismissResult, String> {
    let request = DaemonRequest {
        id: 1,
        method: "audit.dismiss".into(),
        params: json!({ "audit_id": audit.id.to_string(), "finding": finding, "reason": reason }),
    };
    let answer = dispatch(&request, &mut HandshakeState::Complete, ctx).await;
    match answer.error {
        Some(e) => Err(e.message()),
        None => Ok(serde_json::from_value(answer.result.unwrap()).unwrap()),
    }
}

async fn reasons(ctx: &DaemonContext<AnthropicClient>, audit: &Audit) -> Vec<Option<String>> {
    let audit = ctx.store.audits().get(&audit.id).await.unwrap();
    audit.findings.into_iter().map(|f| f.dismissed).collect()
}

#[tokio::test]
async fn a_dismissal_is_stored_and_says_what_is_left() {
    let (_dir, ctx) = stub_ctx().await;
    let audit = audited(&ctx).await;
    let said = ask(&ctx, &audit, 2, " the plan allows it\n").await.unwrap();
    assert_eq!(
        (said.finding, said.defect.as_str(), said.reason.as_str()),
        (2, "it deletes", "the plan allows it")
    );
    assert_eq!(
        said.still_open,
        [
            "[3] it hangs",
            "the configured check `make test` is red, and cannot be dismissed"
        ]
    );
    assert!(
        said.next
            .contains(&format!("`loopr plan override {} --to active`", audit.plan_id)),
        "{}",
        said.next
    );
    assert_eq!(
        reasons(&ctx, &audit).await,
        [None, Some("the plan allows it".to_string()), None]
    );
}

#[tokio::test]
async fn what_cannot_be_overruled_is_refused_and_changes_nothing() {
    let (_dir, ctx) = stub_ctx().await;
    let audit = audited(&ctx).await;
    for (finding, reason, why) in [
        (1, "no", "finding 1 does not block"),
        (0, "no", "has no finding 0. Its findings go from 1 to 3"),
        (4, "no", "has no finding 4"),
        (2, " \n", "the reason is empty"),
    ] {
        let refused = ask(&ctx, &audit, finding, reason).await.unwrap_err();
        assert!(refused.contains(why), "{why}: {refused}");
    }
    assert_eq!(reasons(&ctx, &audit).await, [None, None, None]);

    ask(&ctx, &audit, 2, "the plan allows it").await.unwrap();
    let again = ask(&ctx, &audit, 2, "really").await.unwrap_err();
    assert!(
        again.contains("dismissed already. The reason: the plan allows it"),
        "{again}"
    );

    let mut next = Audit::new(audit.plan_id.clone(), 2, None, "c2".to_string());
    next.findings = vec![finding("it hangs", true)];
    ctx.store.audits().create(next.clone()).await.unwrap();
    let old = ask(&ctx, &audit, 3, "late").await.unwrap_err();
    assert!(old.contains(&format!("That is {}", next.id)), "{old}");

    // It has no result, and its Plan has stalled: nobody writes it.
    ctx.runners.lock().await.insert_for_test(&audit.plan_id);
    let running = ask(&ctx, &next, 1, "early").await.unwrap_err();
    assert!(running.contains("still running"), "{running}");
    *ctx.runners.lock().await = Default::default();
    ask(&ctx, &next, 1, "it does not").await.unwrap();
}
