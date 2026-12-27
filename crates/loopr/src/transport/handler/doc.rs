//! `plan.create_doc`: a Plan from a planning doc.

use domain::Plan;
use ipc::{PlanCreateDocParams, RpcError};

/// The new Plan. It keeps the text, so that what happens to the file afterwards has no
/// effect.
pub(super) fn plan_from(params: PlanCreateDocParams) -> Result<Plan, RpcError> {
    if let Some(why) = ipc::too_long(&params.doc) {
        return Err(RpcError::InvalidParams(why));
    }
    let doc = decomposer::read_doc(&params.doc, &params.repo).map_err(|e| RpcError::InvalidParams(e.to_string()))?;
    let source = doc.source(&params.repo);
    let mut plan = Plan::new(params.doc);
    plan.doc = Some(source);
    Ok(plan)
}

#[cfg(test)]
mod tests;
