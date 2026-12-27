//! `DecomposerError`: typed failure modes of `decompose`.
//!
//! Each variant names a distinct caller-distinguishable failure. The
//! daemon's `plan.create` handler maps these to log messages and
//! structured span fields; the retry-with-error-in-prompt path uses
//! the `Display` impl as the error text embedded into the retry
//! prompt so the model can self-correct.

use domain::PlanId;
use llm::LlmError;

#[derive(Debug, thiserror::Error)]
pub enum DecomposerError {
    /// The LLM call failed after the last retry. Carries the last
    /// error so callers can inspect whether it was `Retryable` (the
    /// caller may choose to loop again) or `Fatal` (bail to user).
    /// Boxed: `LlmError` is large (its `Fatal` body can be several KiB),
    /// and inlining it bloated every `DecomposerError` (and the
    /// `Result<_, ValidationFailure>` carrying it) past the
    /// large-error-variant threshold.
    #[error("LLM call failed: {0}")]
    LlmFailed(#[from] Box<LlmError>),

    /// The model returned `children: []`. Scope memo A+1: bail loudly.
    #[error("LLM produced zero child Works for plan {0}")]
    ZeroChildren(PlanId),

    /// The model returned more children than `decomposer.max_children`
    /// allows. The handler spawns an Implementer per unblocked Work with
    /// no pool cap, so an oversized decomposition would fan out too many
    /// concurrent agents; bail (after the retries) and ask for fewer,
    /// coarser Works.
    #[error("LLM produced {count} child Works; max-children is {max}. Decompose into at most {max} coarser Works.")]
    TooManyChildren { count: usize, max: usize },

    /// One or more children named a sibling title that did not appear
    /// in the same batch. The LLM hallucinated a dependency target.
    #[error("unresolved sibling dependencies: {0}")]
    UnresolvedDeps(String),

    /// Title-to-id resolution produced a DAG with a cycle among the
    /// named titles.
    #[error("dependency cycle among: {0}")]
    CycleDetected(String),

    /// Workspace scan (`git ls-files` + fallback) failed at the IO
    /// layer. Empty workspace is legal (yields `(empty workspace)`);
    /// this variant fires only on permissions / non-existent target.
    #[error("workspace scan failed: {0}")]
    WorkspaceScanFailed(String),

    /// A Work's `acceptance_criteria` came back empty and markdown
    /// extraction from its `content` also yielded zero criteria. A
    /// Work with empty AC would deadlock Stage 7's
    /// `Ready -> InProgress` precondition, so we bail at decompose
    /// time rather than persist the broken record.
    #[error("Work {0:?} has zero acceptance criteria; LLM must produce at least one")]
    EmptyAcceptanceCriteria(String),

    /// The `llm` crate returned a well-formed `ToolCall` (tool-use
    /// block present, `input` is valid JSON), but the `input` did not
    /// deserialize into `DecomposeResponse` — missing `children`
    /// field, wrong per-child shape, non-string `title`, etc. This
    /// is a decomposer-layer structural problem distinct from
    /// `llm::FatalReason::SchemaValidation`.
    #[error("tool_call input didn't deserialize into decompose schema: {0}")]
    MalformedChildren(String),

    /// Two or more children in the same decomposition normalize to
    /// the same title (after `trim().to_lowercase()`). The
    /// server-side title-to-id map cannot disambiguate dependency
    /// targets.
    #[error("LLM produced duplicate child titles: {0:?}")]
    DuplicateTitles(Vec<String>),

    /// At least one child's `title` was empty or whitespace-only.
    /// Included in its own variant (rather than folded into
    /// `MalformedChildren`) because the semantics is "the model
    /// produced a well-shaped but unusable Work" — a distinct failure
    /// from schema malformation. The usize is the child's index into
    /// the `children` array so the retry prompt can point at it.
    #[error("child at index {0} has empty title")]
    EmptyTitle(usize),

    /// A child's `files` scope was empty (or omitted). Since Phase 14
    /// the per-Work `files` list is both the staging allow-list and the
    /// propose-time scope gate, so an empty scope would leave the Work
    /// with no enforceable boundary. Rejected at produce time and routed
    /// through the retry-with-error path so the model re-emits the Work
    /// with a concrete file list.
    #[error("child {0:?} has an empty `files` scope; list the files this Work will create or modify")]
    EmptyFiles(String),

    /// A child's `content` was blank (or omitted). It becomes the Work's
    /// `brief`, the only full statement of what to build that the implementer
    /// and reviewer get. Takes the same retry-with-error path as
    /// `EmptyFiles`.
    #[error("child {0:?} has a blank `content`; write the full brief for this Work")]
    EmptyBrief(String),

    /// A child's `files` scope contained an unusable path: absolute, a
    /// parent-traversal (`..`), or a backslash separator. The per-Work scope
    /// is rendered into the implementer/reviewer prompts (Phase-5 finding
    /// 10) and is meaningless — or an escape — if it isn't a repo-relative
    /// forward-slash path. Caught at produce time and routed through the
    /// retry-with-error path so the model re-emits a clean scope.
    #[error("child {child:?} has invalid scope path {path:?}: {why}")]
    InvalidFiles {
        child: String,
        path: String,
        why: &'static str,
    },

    /// The reply left out an item of the plan, or assigned one wrongly. The
    /// text names every fault, the missing item numbers first.
    #[error("{0}")]
    PlanItems(String),

    /// The planning doc of the Plan cannot be built. It was accepted when the Plan was
    /// created, so only another version of loopr can say so later.
    #[error(transparent)]
    Refused(#[from] crate::doc::Refused),

    /// The reply does not fill the phases of the planning doc. The text names every
    /// fault, those of the items' owners too.
    #[error("{0}")]
    Phases(String),

    /// Failure constructing or rendering a `.pmt` template via the
    /// `context::PromptLoader`. Surfaces e.g. a malformed override
    /// `.pmt` file in `<target>/.loopr/prompts/`, or a missing
    /// template under any layer.
    #[error("prompt error: {0}")]
    Prompt(#[from] context::PromptError),
}

impl DecomposerError {
    /// The model has written something, and nobody can say what: it is no JSON, it has
    /// another shape, or it was cut off.
    pub(crate) fn is_unreadable_reply(&self) -> bool {
        match self {
            Self::MalformedChildren(_) => true,
            Self::LlmFailed(error) => error.is_unreadable_reply(),
            _ => false,
        }
    }

    /// Asking again would fail in the same way.
    pub(crate) fn is_final(&self) -> bool {
        matches!(self, Self::LlmFailed(error) if error.is_final())
    }
}
