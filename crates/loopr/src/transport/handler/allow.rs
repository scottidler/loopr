//! `work.allow`: the operator adds a file to a blocked phase, with or without a question of
//! the Work.

use std::str::FromStr;

use domain::{
    AnsweredBy, FileAnswer, FileRequest, Role, TargetKind, Work, WorkId, WorkStatus, now_millis, scope_allows,
    scope_names,
};
use integrator::branch_of;
use ipc::{WorkAllowParams, WorkAllowResult};
use store::WorkUpdateSink;
use tools::path::invalid_file;

use super::*;

/// Nothing here starts the Work: the operator orders that when every file is added.
#[instrument(
    name = "ipc.work_allow",
    level = "info",
    skip_all,
    fields(request_id = id, work_id = %params.work_id, path = %params.path),
)]
pub(super) async fn handle_work_allow<L>(
    id: u64,
    params: WorkAllowParams,
    ctx: &Arc<DaemonContext<L>>,
) -> DaemonResponse
where
    L: LlmClient + Send + Sync + 'static,
{
    let allowed = allow(params, ctx).await;
    if let Err(e) = &allowed {
        warn!(request_id = id, error = %e, "work.allow: refused");
    }
    answer(id, "work.allow", allowed)
}

async fn allow<L>(params: WorkAllowParams, ctx: &Arc<DaemonContext<L>>) -> Result<WorkAllowResult, RpcError>
where
    L: LlmClient + Send + Sync + 'static,
{
    let WorkAllowParams { work_id, path, reason } = params;
    let reason = reason.trim().to_string();
    if reason.is_empty() {
        return Err(RpcError::InvalidParams("the reason is empty".to_string()));
    }
    let Ok(id) = WorkId::from_str(&work_id);
    let refused = |why: String| Err(RpcError::InvalidRequest(format!("work allow refused: {why}")));
    let mut lost = 0;
    loop {
        let mut work = ctx.store.works().get_settled(&id).await.map_err(map_store_error)?;
        let plan = ctx.store.plans().get(&work.parent_id).await.map_err(map_store_error)?;
        if plan.doc.is_none() || work.fixes_audit.is_some() {
            return refused(format!(
                "{id} builds no phase of a planning doc, and only the files of a phase can grow"
            ));
        }
        if work.status != WorkStatus::Blocked {
            return refused(format!(
                "{id} is {}. A file can only be added while its Work is blocked",
                work.status
            ));
        }
        let phases = ctx.store.works().list_by_parent_id(&work.parent_id).await;
        let phases = phases.map_err(map_store_error)?;
        // A folder is not enough for a new file that another phase lists by its name.
        let is_of_another = phases.iter().any(|w| w.id != id && scope_names(&w.files, &path));
        if scope_names(&work.files, &path) || (scope_allows(&work.files, &path) && !is_of_another) {
            return Ok(told(&work, path, false));
        }
        if let Some(why) = invalid_on_the_branch(ctx, &plan, &path).await? {
            return refused(format!("{path:?} cannot be added: {why}"));
        }

        let version = work.updated_at;
        let asked = work.open_questions().find(|request| request.path == path).cloned();
        work.files.push(path.clone());
        work.file_requests.push(FileRequest {
            attempt: work.attempt_count,
            call: None,
            path: path.clone(),
            reason: asked.as_ref().and_then(|request| request.reason.clone()),
            without_it: asked.and_then(|request| request.without_it),
            answer: FileAnswer::Allow,
            answer_text: reason.clone(),
            answered_by: AnsweredBy::Operator,
            answered_at: now_millis(),
            serves: None,
            sentences: Vec::new(),
            against: None,
        });
        // Not through the fanout, which would say that the Work was blocked again.
        let saved = WorkUpdateSink::update(&*ctx.store, work.clone(), version, Role::Director, TargetKind::Normal);
        match saved.await {
            Ok(updated_at) => work.updated_at = updated_at,
            Err(store::WorkUpdateError::Stale { .. }) if lost < LOST_AGAINST_LOOPR => {
                lost += 1;
                continue;
            }
            Err(e) => return Err(RpcError::Internal(e.to_string())),
        }
        ctx.summary_fanout.refresh_work(&work).await;
        ctx.summary_fanout
            .emit_file_requests(&work, work.file_requests.len() - 1);
        info!(work_id = %id, %path, %reason, "work.allow: the operator has added a file");
        return Ok(told(&work, path, true));
    }
}

/// Why no Work can get `path`, by what the branch of the Plan has there. A blocked Work has
/// no checkout, and the target can have another branch checked out.
async fn invalid_on_the_branch<L>(
    ctx: &Arc<DaemonContext<L>>,
    plan: &domain::Plan,
    path: &str,
) -> Result<Option<String>, RpcError>
where
    L: LlmClient + Send + Sync + 'static,
{
    let unknown = |why: String| RpcError::Internal(format!("the branch of the Plan could not be read: {why}"));
    let branch = branch_of(plan, &ctx.target, &ctx.integrator_config).await;
    let branch = branch.map_err(|e| unknown(e.to_string()))?;
    let commit = if branch == "HEAD" {
        branch
    } else {
        git::tip_of(&ctx.target, &branch)
            .await
            .map_err(|e| unknown(e.to_string()))?
    };
    let (target, denied, path) = (ctx.target.clone(), ctx.path_deny_patterns.clone(), path.to_string());
    let look = move || invalid_file(&path, &denied, |path| git::found_in(&target, &commit, path));
    tokio::task::spawn_blocking(look)
        .await
        .map_err(|e| unknown(e.to_string()))
}

fn told(work: &Work, path: String, added: bool) -> WorkAllowResult {
    let (id, plan) = (&work.id, &work.parent_id);
    let files: Vec<String> = work.open_questions().map(|r| format!("`{}`", r.path)).collect();
    let open = match files.is_empty() {
        true => String::new(),
        false => format!("{id} still asks for {}. ", files.join(", ")),
    };
    WorkAllowResult {
        work: work.into(),
        path,
        added,
        next: format!(
            "{open}`loopr work override {id} --status ready` orders the next attempt, and `loopr plan override {plan} \
             --to active` starts it when the Plan is stalled"
        ),
    }
}
