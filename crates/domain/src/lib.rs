//! Domain records, FSM const transition tables, TaskStore wrapper. Pure data and invariants.

// The `Fsm` derive emits fully-qualified `::domain::Transition` etc. paths so
// external consumers need no `use` statement. From inside `domain` itself,
// `::domain::*` does not resolve without a crate alias. This line registers
// the crate as `domain` for its own macro expansions. Do not remove.
extern crate self as domain;

mod amendment;
mod attempt;
mod audit;
mod background;
mod breaks;
mod bundle;
mod cause;
mod check;
mod criteria;
mod direction;
mod failure;
mod fsm;
mod graph;
mod id;
mod note;
mod plan;
mod request;
mod review;
mod role;
mod rule;
mod scope;
mod source;
mod stop;
mod tick;
mod verdict;
mod work;

pub use amendment::{
    AmendedBy, Amendment, AmendmentCheck, AmendmentStanding, AppliedBy, Change, ProposedChange, ReviewerCheck,
    SavedCheck, entry_mark,
};
pub use attempt::{
    ChangedFile, ChangedFiles, FailedAttempt, FileState, Guidance, RetryStart, UnfinishedAttempt, UnfinishedChanges,
};
pub use audit::{
    Audit, AuditCheck, AuditDue, AuditFinding, AuditLook, AuditOutcome, AuditReviewer, AuditSentence, CheckKind,
    Opinion, Proof, ProofRun, ProofRuns, ProofVerdict, ReviewerJob, ReviewerOutcome, SentenceKind, TokenCount,
};
pub use background::BackgroundItem;
pub use breaks::{BreakCheck, BreakOutcome, BreakResult};
pub use bundle::{Bundle, BundleStatus, RecordedRun, RecordedRuns};
pub use cause::FailureCause;
pub use check::CheckRun;
pub use criteria::{AcceptanceCriteria, Criterion};
pub use direction::{Direction, DirectionAnswer, RedCheck, repairs};
pub use failure::FailureReason;
pub use fsm::{FsmError, FsmErrorKind, TargetKind, Transition};
pub use graph::{GraphError, WorkGraph};
pub use id::{AuditId, BundleId, CheckRunId, NoteId, PlanId, ReviewId, TickId, WorkId, generate_id, now_millis};
pub use note::OperatorNote;
pub use plan::{PLAN_BRANCH_PREFIX, Plan, PlanStatus, own_plan_branch};
pub use request::{AnsweredBy, FileAnswer, FileRequest, FileSentence};
pub use review::{AcceptDecision, CriterionResult, CriterionStatus, Review, decide_accept, verdict_kind};
pub use role::Role;
pub use rule::{PhaseItem, PlanRule, RuleItems, RuleResult, RuleStatus};
pub use scope::{scope_allows, scope_names};
pub use source::{DocSentence, PathUse, SortedPath, SourceDoc, SourcePhase};
pub use stop::{GivenUp, NoRetry};
pub use tick::{Tick, TickError};
pub use verdict::{CriterionEvidence, EvidenceSource, ReviewIssue, Severity, Verdict};
pub use work::{Work, WorkStatus};
