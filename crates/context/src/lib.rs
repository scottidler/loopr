//! Prompt assembly for every LLM-calling stage.
//!
//! `ContextBuilder` is the single entry point. Callers pass typed
//! records (`Work`, `Bundle`, state summary)
//! and receive `AssembledContext` — a ready-to-send system prompt +
//! user message plus a token estimate for budgeting.
//!
//! It never calls a model: `context` produces the messages, and `llm` sends
//! them. Tools are not described here. `agents` sends their schemas with each
//! call of the implementer.

mod amendment;
mod auditor;
mod breaks;
pub mod cut;
mod director;
mod history;
mod implementer;
mod loader;
mod opinion;
mod reviewer;
mod text;

pub use amendment::AmendmentRequest;
pub use auditor::{AuditChanges, AuditJob, AuditRequest};
pub use director::{
    AskedFile, DirectionRequest, EarlierAudit, FilesRequest, GivenUpRepair, LastBundle, RepairHistory, changed_files,
    file_request, who,
};
pub use history::trim_history;
pub use opinion::{Claim, OpinionRequest};

pub use implementer::InlineContextBuilder;
pub use loader::{BAKED_PROMPTS, PromptError, PromptLoader, RetiredPrompt, baked_prompts, retired_prompts};
pub use text::Block;

use std::path::Path;

use domain::{Bundle, Work};
use llm::Message;
use serde::Serialize;

/// Wrap `content` in a code fence whose backtick run is one longer than the
/// longest backtick run inside `content` (floor of 3), so untrusted content
/// (a diff, file contents, or executed-check output) cannot close its own
/// fence and escape into instruction position (Phase-5 finding 9). Shared by
/// the reviewer prompt's evidence sections and `agents::reviewer`'s executed-
/// check evidence block (Phase 10 of `docs/design/2026-07-11-verified-swarm.md`).
pub fn dynamic_fence(content: &str) -> String {
    let longest = longest_backtick_run(content);
    let fence = "`".repeat((longest + 1).max(3));
    let mut out = String::with_capacity(content.len() + 2 * fence.len() + 2);
    out.push_str(&fence);
    out.push('\n');
    out.push_str(content);
    if !content.ends_with('\n') {
        out.push('\n');
    }
    out.push_str(&fence);
    out.push('\n');
    out
}

/// The items of the Intent of a plan as a list, for a fence: the prompts and the
/// summary of the Plan show the same one.
pub fn intent_list(items: &[String]) -> String {
    let items = items.iter().map(|item| format!("- {}", Block::hanging(item).as_str()));
    items.collect::<Vec<_>>().join("\n")
}

/// The block "What this plan is for". `None` without an Intent, and a template leaves
/// the block out then.
fn intent_block(items: &[String]) -> Option<Block> {
    let list = (!items.is_empty()).then(|| intent_list(items))?;
    Some(Block::trusted(dynamic_fence(&list).trim_end()))
}

/// `text` with its control characters and every other line break escaped, so that
/// a name cannot start a line of the prompt. Nothing else changes, because a
/// model copies names.
pub fn one_line(text: &str) -> String {
    let mut line = String::with_capacity(text.len());
    for c in text.chars() {
        if c.is_control() || matches!(c, '\u{2028}' | '\u{2029}') {
            line.extend(c.escape_default());
        } else {
            line.push(c);
        }
    }
    line
}

const INDENT: &str = "    ";

/// `text` with every line indented, so that none can open a section of the prompt.
pub fn indented(text: &str) -> String {
    let lines: Vec<String> = lines(text.trim_end()).map(|line| format!("{INDENT}{line}")).collect();
    lines.join("\n")
}

/// The lines of `text`, for every line ending there is, with their other control
/// characters escaped. A mark in front of each keeps all of `text` behind it.
pub fn lines(text: &str) -> impl Iterator<Item = String> + '_ {
    text.split('\n')
        .flat_map(|line| line.strip_suffix('\r').unwrap_or(line).split('\r'))
        .map(|line| line.split('\t').map(one_line).collect::<Vec<_>>().join("\t"))
}

fn longest_backtick_run(s: &str) -> usize {
    let mut longest = 0usize;
    let mut current = 0usize;
    for ch in s.chars() {
        if ch == '`' {
            current += 1;
            longest = longest.max(current);
        } else {
            current = 0;
        }
    }
    longest
}

/// The output of a successful context assembly. Ready to hand to
/// `LlmClient::complete_free` (system + messages).
///
/// `messages` carries the full turn sequence for the current call:
/// - Implementer: the first message of its conversation, which `agents` continues.
/// - Single-turn callers (Reviewer): one `Message::user(...)`.
/// - Multi-turn callers (Director, Researcher): `[trimmed_history...,
///   fresh_state_summary]` — state summary is always last.
#[derive(Debug, Clone)]
pub struct AssembledContext {
    pub system_prompt: String,
    pub messages: Vec<Message>,
    pub token_estimate: usize,
}

impl AssembledContext {
    /// Returns the text content of the first message if it is a
    /// single-`Text`-block user message. The Implementer's conversation
    /// starts with it, and the Reviewer appends its check evidence to it. Returns `None` if `messages` is empty or
    /// the first content block is not `Text`.
    pub fn first_user_text(&self) -> Option<&str> {
        use llm::MessageContent;
        self.messages.first().and_then(|m| {
            if let Some(MessageContent::Text { text }) = m.content.first() {
                Some(text.as_str())
            } else {
                None
            }
        })
    }
}

/// What an attempt knows of the ones before it. Populated by the reactor on
/// a retry; both fields are `None` on a first attempt.
#[derive(Debug, Clone, Default, Serialize)]
pub struct StateSummary {
    /// Why the last attempts did not lead to a Tick.
    pub rejected_bundle_reason: Option<String>,
    /// What happened to the changes that the attempt could start from. `None`
    /// when there are none.
    pub prior_work: Option<PriorWork>,
}

/// The changes of an earlier attempt, as the retry's worktree holds them.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct PriorWork {
    pub source: PriorWorkSource,
    pub state: PriorWorkState,
}

/// Where the changes come from.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum PriorWorkSource {
    /// The id of a Bundle.
    Bundle(String),
    /// The branch of the last attempt, which ended without a Bundle.
    LastAttempt(String),
    /// The branch of an attempt before the last one. It ended without a Bundle.
    EarlierAttempt(String),
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum PriorWorkState {
    /// The changes are in the worktree, uncommitted. Paths are repo-relative
    /// and include deleted files.
    Carried { paths: Vec<String> },
    /// The worktree equals its base, and the base holds the changes.
    AlreadyOnBase,
    /// The worktree equals its base and lacks the changes, for this reason (one
    /// full sentence).
    NotCarried { reason: String },
}

/// Maximum carried paths listed in a prompt; the rest are counted.
pub const CARRIED_PATHS_CAP: usize = 100;

/// Maximum dropped paths listed in the reviewer prompt; the rest are counted.
pub const DROPPED_PATHS_CAP: usize = 100;

#[derive(Debug, thiserror::Error)]
pub enum ContextError {
    #[error("context assembly failed: {0}")]
    Assembly(String),
    #[error(transparent)]
    Prompt(#[from] PromptError),
}

/// State snapshot passed to `build_for_director`. The statuses are
/// plain strings so `context` does not need to import domain FSM
/// types. The caller (`agents::run_director`) converts domain records
/// to this display-oriented shape before calling in.
#[derive(Debug, Clone, Default, Serialize)]
pub struct DirectorState {
    pub plan_id: String,
    pub works: Vec<WorkLine>,
    pub bundles: Vec<BundleLine>,
    /// The Blocked Works, for the section that says why. The reason of a failed
    /// attempt can be longer here than in the store.
    pub blocked: Vec<Work>,
    /// Characters of that section per Work.
    pub max_failure_chars: usize,
    /// Escalation mode label (`Normal` / `Conservative` / `NeedsOperator`).
    /// Rendered as `**Director mode:**` near the top of the user prompt;
    /// the LLM matches this against the system-prompt's
    /// `## Mode-Aware Recovery` subsections. Phase 6 of
    /// `docs/design/2026-05-09-director-phase-2.md`. Default `"Normal"`
    /// so callers that pre-date Phase 6 still render a sensible label.
    pub mode: String,
    /// Operator-submitted note bodies that arrived since the previous
    /// Director iteration. Rendered in the section `### Operator Notes`,
    /// which ends every user prompt. Phase 9 of
    /// `docs/design/2026-05-09-director-phase-2.md`. Empty by default
    /// so callers that pre-date Phase 9 still produce a valid prompt.
    /// The Director loop reads `NotesStore::list_unread_notes_for_plan`
    /// each iteration, populates this field with the raw bodies, and
    /// (after a successful LLM round-trip) marks the notes read so the
    /// next iteration's vector is empty unless a new note arrived.
    pub operator_notes: Vec<String>,
    /// Older notes that wait for a later iteration. They count in the number of
    /// notes at the top of the user prompt.
    pub omitted_notes: usize,
    /// Operator-tunable retry budget (`agents.director.max-work-attempts`,
    /// default 3) rendered into the user prompt's retry guidance. The
    /// Director loop sets this from `deps.config.max_work_attempts` each
    /// iteration; `Default` (0) is only the test-only `build_director_state`
    /// baseline, where the caller overrides it.
    pub max_work_attempts: u32,
}

/// One Work row in a `DirectorState`.
#[derive(Debug, Clone, Serialize)]
pub struct WorkLine {
    pub id: String,
    pub title: String,
    /// Stringified status ("Pending", "InProgress", etc.). Stringified
    /// by the caller so `context` does not import `domain::WorkStatus`.
    pub status: String,
    pub attempt_count: u32,
}

/// One Bundle row in a `DirectorState`.
#[derive(Debug, Clone, Default, Serialize)]
pub struct BundleLine {
    pub id: String,
    pub work_id: String,
    pub status: String,
    /// Phase 11 accept-gate evidence for a `Reviewed` bundle: the latest
    /// persisted Review's verdict + red-check count, or an explicit
    /// evidence-broken flag when no valid Review exists. Empty for
    /// non-Reviewed bundles (nothing to render). Computed at the
    /// `agents::build_director_state` seam via `domain::decide_accept` — the
    /// SAME source of truth the accept-site code gate reads — so the Director
    /// sees exactly what the gate will enforce. Rendered verbatim after the
    /// status in the Director user prompt.
    pub evidence: String,
}

/// A break that an earlier review of the same Work applied.
#[derive(Debug, Clone, Default)]
pub struct EarlierBreak {
    /// The line of its test.
    pub test: String,
    pub behaviour: String,
    /// The edit, and what is known about it, with every foreign text in a fence.
    pub detail: String,
}

/// What `build_for_breaks` adds to the message of a review.
#[derive(Debug, Clone, Default)]
pub struct BreaksRequest<'a> {
    /// The message that the review of the same Bundle got.
    pub review: &'a str,
    /// One line per new test: its file and its name.
    pub tests: &'a [String],
    /// Changed test files whose tests the harness cannot list.
    pub unlisted: &'a [String],
    /// Files of other Works, as path and content.
    pub sources: &'a [(String, String)],
    /// Files of this Bundle in which only tests or comments changed, whole.
    pub own_sources: &'a [(String, String)],
    /// Files that belong to `sources` or `own_sources` and did not fit.
    pub left_out: &'a [String],
    /// Breaks for tests in `tests` that give no answer any more.
    pub misfits: &'a [EarlierBreak],
    /// Breaks that no test caught, and whose test is not there any more.
    pub lost: &'a [EarlierBreak],
    /// Breaks that no test catches after another attempt either.
    pub green: &'a [EarlierBreak],
    /// Other new tests have an answer, and are not in `tests`.
    pub others_settled: bool,
    /// One line per goal and non-goal of the plan that needs a status.
    pub rules: &'a [String],
}

/// Query passed to `build_for_researcher`.
#[derive(Debug, Clone)]
pub struct ResearchQuery {
    pub question: String,
    pub context_hints: Vec<String>,
}

/// Single entry point for prompt assembly. One method per role/stage.
pub trait ContextBuilder: Send + Sync {
    /// Assemble the Implementer's system prompt and the first user message of
    /// its conversation, once per attempt.
    fn build_for_implementer(
        &self,
        work: &Work,
        worktree_path: &Path,
        state: &StateSummary,
    ) -> Result<AssembledContext, ContextError>;

    /// Assemble the Reviewer's system + user prompts for a single
    /// turn. `diff: &str` is pre-extracted (header stripped,
    /// truncated); `noop_files: Option<&[(String, String)]>` is
    /// pre-read for noop Bundles with aggregate + per-file caps
    /// already applied. `None` renders the `Diff` section; `Some`
    /// renders the `File Contents` section. No I/O happens here
    /// (per `context/CLAUDE.md`'s pure-prompt-assembly rule); all
    /// git-show and file-read calls live upstream in
    /// `agents::reviewer`.
    fn build_for_reviewer(
        &self,
        bundle: &Bundle,
        work: &Work,
        diff: &str,
        noop_files: Option<&[(String, String)]>,
    ) -> Result<AssembledContext, ContextError>;

    /// Assemble the request for one break per new test. The message starts with
    /// the one of the review, word for word.
    ///
    /// The default refuses the call, so a test fake for another role does not
    /// need it.
    fn build_for_breaks(&self, _request: &BreaksRequest<'_>) -> Result<AssembledContext, ContextError> {
        Err(ContextError::Assembly(
            "this builder has no request for breaks".to_string(),
        ))
    }

    /// Assemble the rules and the first message for an audit of some sentences of
    /// the plan. The message has two blocks: the branch, and the sentences.
    ///
    /// The default refuses the call, as above.
    fn build_for_auditor(&self, _request: &AuditRequest<'_>) -> Result<AssembledContext, ContextError> {
        Err(ContextError::Assembly("this builder has no audit".to_string()))
    }

    /// Assemble the question whether the plan demands what a reviewer has found. The
    /// default refuses the call, as above.
    fn build_for_opinion(&self, _request: &OpinionRequest<'_>) -> Result<AssembledContext, ContextError> {
        Err(ContextError::Assembly("this builder has no audit".to_string()))
    }

    /// Assemble the question whether a plan still promises the same with a change to its
    /// text. The default refuses the call, as above.
    fn build_for_amendment(&self, _request: &AmendmentRequest<'_>) -> Result<AssembledContext, ContextError> {
        Err(ContextError::Assembly("this builder has no audit".to_string()))
    }

    /// Assemble the question to the Director whether a phase gets the files that it asks
    /// for. The default refuses the call, as above.
    fn build_for_files(&self, _request: &FilesRequest<'_>) -> Result<AssembledContext, ContextError> {
        Err(ContextError::Assembly(
            "this builder has no request for files".to_string(),
        ))
    }

    /// Assemble the question to the Director what follows a failed repair. The default
    /// refuses the call, as above.
    fn build_for_direction(&self, _request: &DirectionRequest<'_>) -> Result<AssembledContext, ContextError> {
        Err(ContextError::Assembly("this builder has no audit".to_string()))
    }

    /// Assemble the Director's context for one turn. Message order:
    ///   `[trimmed prior history] + [fresh state summary (current user turn)]`
    ///
    /// The state summary is the LAST message — the one the model responds to.
    /// `history` must already alternate user→assistant; the caller maintains
    /// this invariant before calling in.
    fn build_for_director(
        &self,
        state: &DirectorState,
        history: &[Message],
        token_budget: usize,
    ) -> Result<AssembledContext, ContextError>;

    /// Assemble the Researcher's context for one turn. Same ordering
    /// contract as `build_for_director`: current query last.
    fn build_for_researcher(
        &self,
        query: &ResearchQuery,
        history: &[Message],
        token_budget: usize,
    ) -> Result<AssembledContext, ContextError>;
}

/// Forwarding impl for `Arc<C>` so daemon code can hand an
/// `Arc`-shared builder to `agents::implementer::Deps` without
/// cloning or unwrapping.
impl<C: ContextBuilder + ?Sized> ContextBuilder for std::sync::Arc<C> {
    fn build_for_implementer(
        &self,
        work: &Work,
        worktree_path: &Path,
        state: &StateSummary,
    ) -> Result<AssembledContext, ContextError> {
        (**self).build_for_implementer(work, worktree_path, state)
    }

    fn build_for_reviewer(
        &self,
        bundle: &Bundle,
        work: &Work,
        diff: &str,
        noop_files: Option<&[(String, String)]>,
    ) -> Result<AssembledContext, ContextError> {
        (**self).build_for_reviewer(bundle, work, diff, noop_files)
    }

    fn build_for_breaks(&self, request: &BreaksRequest<'_>) -> Result<AssembledContext, ContextError> {
        (**self).build_for_breaks(request)
    }

    fn build_for_auditor(&self, request: &AuditRequest<'_>) -> Result<AssembledContext, ContextError> {
        (**self).build_for_auditor(request)
    }

    fn build_for_opinion(&self, request: &OpinionRequest<'_>) -> Result<AssembledContext, ContextError> {
        (**self).build_for_opinion(request)
    }

    fn build_for_amendment(&self, request: &AmendmentRequest<'_>) -> Result<AssembledContext, ContextError> {
        (**self).build_for_amendment(request)
    }

    fn build_for_files(&self, request: &FilesRequest<'_>) -> Result<AssembledContext, ContextError> {
        (**self).build_for_files(request)
    }

    fn build_for_direction(&self, request: &DirectionRequest<'_>) -> Result<AssembledContext, ContextError> {
        (**self).build_for_direction(request)
    }

    fn build_for_director(
        &self,
        state: &DirectorState,
        history: &[Message],
        token_budget: usize,
    ) -> Result<AssembledContext, ContextError> {
        (**self).build_for_director(state, history, token_budget)
    }

    fn build_for_researcher(
        &self,
        query: &ResearchQuery,
        history: &[Message],
        token_budget: usize,
    ) -> Result<AssembledContext, ContextError> {
        (**self).build_for_researcher(query, history, token_budget)
    }
}
