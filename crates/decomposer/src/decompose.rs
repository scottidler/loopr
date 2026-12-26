//! The main `decompose<L: LlmClient>` function. Orchestrates:
//!
//! 1. Workspace file-tree collection (`tree::collect_workspace_tree`).
//! 2. Prompt assembly (`prompt::assemble_system` / `assemble_user`).
//! 3. LLM call via `LlmClient::complete_with_tool` with the
//!    `submit_decomposition` schema, plus one retry with the error
//!    interpolated into the user message on any `LlmError`.
//! 4. Tool-call input deserialization to `DecomposeResponse`.
//! 5. Validation: non-empty children, no empty titles, no duplicates
//!    after normalization, non-blank per-child `content`, non-empty
//!    per-child `files` scope, valid scope paths.
//! 6. Title-to-`WorkId` mint, dep-graph cycle detection, dep
//!    resolution.
//! 7. Build `Vec<Work>` with pre-minted ids, resolved deps, and non-
//!    empty acceptance criteria (falling back to extraction from
//!    `content` when the LLM didn't populate the array). Each Work keeps
//!    its `content`, unchanged, as `brief`.
//!
//! The function is pure with respect to the store: no persistence.
//! The caller (`loopr`'s `plan.create` handler) is responsible for
//! `store.works().create_many(works)`.

use std::collections::{HashMap, HashSet};
use std::path::Path;

use tracing::{info, instrument, warn};

use context::PromptLoader;
use domain::{AcceptanceCriteria, GraphError, Plan, Work, WorkGraph, WorkId};
use llm::{CallContext, LlmClient, ToolCall};

use crate::config::DecomposerConfig;
use crate::error::DecomposerError;
use crate::prompt::{assemble_system, assemble_user};
use crate::resolve::{normalize, resolve_deps};
use crate::tool::{DecomposeChild, DecomposeResponse, submit_decomposition_schema};
use crate::tree::collect_workspace_tree;

/// Decompose a `Plan` into a batch of child `Work`s.
///
/// Contract: `plan` is already validated by the caller (its
/// `PlanStatus` is `Active`), `target` exists as a directory, `llm`
/// is a live client. On success, every returned `Work` has:
/// - `parent_id == plan.id`
/// - `status == WorkStatus::Pending`
/// - `dependencies` resolved to concrete `WorkId`s pointing at
///   siblings in the same batch
/// - `acceptance_criteria` non-empty (LLM-provided or extracted from
///   content's `## Acceptance Criteria` section)
///
/// On any failure, returns without side effects. A single retry covers
/// BOTH a transient LLM error and a post-parse validation error: the
/// first failure (LLM or validation) re-prompts with the error text
/// interpolated into the user message, then a second failure bails.
/// `DecomposerError` surfaces the final failure.
#[instrument(level = "info", skip_all, fields(
    plan_id = %plan.id,
    goal_len = plan.goal.len(),
    child_count = tracing::field::Empty,
    outcome = tracing::field::Empty,
))]
pub async fn decompose<L: LlmClient>(
    plan: &Plan,
    target: &Path,
    llm: &L,
    config: &DecomposerConfig,
) -> Result<Vec<Work>, DecomposerError> {
    let span = tracing::Span::current();

    let tree = match collect_workspace_tree(target) {
        Ok(t) => t,
        Err(e) => {
            span.record("outcome", "workspace_scan_failed");
            return Err(e);
        }
    };

    let loader = PromptLoader::for_target(target)?;
    let system = assemble_system(&loader, &tree)?;
    let first_user = assemble_user(&loader, &plan.goal, None)?;

    // Unified attempt loop. A single retry covers BOTH a transient LLM
    // error and a post-parse validation error (bullet 12): the first
    // failure re-prompts with the error text interpolated into the user
    // message via `assemble_user(goal, Some(err))`, then the second
    // failure bails. Pre-fix the seven validation errors bailed
    // immediately, never triggering the retry the error machinery,
    // comments, and design doc all promised.
    let mut user: String = first_user;
    let mut attempt: u32 = 1;
    CallContext::begin_iteration(attempt);

    // Labeled block (not a loop — it runs once and either returns on
    // success/terminal-bail or yields the error text to re-prompt with).
    let retry_err: String = 'first_attempt: {
        match try_llm_once(llm, &system, &user).await {
            Ok(tool_call) => match parse_and_validate(&tool_call.input, plan, config.max_children) {
                Ok(works) => {
                    span.record("outcome", "ok");
                    span.record("child_count", works.len());
                    info!(child_count = works.len(), attempt, "decompose: produced works");
                    return Ok(works);
                }
                Err(failure) => {
                    span.record("outcome", failure.outcome);
                    if attempt >= MAX_DECOMPOSE_ATTEMPTS {
                        warn!(outcome = failure.outcome, error = %failure.error, "decompose: validation failed after retry; bailing");
                        return Err(failure.error);
                    }
                    warn!(outcome = failure.outcome, error = %failure.error, "decompose: validation failed; retrying with error in prompt");
                    break 'first_attempt failure.error.to_string();
                }
            },
            Err(llm_err) => {
                if attempt >= MAX_DECOMPOSE_ATTEMPTS {
                    span.record("outcome", "llm_failed");
                    return Err(DecomposerError::LlmFailed(Box::new(llm_err)));
                }
                warn!(error = %llm_err, "decompose: LLM call failed, retrying once");
                break 'first_attempt llm_err.to_string();
            }
        }
    };

    // Prepare the single retry: re-prompt with the failure interpolated.
    attempt += 1;
    CallContext::begin_iteration(attempt);
    user = assemble_user(&loader, &plan.goal, Some(&retry_err))?;

    match try_llm_once(llm, &system, &user).await {
        Ok(tool_call) => match parse_and_validate(&tool_call.input, plan, config.max_children) {
            Ok(works) => {
                span.record("outcome", "ok");
                span.record("child_count", works.len());
                info!(child_count = works.len(), attempt, "decompose: produced works");
                Ok(works)
            }
            Err(failure) => {
                span.record("outcome", failure.outcome);
                warn!(outcome = failure.outcome, error = %failure.error, "decompose: validation failed after retry; bailing");
                Err(failure.error)
            }
        },
        Err(llm_err) => {
            span.record("outcome", "llm_failed");
            Err(DecomposerError::LlmFailed(Box::new(llm_err)))
        }
    }
}

/// Maximum total `decompose` attempts (initial + one retry). The retry
/// budget is shared across LLM errors and validation errors.
const MAX_DECOMPOSE_ATTEMPTS: u32 = 2;

/// A validation failure: its typed error and the stable outcome label.
struct ValidationFailure {
    error: DecomposerError,
    outcome: &'static str,
}

impl ValidationFailure {
    /// Box the failure. `DecomposerError` embeds `context::PromptError`,
    /// which is large, so the unboxed `Result<_, ValidationFailure>`
    /// trips clippy's `result_large_err`. Validation failures are the
    /// rare path, so the heap allocation is free in the common case.
    fn boxed(error: DecomposerError, outcome: &'static str) -> Box<Self> {
        Box::new(Self { error, outcome })
    }
}

/// Reject a child `files` scope entry that cannot be a repo-relative
/// forward-slash path. Returns a static reason on rejection.
fn invalid_scope_path(p: &str) -> Option<&'static str> {
    if p.contains('\\') {
        return Some("backslash path separator (use forward slashes)");
    }
    let path = std::path::Path::new(p);
    if path.is_absolute() {
        return Some("absolute path (must be repo-relative)");
    }
    if path.components().any(|c| matches!(c, std::path::Component::ParentDir)) {
        return Some("parent-directory traversal (`..`)");
    }
    None
}

/// Pure parse + validation of one LLM tool-call input. No I/O, no LLM — the
/// caller owns the retry. Runs the seven post-parse checks (plus the
/// max-children bound) in the order that yields the clearest operator-facing
/// error.
fn parse_and_validate(
    input: &serde_json::Value,
    plan: &Plan,
    max_children: usize,
) -> Result<Vec<Work>, Box<ValidationFailure>> {
    let response: DecomposeResponse = match serde_json::from_value::<DecomposeResponse>(input.clone()) {
        Ok(r) => r,
        Err(e) => {
            return Err(ValidationFailure::boxed(
                DecomposerError::MalformedChildren(e.to_string()),
                "malformed_children",
            ));
        }
    };

    if response.children.is_empty() {
        return Err(ValidationFailure::boxed(
            DecomposerError::ZeroChildren(plan.id.clone()),
            "zero_children",
        ));
    }

    // Max-children bound (bullet 14): the handler spawns an Implementer
    // per unblocked Work with no pool cap, so an oversized decomposition
    // would fan out too many concurrent agents. Checked beside the
    // zero-children floor.
    if response.children.len() > max_children {
        return Err(ValidationFailure::boxed(
            DecomposerError::TooManyChildren {
                count: response.children.len(),
                max: max_children,
            },
            "too_many_children",
        ));
    }

    // Empty-title check runs before normalization so we can name the
    // offending index. Any whitespace-only title also trips; after
    // `normalize` it would collapse into an indistinguishable empty
    // string.
    for (idx, child) in response.children.iter().enumerate() {
        if normalize(&child.title).is_empty() {
            return Err(ValidationFailure::boxed(
                DecomposerError::EmptyTitle(idx),
                "empty_title",
            ));
        }
    }

    let normalized_titles: Vec<String> = response.children.iter().map(|c| normalize(&c.title)).collect();
    let dupes = find_duplicates(&normalized_titles);
    if !dupes.is_empty() {
        return Err(ValidationFailure::boxed(
            DecomposerError::DuplicateTitles(dupes),
            "duplicate_titles",
        ));
    }

    // A blank `content` would leave the Work with no brief.
    for child in &response.children {
        if child.content.trim().is_empty() {
            return Err(ValidationFailure::boxed(
                DecomposerError::EmptyBrief(child.title.clone()),
                "empty_brief",
            ));
        }
    }

    // Empty-scope validation (Phase 14): each child's `files` must be
    // non-empty. `files` is the staging allow-list AND the propose-time
    // scope gate, so a Work with no files has no enforceable boundary.
    // Reject at produce time and let the retry path re-emit a concrete
    // list. A whitespace-only entry is treated as absent.
    for child in &response.children {
        if child.files.iter().all(|f| f.trim().is_empty()) {
            return Err(ValidationFailure::boxed(
                DecomposerError::EmptyFiles(child.title.clone()),
                "empty_files",
            ));
        }
    }

    // Scope-path validation (finding 10): each child's `files` must be a
    // repo-relative forward-slash path. An absolute path, a `..` traversal,
    // or a backslash separator silently voids the scope the agents are told
    // to respect, so reject it at produce time and let the retry path
    // re-emit a clean scope.
    for child in &response.children {
        for f in &child.files {
            if let Some(why) = invalid_scope_path(f) {
                return Err(ValidationFailure::boxed(
                    DecomposerError::InvalidFiles {
                        child: child.title.clone(),
                        path: f.clone(),
                        why,
                    },
                    "invalid_files",
                ));
            }
        }
    }

    // Pre-mint one WorkId per child, keyed by normalized title.
    let mut title_to_id: HashMap<String, WorkId> = HashMap::with_capacity(normalized_titles.len());
    for title in &normalized_titles {
        title_to_id.insert(title.clone(), WorkId::new());
    }

    // Resolve each child's deps to sibling WorkIds. Resolution runs
    // BEFORE cycle detection so unknown-sibling refs surface as
    // UnresolvedDeps (the clearer message) and the graph sees real edges.
    let resolved_deps = match resolve_deps(&response.children, &title_to_id) {
        Ok(r) => r,
        Err(e) => {
            if let DecomposerError::UnresolvedDeps(msg) = &e {
                warn!(unresolved = %msg, "decompose: unresolved sibling deps");
            }
            return Err(ValidationFailure::boxed(e, "unresolved_deps"));
        }
    };

    // Cycle detection over the resolved WorkId edges via domain::WorkGraph.
    let edges: Vec<(WorkId, Vec<WorkId>)> = normalized_titles
        .iter()
        .zip(resolved_deps.iter())
        .map(|(norm_title, deps)| (title_to_id[norm_title].clone(), deps.clone()))
        .collect();
    if let Err(GraphError::Cycle(cycle_ids)) = WorkGraph::from_edges(edges) {
        let id_to_title: HashMap<&WorkId, &String> = title_to_id.iter().map(|(title, id)| (id, title)).collect();
        let cycle_desc = cycle_ids
            .iter()
            .map(|id| {
                id_to_title
                    .get(id)
                    .map(|t| t.as_str())
                    .unwrap_or("<unknown>")
                    .to_string()
            })
            .collect::<Vec<_>>()
            .join(", ");
        warn!(cycle = %cycle_desc, "decompose: dependency cycle detected");
        return Err(ValidationFailure::boxed(
            DecomposerError::CycleDetected(cycle_desc),
            "cycle",
        ));
    }

    // Build Works. AC falls back to markdown extraction if the LLM
    // didn't populate `acceptance_criteria`. The empty-AC failing title
    // is captured and the loop broken so the borrow of `response.children`
    // ends before `response` is moved into the error below.
    let mut works: Vec<Work> = Vec::with_capacity(response.children.len());
    let mut empty_ac_title: Option<String> = None;
    for ((child, norm_title), deps) in response
        .children
        .iter()
        .zip(normalized_titles.iter())
        .zip(resolved_deps)
    {
        let ac = non_empty_ac_for(child);
        if ac.is_empty() {
            empty_ac_title = Some(child.title.clone());
            break;
        }
        let mut work = Work::new(plan.id.clone(), child.title.clone());
        work.id = title_to_id[norm_title].clone();
        work.dependencies = deps;
        // Mint stable per-criterion ids at decompose time (Phase 8):
        // `from_texts` assigns sequential 1-based ids the Reviewer keys its
        // `CriterionResult`s on downstream.
        work.acceptance_criteria = AcceptanceCriteria::from_texts(ac);
        work.files = child.files.clone();
        work.brief = Some(child.content.clone());
        works.push(work);
    }
    if let Some(title) = empty_ac_title {
        return Err(ValidationFailure::boxed(
            DecomposerError::EmptyAcceptanceCriteria(title),
            "empty_ac",
        ));
    }

    Ok(works)
}

#[instrument(level = "debug", skip_all, fields(system_chars = system.len(), user_chars = user.len()), err)]
async fn try_llm_once<L: LlmClient>(llm: &L, system: &str, user: &str) -> Result<ToolCall, llm::LlmError> {
    // Phase 4 widened the trait to return `(ToolCall, Usage)`; the
    // decomposer doesn't consume `Usage` directly (the metering wrapper
    // owns counter accumulation), so discard it at this call site.
    let (tool_call, _usage) = llm
        .complete_with_tool(system, user, submit_decomposition_schema(), None)
        .await?;
    tracing::debug!(
        system_chars = system.len(),
        user_chars = user.len(),
        tool_name = %tool_call.tool_name,
        "decomposer: try_llm_once ok"
    );
    Ok(tool_call)
}

/// Return the set of duplicate normalized titles. A title appears in
/// the output if and only if it occurs at least twice.
fn find_duplicates(titles: &[String]) -> Vec<String> {
    let mut seen: HashSet<&str> = HashSet::new();
    let mut dupes: Vec<String> = Vec::new();
    let mut emitted: HashSet<String> = HashSet::new();
    for t in titles {
        if !seen.insert(t.as_str()) && emitted.insert(t.clone()) {
            dupes.push(t.clone());
        }
    }
    dupes
}

/// Return a non-empty `Vec<String>` of acceptance criteria if
/// possible, falling back to parsing the child's markdown `content`
/// for a `## Acceptance Criteria` section. Returns empty only when
/// both sources are empty.
fn non_empty_ac_for(child: &DecomposeChild) -> Vec<String> {
    if !child.acceptance_criteria.is_empty() {
        return child.acceptance_criteria.clone();
    }
    extract_acceptance_criteria(&child.content)
}

const SECTION_AC: &str = "Acceptance Criteria";

/// Extract acceptance criteria from a `## Acceptance Criteria` section.
/// Ported from v3's `decomposer.rs:169-192` verbatim.
fn extract_acceptance_criteria(content: &str) -> Vec<String> {
    let mut in_section = false;
    let mut criteria = Vec::new();

    for line in content.lines() {
        if line.starts_with(&format!("## {SECTION_AC}")) {
            in_section = true;
            continue;
        }
        if in_section && line.starts_with("## ") {
            break;
        }
        if in_section {
            let trimmed = line.trim();
            if trimmed.starts_with("assert") || trimmed.starts_with("- ") {
                let clean = trimmed.trim_start_matches("- ").to_string();
                if !clean.is_empty() {
                    criteria.push(clean);
                }
            }
        }
    }
    criteria
}

#[cfg(test)]
mod tests;
