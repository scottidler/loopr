//! `audit.dismiss`: the operator overrules one finding of a final audit.

use std::str::FromStr;

use domain::{AuditId, PlanStatus};
use ipc::{AuditDismissParams, AuditDismissResult};

use super::*;

/// Nothing here starts the Plan again: after a stall, the operator revives it when
/// everything is dismissed that should be.
#[instrument(
    name = "ipc.audit_dismiss",
    level = "info",
    skip_all,
    fields(request_id = id, audit_id = %params.audit_id, finding = params.finding),
)]
pub(super) async fn handle_audit_dismiss<L>(
    id: u64,
    params: AuditDismissParams,
    ctx: &Arc<DaemonContext<L>>,
) -> DaemonResponse
where
    L: LlmClient + Send + Sync + 'static,
{
    match dismiss(params, ctx).await {
        Ok(result) => match serde_json::to_value(&result) {
            Ok(v) => DaemonResponse::ok(id, v),
            Err(e) => DaemonResponse::err(id, RpcError::Internal(format!("serialize audit.dismiss: {e}"))),
        },
        Err(e) => {
            warn!(request_id = id, error = %e, "audit.dismiss: refused");
            DaemonResponse::err(id, e)
        }
    }
}

async fn dismiss<L>(params: AuditDismissParams, ctx: &Arc<DaemonContext<L>>) -> Result<AuditDismissResult, RpcError>
where
    L: LlmClient + Send + Sync + 'static,
{
    let AuditDismissParams {
        audit_id,
        finding: number,
        reason,
    } = params;
    let reason = reason.trim().to_string();
    if reason.is_empty() {
        return Err(RpcError::InvalidParams("the reason is empty".to_string()));
    }
    let Ok(id) = AuditId::from_str(&audit_id);
    let plan_id = ctx.store.audits().get(&id).await.map_err(map_store_error)?.plan_id;

    // While it is locked, no audit of a Plan without a runner begins or goes on, and no Work
    // is ordered from the findings.
    let runners = ctx.runners.lock().await;
    let audits = ctx.store.audits().list_by_plan_id(&plan_id).await;
    let audits = audits.map_err(map_store_error)?;
    let refused = |why: String| Err(RpcError::InvalidRequest(why));
    let mut audit = match audits.into_iter().next_back() {
        Some(last) if last.id == id => last,
        Some(last) => {
            return refused(format!(
                "{id} is not the last audit of its Plan. That is {}, and only its findings count",
                last.id
            ));
        }
        None => return Err(RpcError::NotFound(format!("audits/{id}"))),
    };
    // Its runner would overwrite the dismissal, or lose what it has just found.
    if audit.outcome.is_none() && runners.has(&plan_id) {
        return refused(format!(
            "{id} is still running. Dismiss a finding when the Plan has stalled"
        ));
    }
    let count = audit.findings.len();
    let Some(finding) = number.checked_sub(1).and_then(|at| audit.findings.get_mut(at)) else {
        return refused(format!(
            "{id} has no finding {number}. Its findings go from 1 to {count}"
        ));
    };
    if let Some(before) = &finding.dismissed {
        return refused(format!("finding {number} is dismissed already. The reason: {before}"));
    }
    if !finding.blocking && !finding.needs_opinion() {
        return refused(format!(
            "finding {number} does not block, so there is nothing to overrule"
        ));
    }
    finding.dismissed = Some(reason.clone());
    let defect = finding.defect.clone();
    let version = audit.updated_at;
    ctx.store
        .audits()
        .update(audit.clone(), version)
        .await
        .map_err(map_store_error)?;
    drop(runners);
    if let Some(shown) = ctx.summary_fanout.refresh_audit(&plan_id).await {
        ctx.summary_fanout.emit_audit_event("audit.dismissed", &plan_id, &shown);
    }
    info!(audit_id = %id, finding = number, %reason, "audit.dismiss: the operator has overruled a finding");

    let waiting = (1..).zip(&audit.findings).filter(|(_, f)| f.needs_opinion());
    let findings = audit.numbered_open_findings().chain(waiting);
    let findings = findings.map(|(number, f)| format!("[{number}] {}", context::one_line(&f.defect)));
    let checks = audit.red_checks().map(|check| {
        format!(
            "the configured check `{}` is red, and cannot be dismissed",
            check.command
        )
    });
    let status = ctx.store.plans().get(&plan_id).await.map_err(map_store_error)?.status;
    let next = match status {
        PlanStatus::Stalled => format!("`loopr plan override {plan_id} --to active` goes on with the Plan"),
        PlanStatus::Active => {
            "the Work that repairs this audit goes on, and its review does not run this proof any more".to_string()
        }
        other => format!("the Plan is {other}, and goes on by itself"),
    };
    Ok(AuditDismissResult {
        audit_id: id.to_string(),
        finding: number,
        defect,
        reason,
        still_open: findings.chain(checks).collect(),
        next,
    })
}
