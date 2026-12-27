//! The main `decompose<L: LlmClient>` function. Orchestrates:
//!
//! 1. Workspace file-tree collection (`tree::collect_workspace_tree`).
//! 2. Prompt assembly (`prompt::assemble_system` / `assemble_user`).
//! 3. LLM call via `LlmClient::complete_with_tool` with the
//!    `submit_decomposition` schema, plus two retries with the last reply
//!    and its error in the user message. The schemas are strict, so the API holds
//!    a reply to their form.
//! 4. Tool-call input deserialization to `DecomposeResponse`.
//! 5. Validation: non-empty children, no empty titles, no duplicates
//!    after normalization, non-blank per-child `content`, non-empty
//!    per-child `files` scope, valid scope paths, and an owner for every
//!    item of the plan (`owners::assign_items`).
//! 6. Title-to-`WorkId` mint, dep-graph cycle detection, dep
//!    resolution.
//! 7. Build `Vec<Work>` with pre-minted ids, resolved deps, and non-
//!    empty acceptance criteria (falling back to extraction from
//!    `content` when the LLM didn't populate the array). The items that a
//!    Work owns are copied behind its `content`, as `brief`, and behind
//!    its criteria (`copy`), and the Work keeps their numbers. The items that no Work owns are returned as
//!    the background, with their reasons.
//!
//! For a Plan from a planning doc, the phases are the Works (`frame`). The model fills
//! them in through `submit_phases`, and its reply goes through the same checks after it
//! was merged with what the doc says. A second, small call then decides who owns the goals
//! (`goals`).
//!
//! The function is pure with respect to the store: no persistence.
//! The caller (`loopr`'s `plan.create` handler) is responsible for
//! `store.works().create_many(works)`.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

use tracing::{info, instrument, warn};

use context::PromptLoader;
use domain::{
    AcceptanceCriteria, BackgroundItem, GraphError, PhaseItem, Plan, PlanRule, RuleItems, SortedPath, Work, WorkGraph,
    WorkId,
};
use llm::{CallContext, LlmClient, ToolCall, ToolSchema};
use tools::path::{THROUGH_A_LINK, goes_through_a_link, invalid_scope_path};

use crate::config::DecomposerConfig;
use crate::copy::{copy_into_brief, copy_into_criteria, headings_below_title, join_lines, non_goals_of_the_plan};
use crate::doc::read_doc;
use crate::error::DecomposerError;
use crate::frame::{Asked, DocReply, Frame, Open, read_doc_reply, submit_phases_schema};
use crate::goals::decide_owners;
use crate::items::{PlanItem, number_items, plan_items};
use crate::owners::{OpenItems, OwnedItems, Owners, as_ranges, assign_items, assign_open_items, phase_of};
use crate::prompt::{
    DOC_RETRY_ERROR_MAX_BYTES, FailedAttempt, Retry, assemble_doc_system, assemble_doc_user, assemble_system,
    assemble_user,
};
use crate::resolve::{normalize, resolve_deps};
use crate::section::{Section, section_of};
use crate::tool::{DecomposeChild, DecomposeResponse, read_reply, submit_decomposition_schema};
use crate::tree::{collect_workspace_tree, doc_tree, workspace_files};

/// What became of the plan's items.
#[derive(Debug)]
pub struct Decomposition {
    pub works: Vec<Work>,
    /// The items that no Work owns, in the order of the plan. Empty for a goal
    /// with one item, which is the job of its Works.
    pub background: Vec<BackgroundItem>,
    /// Which goals of a planning doc have owners that nobody has proved, and why.
    pub unproven_owners: Option<String>,
}

/// Decompose a `Plan` into a batch of child `Work`s.
///
/// Contract: `plan` is already validated by the caller (its
/// `PlanStatus` is `Active`), `target` exists as a directory, `llm`
/// is a live client. On success, every returned `Work` has:
/// - `parent_id == plan.id`
/// - `status == WorkStatus::Pending`
/// - `dependencies` resolved to concrete `WorkId`s pointing at
///   siblings in the same batch
/// - `acceptance_criteria` non-empty (LLM-provided, extracted from
///   content's `## Acceptance Criteria` section, then its plan criteria)
///
/// The caller saves the Works and the background.
///
/// On any failure, returns without side effects. Two retries cover
/// BOTH a transient LLM error and a post-parse validation error, then a third
/// failure bails. A reply that cannot be read is none of the three, and is asked
/// for again as often as [`Unreadable`] allows. An error that no other prompt can
/// change ends the decomposition at once.
///
/// For a goal, a retry shows the model its last reply and the error, and gets a
/// whole new reply. For a planning doc it asks only for what is missing or wrong,
/// and `Frame::repair` puts the answer into the reply.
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
) -> Result<Decomposition, DecomposerError> {
    let span = tracing::Span::current();

    let request = match Request::new(plan, target, config) {
        Ok(request) => request,
        Err(e) => {
            let was_refused = matches!(e, DecomposerError::Refused(_));
            let outcome = if was_refused { "refused" } else { "workspace_scan_failed" };
            span.record("outcome", outcome);
            return Err(e);
        }
    };
    let loader = PromptLoader::for_target(target)?;
    let system = request.system(&loader)?;
    let mut user = request.user(&loader, None)?;

    let mut earlier = Earlier::default();
    let mut unreadable = Unreadable::default();
    let mut attempt: u32 = 1;
    let mut calls: u32 = 1;
    let accepted = loop {
        CallContext::begin_iteration(calls);
        let (error, outcome, reply) = match try_llm_once(llm, &system, &user, request.schema()).await {
            Ok(tool_call) => match request.accept(&tool_call.input, plan, &mut earlier) {
                Ok(accepted) => break accepted,
                Err(failure) => (failure.error, failure.outcome, Some(tool_call.input)),
            },
            Err(e) => (DecomposerError::LlmFailed(Box::new(e)), "llm_failed", None),
        };
        span.record("outcome", outcome);
        let is_unreadable = error.is_unreadable_reply();
        let goes_on = match is_unreadable {
            true => unreadable.forgive(),
            false => attempt < MAX_DECOMPOSE_ATTEMPTS && !error.is_final(),
        };
        if !goes_on {
            warn!(outcome, attempt, calls, error = %error, "decompose: failed for the last time; bailing");
            return Err(error);
        }
        warn!(outcome, attempt, calls, error = %error, "decompose: failed; asking again with the error in the prompt");
        user = request.user(&loader, Some(&earlier.retry(&request, error, reply)))?;
        attempt += u32::from(!is_unreadable);
        calls += 1;
    };
    let decomposition = match accepted {
        Accepted::Works(decomposition) => decomposition,
        Accepted::Phases(mut filled, frame) => {
            let owners = &mut filled.owners;
            let final_audit = config.final_audit;
            let calls = Calls {
                before: calls,
                unreadable,
            };
            let unproven = decide_owners(llm, &loader, frame, &plan.goal, owners, final_audit, calls).await?;
            let made = filled.into_works(plan, frame, unproven);
            made.map_err(|failure| {
                span.record("outcome", failure.outcome);
                failure.error
            })?
        }
    };
    let child_count = decomposition.works.len();
    span.record("outcome", "ok");
    span.record("child_count", child_count);
    info!(
        child_count,
        background_count = decomposition.background.len(),
        attempt,
        "decompose: produced works"
    );
    Ok(decomposition)
}

/// Maximum total `decompose` attempts (initial + two retries). The retry
/// budget is shared across LLM errors and validation errors. Replies that cannot be read
/// have one of their own, see [`Unreadable`]. The call about the owners of the goals has as
/// many attempts again.
pub(crate) const MAX_DECOMPOSE_ATTEMPTS: u32 = 3;

/// How often a reply that cannot be read is asked for again without a price: broken JSON, or
/// one that was cut off. A decomposition has this many in all, the owners of the goals included.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Unreadable {
    left: u32,
}

impl Default for Unreadable {
    fn default() -> Self {
        Self { left: 2 }
    }
}

impl Unreadable {
    /// Whether one more is free.
    pub fn forgive(&mut self) -> bool {
        let is_free = self.left > 0;
        self.left = self.left.saturating_sub(1);
        is_free
    }
}

/// What the calls for the phases leave to those for the owners of the goals.
pub(crate) struct Calls {
    /// How many there were.
    pub before: u32,
    pub unreadable: Unreadable,
}

/// What the earlier replies for a planning doc have settled.
#[derive(Default)]
struct Earlier {
    asked: Asked,
    /// The last reply that could be read, with every repair since the first one.
    draft: Option<Draft>,
}

struct Draft {
    reply: DocReply,
    /// The faults that are left in it, and what they leave open.
    faults: String,
    open: Open,
}

impl Earlier {
    /// The next question, after `error`.
    fn retry(&self, request: &Request, error: DecomposerError, reply: Option<serde_json::Value>) -> Retry {
        let error = error.to_string();
        match (request, &self.draft) {
            (Request::Doc { frame, .. }, Some(draft)) => Retry::Repair {
                kept: frame.kept(&draft.reply, &draft.open),
                items: as_ranges(&draft.open.items),
                briefs: frame.named(draft.open.asks_for_briefs()),
                paths: frame.named(draft.open.asks_for_paths()),
                error: (error != draft.faults).then_some(error),
                faults: draft.faults.clone(),
            },
            _ => Retry::Again(FailedAttempt { error, reply }),
        }
    }
}

/// A reply that can be used.
enum Accepted<'a> {
    Works(Decomposition),
    /// The goals still need their owners.
    Phases(Box<Filled>, &'a Frame),
}

/// The phases of a planning doc with what the model said about them.
struct Filled {
    response: DecomposeResponse,
    owners: Owners,
    /// Per phase, the paths that were sorted, and those that were not.
    paths: Vec<(Vec<SortedPath>, Vec<String>)>,
}

/// What the model is asked, and what its reply has to be.
enum Request {
    /// To cut a goal into Works.
    Goal {
        tree: String,
        /// With the numbers of `items`.
        goal: String,
        /// Empty when the goal has nothing to assign.
        items: Vec<PlanItem>,
        max_children: usize,
        target: PathBuf,
    },
    /// To fill in the phases of a planning doc. `max_children` is about how the model
    /// cuts, so it does not count here.
    Doc {
        tree: String,
        /// With the numbers of the items to assign.
        doc: String,
        frame: Box<Frame>,
        final_audit: bool,
    },
}

impl Request {
    fn new(plan: &Plan, target: &Path, config: &DecomposerConfig) -> Result<Self, DecomposerError> {
        if let Some(source) = &plan.doc {
            let doc = read_doc(&plan.goal, &source.repo)?;
            let files = workspace_files(target)?;
            let frame = Frame::new(doc, &files, target);
            return Ok(Self::Doc {
                tree: doc_tree(&files),
                doc: frame.numbered(&plan.goal),
                frame: Box::new(frame),
                final_audit: config.final_audit,
            });
        }
        let items = plan_items(&plan.goal);
        // With one item there is nothing to assign, so the model is not asked.
        let items = if items.len() > 1 { items } else { Vec::new() };
        Ok(Self::Goal {
            tree: collect_workspace_tree(target)?,
            goal: number_items(&plan.goal, &items),
            items,
            max_children: config.max_children,
            target: target.to_path_buf(),
        })
    }

    fn system(&self, loader: &PromptLoader) -> Result<String, DecomposerError> {
        match self {
            Self::Goal { tree, .. } => assemble_system(loader, tree),
            Self::Doc { tree, final_audit, .. } => assemble_doc_system(loader, tree, *final_audit),
        }
    }

    fn user(&self, loader: &PromptLoader, retry: Option<&Retry>) -> Result<String, DecomposerError> {
        match self {
            Self::Goal { goal, .. } => {
                let failed = retry.and_then(|retry| match retry {
                    Retry::Again(failed) => Some(failed),
                    Retry::Repair { .. } => None,
                });
                assemble_user(loader, goal, failed)
            }
            Self::Doc { doc, frame, .. } => assemble_doc_user(loader, doc, frame, retry),
        }
    }

    fn schema(&self) -> ToolSchema {
        match self {
            Self::Goal { .. } => submit_decomposition_schema(),
            Self::Doc { frame, .. } => submit_phases_schema(&frame.headings()),
        }
    }

    /// `earlier` is of the replies before this one, and learns from it when it is refused.
    fn accept(
        &self,
        input: &serde_json::Value,
        plan: &Plan,
        earlier: &mut Earlier,
    ) -> Result<Accepted<'_>, Box<ValidationFailure>> {
        match self {
            Self::Goal {
                items,
                max_children,
                target,
                ..
            } => parse_and_validate(input, plan, items, *max_children, target).map(Accepted::Works),
            Self::Doc { frame, final_audit, .. } => {
                let filled = fill_phases(input, frame, earlier, *final_audit)?;
                Ok(Accepted::Phases(Box::new(filled), frame))
            }
        }
    }
}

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

/// Pure parse + validation of one LLM tool-call input. No I/O, no LLM — the
/// caller owns the retry. Runs the post-parse checks in the order that yields
/// the clearest operator-facing error. `items` is empty when the goal has
/// nothing to assign.
fn parse_and_validate(
    input: &serde_json::Value,
    plan: &Plan,
    items: &[PlanItem],
    max_children: usize,
    target: &Path,
) -> Result<Decomposition, Box<ValidationFailure>> {
    let response = read_reply(input)
        .map_err(|e| ValidationFailure::boxed(DecomposerError::MalformedChildren(e), "malformed_children"))?;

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
            let through_a_link = || goes_through_a_link(f, target).then_some(THROUGH_A_LINK);
            if let Some(why) = invalid_scope_path(f).or_else(through_a_link) {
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

    build_works(plan, items, &response, || {
        if items.is_empty() {
            return Ok(Owners {
                works: response.children.iter().map(|_| OwnedItems::default()).collect(),
                ..Default::default()
            });
        }
        assign_items(items, &response)
    })
}

/// Read the reply for a planning doc, and put it into the frame. A later reply repairs the
/// one before, and the checks run on the result. All faults come back at once: with many
/// phases, one retry each would not be enough.
fn fill_phases(
    input: &serde_json::Value,
    frame: &Frame,
    earlier: &mut Earlier,
    final_audit: bool,
) -> Result<Filled, Box<ValidationFailure>> {
    let mut read = read_doc_reply(input)
        .map_err(|e| ValidationFailure::boxed(DecomposerError::MalformedChildren(e), "malformed_children"))?;
    let draft = earlier.draft.take();
    frame.settle_names(&mut read);
    frame.follow_reasons(&mut read, draft.as_ref().map(|draft| &draft.reply));
    let reply = match draft {
        Some(draft) => frame.repair(draft.reply, &read, &draft.open),
        None => read,
    };
    let merged = frame.merge(reply.clone(), &earlier.asked);
    let mut open = merged.open;
    let mut faults = merged.faults;
    let mut asks = Asked {
        paths: merged.asks_for,
        ..Default::default()
    };
    // A goal in the background is no reason to write all phases again: the call about the
    // owners asks about it.
    let may_be_background = earlier.asked.items.union(frame.goals()).copied().collect();
    let of_doc = OpenItems {
        open: frame.open(),
        asked: final_audit.then_some(&may_be_background),
    };
    let owners = match assign_open_items(frame.items(), &merged.response, &of_doc) {
        Ok(owners) => owners,
        Err(refused) => {
            faults.push(refused.why);
            asks.items = refused.asks_about;
            open.items = refused.faulty;
            Owners::default()
        }
    };
    if !faults.is_empty() {
        let text = format!("the reply does not fill the phases of the doc.\n{}", faults.join("\n"));
        // The end of a longer error is cut off, and so is what it asks there.
        if text.len() <= DOC_RETRY_ERROR_MAX_BYTES {
            earlier.asked.add(asks);
        }
        earlier.draft = Some(Draft {
            reply,
            faults: text.clone(),
            open,
        });
        return Err(ValidationFailure::boxed(DecomposerError::Phases(text), "phases"));
    }
    Ok(Filled {
        response: merged.response,
        owners,
        paths: merged.sorted.into_iter().zip(merged.unsorted).collect(),
    })
}

impl Filled {
    fn into_works(
        self,
        plan: &Plan,
        frame: &Frame,
        unproven_owners: Option<String>,
    ) -> Result<Decomposition, Box<ValidationFailure>> {
        let mut decomposition = build_works(plan, frame.items(), &self.response, || Ok(self.owners))?;
        // They hold for the whole plan, so nobody decides which phase has to know them.
        let non_goals = non_goals_of_the_plan(frame.goals(), frame.items());
        for (work, (sorted, unsorted)) in decomposition.works.iter_mut().zip(self.paths) {
            work.sorted_paths = sorted;
            work.unsorted_paths = unsorted;
            work.brief.get_or_insert_default().push_str(&non_goals);
        }
        // The doc says which items belong to a phase, whatever their headings look like. What
        // code put into the background is no open check.
        for item in &mut decomposition.background {
            let section = section_of(&frame.items()[item.number - 1], frame.items());
            item.checked_by_no_work = frame.open().contains(&item.number) && section.is_some();
        }
        decomposition.unproven_owners = unproven_owners;
        Ok(decomposition)
    }
}

/// Works from a reply whose children are fine one by one: with their ids, resolved
/// dependencies, and the items of their owners. `assign` says who owns what.
fn build_works(
    plan: &Plan,
    items: &[PlanItem],
    response: &DecomposeResponse,
    assign: impl FnOnce() -> Result<Owners, DecomposerError>,
) -> Result<Decomposition, Box<ValidationFailure>> {
    let normalized_titles: Vec<String> = response.children.iter().map(|c| normalize(&c.title)).collect();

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

    let owners = assign().map_err(|e| ValidationFailure::boxed(e, "plan_items"))?;

    // Build Works. AC falls back to markdown extraction if the LLM
    // didn't populate `acceptance_criteria`. The empty-AC failing title
    // is captured and the loop broken so the borrow of `response.children`
    // ends before `response` is moved into the error below.
    let mut works: Vec<Work> = Vec::with_capacity(response.children.len());
    let mut empty_ac_title: Option<String> = None;
    for (index, ((child, norm_title), deps)) in response
        .children
        .iter()
        .zip(normalized_titles.iter())
        .zip(resolved_deps)
        .enumerate()
    {
        let ac = copy_into_criteria(non_empty_ac_for(child), &owners.works[index], items);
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
        work.brief = Some(copy_into_brief(index, &response.children, &owners.works, items));
        let owned = &owners.works[index];
        work.plan_requirements = owned.requirements.keys().copied().collect();
        work.plan_criteria = owned.criteria.iter().copied().collect();
        work.rules = rules(owned, items);
        work.rule_items = rule_items(owned, items);
        works.push(work);
    }
    if let Some(title) = empty_ac_title {
        return Err(ValidationFailure::boxed(
            DecomposerError::EmptyAcceptanceCriteria(title),
            "empty_ac",
        ));
    }

    let background = owners.background.into_iter().map(|(number, reason)| {
        let item = &items[number - 1];
        BackgroundItem {
            number,
            text: item.text.clone(),
            headings: headings_below_title(item, items)
                .iter()
                .map(|h| h.text.clone())
                .collect(),
            context: item.context.clone(),
            reason,
            checked_by_no_work: is_criterion_of_the_plan(item, items),
        }
    });
    Ok(Decomposition {
        works,
        background: background.collect(),
        unproven_owners: None,
    })
}

fn is_criterion_of_the_plan(item: &PlanItem, items: &[PlanItem]) -> bool {
    matches!(section_of(item, items), Some((Section::AcceptanceCriteria, _))) && phase_of(item, items).is_none()
}

/// The goals and non-goals that a Work owns, in the order of the plan.
fn rules(owned: &OwnedItems, items: &[PlanItem]) -> Vec<PlanRule> {
    let owned = items.iter().filter(|item| owned.owns(item.number));
    let rules = owned.filter_map(|item| match section_of(item, items)? {
        (Section::Rules, heading) => Some(PlanRule {
            number: item.number,
            text: join_lines(&item.text),
            heading,
        }),
        _ => None,
    });
    rules.collect()
}

/// What the phase does for each goal and non-goal that it owns.
fn rule_items(owned: &OwnedItems, items: &[PlanItem]) -> Vec<RuleItems> {
    let named = |number: &usize| PhaseItem {
        number: *number,
        text: join_lines(&items[number - 1].text),
    };
    let proofs = owned.proofs.iter().map(|(rule, proof)| RuleItems {
        rule: *rule,
        items: proof.iter().map(named).collect(),
    });
    proofs.collect()
}

#[instrument(level = "debug", skip_all, fields(system_chars = system.len(), user_chars = user.len()), err)]
pub(crate) async fn try_llm_once<L: LlmClient>(
    llm: &L,
    system: &str,
    user: &str,
    tool: ToolSchema,
) -> Result<ToolCall, llm::LlmError> {
    // Phase 4 widened the trait to return `(ToolCall, Usage)`; the
    // decomposer doesn't consume `Usage` directly (the metering wrapper
    // owns counter accumulation), so discard it at this call site.
    let (tool_call, _usage) = llm.complete_with_tool(system, user, tool, None).await?;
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
