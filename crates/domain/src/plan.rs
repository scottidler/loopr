//! `Plan` record type and `PlanStatus` state machine.
//!
//! A `Plan` is the top-of-hierarchy objective a user files via
//! `loopr plan "..."`. Stage 5 carries the minimum field set: `id`,
//! `updated_at`, `created_at`, `goal`, `status`. Later stages layer
//! parent/child relations, acceptance criteria, tier, and decomposer
//! state onto record types introduced there.

use serde::{Deserialize, Serialize};
use strum::Display;

use derive::{Fsm, Record};

use crate::amendment::{Amendment, AmendmentStanding};
use crate::audit::Audit;
use crate::background::BackgroundItem;
use crate::id::{PlanId, now_millis};
use crate::{FsmError, Role, Transition};

/// What the name of every Plan's own branch starts with.
pub const PLAN_BRANCH_PREFIX: &str = "loopr/plan-";

/// The branch that loopr creates for a Plan when `integrator.integration-branch`
/// is on.
pub fn own_plan_branch(plan_id: &PlanId) -> String {
    format!("{PLAN_BRANCH_PREFIX}{plan_id}")
}

/// Lifecycle state for `Plan`. Copies v4's proven `hierarchy.yml` transition
/// table (Draft/Pending/Active terminalized to Complete/Superseded/Abandoned),
/// with `Auditing` between `Active` and `Complete`.
///
/// Display output is lowercase to match the serde wire form — the Record
/// derive calls `ToString::to_string` on indexed fields, so the index map
/// value and the on-disk JSON value must use the same spelling.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Display, Fsm)]
#[serde(rename_all = "lowercase")]
#[strum(serialize_all = "lowercase")]
#[fsm(
    role = crate::Role,
    // `Stalled` is intentionally absent from `terminal`: the FSM derive
    // forbids terminal states from having outgoing edges, and Stalled has
    // two legitimate operator-recovery overrides (`=> Active` to revive,
    // `=> Abandoned` to kill outright). `Stalled.is_terminal()` therefore
    // returns `false` — Stalled is a quiescent, non-terminal state that
    // the daemon's reconcile loop must skip.
    terminal = [Complete, Superseded, Abandoned],
    transitions(
        Draft   => Pending    by (Reactor),
        Draft   => Active     by (Reactor),
        Draft   => Superseded by (Reactor, Director),
        Draft   => Abandoned  by (Reactor, Director),
        Pending => Active     by (Reactor),
        Pending => Superseded by (Reactor, Director),
        Pending => Abandoned  by (Reactor, Director),
        Active  => Auditing   by (Reactor),
        Active  => Stalled    by (Director, Reactor),
        Active  => Superseded by (Reactor, Director),
        Active  => Abandoned  by (Reactor, Director),
        // The only way to `Complete`. A person can stall or abandon a Plan in
        // its audit, and nobody can skip the audit.
        Auditing => Complete  by (Reactor),
        Auditing => Active    by (Reactor),
        Auditing => Stalled   by (Director, Reactor),
        Auditing => Abandoned by (Reactor, Director),
    ),
    overrides(
        Active  => Draft     by (Director),
        Pending => Draft     by (Director),
        Stalled => Active    by (Director),
        // A `Stalled` Plan must be directly killable. Without this edge
        // the only exit is `Stalled => Active`, forcing a
        // resurrect-then-kill dance that respawns a Director on the
        // intermediate `Active` hop. Director-role so the operator's
        // `plan override --to abandoned` (and the Director's own
        // give-up path) can terminate an escalated Plan in one step.
        Stalled => Abandoned by (Director),
    ),
)]
pub enum PlanStatus {
    Draft,
    Pending,
    Active,
    /// Every Work has ended, and the merged branch is compared with the plan.
    Auditing,
    Complete,
    Stalled,
    Superseded,
    Abandoned,
}

impl PlanStatus {
    /// Loopr has something to do on the Plan, so it needs a runner.
    pub fn is_live(self) -> bool {
        matches!(self, PlanStatus::Active | PlanStatus::Auditing)
    }
}

/// User-filed objective. Persisted at `<target>/.loopr/taskstore/plans.jsonl`
/// via the `Record` derive.
#[derive(Debug, Clone, Serialize, Deserialize, Record)]
#[serde(deny_unknown_fields)]
pub struct Plan {
    pub id: PlanId,
    pub updated_at: i64,
    pub created_at: i64,
    pub goal: String,
    #[record(indexed)]
    pub status: PlanStatus,
    /// What the decomposer gave to no Work. `None` is "not recorded": the Plan
    /// is not decomposed yet, it is older than this field, or the write
    /// failed. An empty list is "none".
    #[serde(default)]
    pub background: Option<Vec<BackgroundItem>>,
    /// Why the Plan stalled. Set by [`Plan::stall`], and gone when the Plan is
    /// active again.
    #[serde(default)]
    pub stalled_reason: Option<String>,
    /// The branch that the Works of this Plan start from and are merged into.
    /// `None` on a Plan from before this field.
    #[serde(default)]
    pub branch: Option<String>,
    /// The commit that `branch` was on when the Plan was created.
    #[serde(default)]
    pub base_commit: Option<String>,
    /// Set when `goal` is a planning doc. Then each phase is one Work. `None` on a
    /// Plan from a goal, and on rows from before the field.
    #[serde(default)]
    pub doc: Option<crate::SourceDoc>,
    /// Which goals of the doc have the owners that the reply about the phases names, and
    /// why nobody has proved them. `None` when every owner is proved, on a Plan from a
    /// goal, and on rows from before the field.
    #[serde(default)]
    pub unproven_owners: Option<String>,
    /// The changes to `goal`, the oldest first. Nothing is taken out. The text of every
    /// applied one is in `goal`.
    #[serde(default)]
    pub amendments: Vec<Amendment>,
}

impl Plan {
    /// New Plan: fresh PlanId, status = Active, created_at = updated_at = now.
    ///
    /// Stage 5 has no clarity / interview loop; a user-filed goal is
    /// immediately Active. Later stages may reintroduce Draft as the birth
    /// state by changing this one line.
    pub fn new(goal: String) -> Self {
        let now = now_millis();
        Self {
            id: PlanId::new(),
            updated_at: now,
            created_at: now,
            goal,
            status: PlanStatus::Active,
            background: None,
            stalled_reason: None,
            branch: None,
            base_commit: None,
            doc: None,
            unproven_owners: None,
            amendments: Vec::new(),
        }
    }

    /// The changes that are in `goal`, in the order in which they were applied: one that waits
    /// is void as soon as another one is applied.
    pub fn applied_amendments(&self) -> impl Iterator<Item = &Amendment> {
        self.amendments.iter().filter(|a| a.applied_at.is_some())
    }

    /// The number of the newest change that is in `goal`, as [`Self::number_of`] counts.
    pub fn newest_applied(&self) -> Option<usize> {
        let at = self.amendments.iter().rposition(|a| a.applied_at.is_some());
        at.map(|at| at + 1)
    }

    /// The number of `amendment` as a person reads it: from 1, the oldest first. Nothing is taken
    /// out of the list, so it stays. One that is not saved yet has the next number.
    pub fn number_of(&self, amendment: &Amendment) -> usize {
        let answer = |a: &Amendment| a.audit.clone().zip(a.direction);
        let is_the_same = |known: &Amendment| match answer(amendment) {
            None => known == amendment,
            its_answer => answer(known) == its_answer,
        };
        let at = self.amendments.iter().position(is_the_same);
        at.unwrap_or(self.amendments.len()) + 1
    }

    /// What became of `amendment`, one of this Plan. `audits` are all of the Plan, the first
    /// round first, and `tip` is the last commit of its branch. Without it, nobody asks
    /// whether the branch has moved.
    pub fn standing_of(&self, amendment: &Amendment, audits: &[Audit], tip: Option<&str>) -> AmendmentStanding {
        if amendment.applied_at.is_some() {
            return AmendmentStanding::Applied;
        }
        let void = AmendmentStanding::Void;
        if self.status.is_terminal() {
            return void("the Plan has ended");
        }
        if self.applied_amendments().count() != amendment.after {
            return void("the text of the plan was changed after it was written");
        }
        let last = audits.last().filter(|last| Some(&last.id) == amendment.audit.as_ref());
        let Some(last) = last else {
            return void("another round of the audit has begun");
        };
        if tip.is_some() && tip != amendment.tip.as_deref() {
            return void("the branch has changed");
        }
        let answer = last.directions.last();
        if last.directions.len().checked_sub(1) != amendment.direction {
            return void("the Director has answered again");
        }
        if !answer.is_some_and(|answer| answer.is_about_what_is_open(last)) {
            return void("what it is about is not open any more");
        }
        AmendmentStanding::Waiting
    }

    /// Read current status. The field is `pub`; this method exists for
    /// method-chain call sites.
    pub fn status(&self) -> PlanStatus {
        self.status
    }

    /// Validated FSM transition. Delegates to the Fsm-derived
    /// `validate_transition`. On any state-changing result (`Changed`),
    /// updates `self.status` and `self.updated_at`. `Unchanged` (from == to)
    /// leaves state intact. Invalid transitions return `FsmError`.
    #[tracing::instrument(
        level = "debug",
        skip_all,
        fields(record_kind = "plan", record_id = %self.id, from = ?self.status, target = ?target, role = ?role),
        ret,
        err,
    )]
    pub fn transition(&mut self, target: PlanStatus, role: Role) -> Result<Transition, FsmError<PlanStatus>> {
        let result = PlanStatus::validate_transition(self.status, target, role)?;
        if result != Transition::Unchanged {
            self.enter(target);
        }
        Ok(result)
    }

    /// Validated FSM override. Delegates to the Fsm-derived
    /// `validate_override`, which itself tries `validate_transition` first
    /// and falls through to the override table only on rejection. Any
    /// state-changing result (`Changed` or `Override`) updates `self.status`
    /// and `self.updated_at`; only `Unchanged` leaves state intact.
    #[tracing::instrument(
        level = "debug",
        skip_all,
        fields(record_kind = "plan", record_id = %self.id, from = ?self.status, target = ?target, role = ?role, override_ = true),
        ret,
        err,
    )]
    pub fn override_status(&mut self, target: PlanStatus, role: Role) -> Result<Transition, FsmError<PlanStatus>> {
        let result = PlanStatus::validate_override(self.status, target, role)?;
        if result != Transition::Unchanged {
            self.enter(target);
        }
        Ok(result)
    }

    /// Go to `Stalled` and keep the reason. Every step that stalls a Plan uses
    /// this and not `transition`, so that the operator can read why. A Plan
    /// that is stalled already keeps its first reason.
    pub fn stall(&mut self, reason: String, role: Role) -> Result<Transition, FsmError<PlanStatus>> {
        let result = self.transition(PlanStatus::Stalled, role)?;
        if result != Transition::Unchanged {
            self.stalled_reason = Some(reason);
        }
        Ok(result)
    }

    fn enter(&mut self, target: PlanStatus) {
        self.status = target;
        self.updated_at = now_millis();
        if target == PlanStatus::Active {
            self.stalled_reason = None;
        }
    }
}
