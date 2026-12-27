//! What happens when the attempt is over and the model did not end it.

use tracing::{instrument, warn};

use context::ContextBuilder;
use domain::{Bundle, FailureCause, Work};
use llm::LlmClient;
use worktree::Worktree;

use super::{AttemptStore, Deps, ImplementerError, list_paths, over_commit_limit};
use crate::dispatch::{
    CommitContext, ToolExecutor, compute_loc_changed, git_diff_name_only, git_status_porcelain, has_net_diff,
    rev_parse_head, run_git,
};
use crate::evidence::{RunLog, ScopeSnapshot};

/// Commit the changes in the Work's scope and return an unsaved Bundle with
/// `force_proposed: true`, because the model never called `propose_bundle`.
/// `reason` says why the attempt ends; the claim and the commit carry it. `cause`
/// is the same for the records, when there is no Bundle.
///
/// It escalates instead when there are too many files or one is too large, when
/// nothing differs from the base (an empty Bundle would become the Work's newest
/// one and hide the work of an earlier attempt from the next retry), and when
/// the model committed files out of scope itself.
#[instrument(
    level = "info",
    skip_all,
    fields(
        work_id = %work.id,
        worktree_path = %worktree.path().display(),
        reason,
        max_force_propose_files = deps.config.max_force_propose_files,
        max_force_propose_file_size_bytes = deps.config.max_force_propose_file_size_bytes,
    ),
    err,
)]
pub(super) async fn propose<L, T, S, C>(
    work: &Work,
    worktree: &Worktree,
    deps: &Deps<L, T, S, C>,
    commit_ctx: &CommitContext,
    mut run_log: RunLog,
    reason: &str,
    cause: FailureCause,
) -> Result<Bundle, ImplementerError>
where
    L: LlmClient,
    T: ToolExecutor,
    S: AttemptStore,
    C: ContextBuilder,
{
    // Route force-propose through the same
    // `git_status_porcelain` -> `partition_by_scope` -> `git commit
    // --only` pipeline as `commit_changes`. The old `git add -u` + plain
    // commit folded in any pre-staged junk (the `.venv`-class index leak
    // scoped staging was built to kill) and was invisible to the
    // file-count / size guard. The guard now runs against the in-scope
    // set that actually gets committed.
    let dirty = git_status_porcelain(worktree.path()).await?;
    let (in_scope, out_of_scope) = crate::scope::partition_by_scope(&dirty, &work.files);
    if !out_of_scope.is_empty() {
        warn!(out_of_scope = ?out_of_scope, "force_propose: dropping out-of-scope dirty paths");
    }
    if let Some(excess) = over_commit_limit(worktree.path(), &in_scope, &deps.config).await {
        return Err(ImplementerError::ended(
            cause,
            format!("{reason}, and the force-propose guard tripped: {excess}"),
        ));
    }

    let head_before = rev_parse_head(worktree.path()).await.ok();

    if !in_scope.is_empty() {
        let before = ScopeSnapshot::take(worktree.path(), &work.files).await;
        let mut add_args: Vec<&str> = vec!["add", "--"];
        add_args.extend(in_scope.iter().map(String::as_str));
        run_git(worktree.path(), &add_args).await?;
        let mut commit_args: Vec<String> = vec![
            "commit".into(),
            "--only".into(),
            "--message".into(),
            format!("force-propose: {reason}"),
        ];
        commit_args.extend(commit_ctx.commit_args());
        commit_args.push("--".into());
        commit_args.extend(in_scope.iter().cloned());
        let arg_refs: Vec<&str> = commit_args.iter().map(String::as_str).collect();
        run_git(worktree.path(), &arg_refs).await?;
        // A hook of the target can change what it commits.
        let after = ScopeSnapshot::take(worktree.path(), &work.files).await;
        if after.changed_since(&before) {
            run_log.files_changed("force_propose");
        }
    }

    if !worktree.sha().is_empty() && !has_net_diff(worktree.path(), worktree.sha()).await? {
        warn!(out_of_scope = ?out_of_scope, "force_propose: empty net diff; escalating without a Bundle");
        // Commits that cancel each other out are something else than none.
        let has_commits = rev_parse_head(worktree.path()).await? != worktree.sha();
        let cause = if has_commits { FailureCause::NothingToPropose } else { cause };
        return Err(ImplementerError::ended(
            cause,
            format!(
                "{reason}, with no in-scope change against the base (out-of-scope paths left behind: {out_of_scope:?})"
            ),
        ));
    }

    let head_after = rev_parse_head(worktree.path()).await.ok();
    let loc_changed = if !worktree.sha().is_empty() {
        compute_loc_changed(worktree.path(), worktree.sha()).await.ok()
    } else {
        None
    };
    // Populate bundle.paths from the full branch-vs-base diff
    // so the reviewer's diff filter and the integrator's collision
    // detector see every path this force-proposed bundle touches - the
    // bundle class that most deserves the scrutiny.
    let branch_paths = if worktree.sha().is_empty() {
        Vec::new()
    } else {
        git_diff_name_only(worktree.path(), worktree.sha()).await?
    };
    // `propose_bundle` checks the same: the model can commit on its own.
    let committed_out_of_scope = crate::scope::out_of_scope_paths(&branch_paths, &work.files);
    if !committed_out_of_scope.is_empty() {
        warn!(paths = ?committed_out_of_scope, "force_propose: the branch touches out-of-scope paths; no Bundle");
        return Err(ImplementerError::ended(
            FailureCause::OutOfScope,
            format!(
                "{reason}, and this branch has commits outside the Work's `files` scope: {}",
                list_paths(&committed_out_of_scope)
            ),
        ));
    }

    let mut bundle = Bundle::new(
        work.id.clone(),
        worktree.branch().to_string(),
        vec![format!("force_proposed: {reason}, without propose_bundle")],
    );
    bundle.force_proposed = true;
    bundle.recorded_runs = run_log.into_recorded();
    bundle.head_commit = head_after.or(head_before);
    bundle.base_commit = if worktree.sha().is_empty() { None } else { Some(worktree.sha().to_string()) };
    bundle.paths = branch_paths;
    bundle.dropped_paths = crate::scope::recorded_dropped_paths(&out_of_scope);
    bundle.loc_changed = loc_changed;
    Ok(bundle)
}
