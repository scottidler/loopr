//! Director: long-lived per-Plan Opus supervisor.
//!
//! `run_director` polls TaskStore via `DirectorStore`, assembles a state
//! summary via `context::build_for_director`, calls the LLM, parses
//! `DirectorAction`s, and dispatches them through `WorkSpawner`.
//!
//! The Director supplements the daemon's reactive dep-gate promotion (1.1)
//! and inline Reviewer to Integrator chain (Stage 8) by handling the
//! states those paths cannot resolve on their own: `Reviewed` Bundles
//! awaiting acceptance policy, `Blocked` Works needing recovery, and the
//! goal-completion audit.
//!
//! Loop shape (mirrors Implementer's outer-loop + parse-retry sub-loop):
//! 0. Read the Plan's status, here and again after step 3. On a Plan that is
//!    not active, the run ends and nothing is carried out. Then the repairs of an
//!    audit that are over are given up (`Work::given_up`).
//! 1. Reconcile sweep promotes `Integrated` Works to `Done` and reports
//!    GoalComplete (`Ok(true)` exits the run).
//! 2. Build `context::DirectorState` from store snapshots.
//! 3. Call `context.build_for_director` to assemble system prompt + state
//!    user message. `skip.rs` decides whether this pass needs the call; a
//!    skipped one counts as the answer `done`.
//! 4. Inner parse-retry sub-loop: re-prompt within the same iteration when a
//!    reply cannot be read, or when an order in it does not fit what this pass
//!    has shown (`seen.rs`); only successful turns enter cross-iteration history,
//!    avoiding the user/user adjacency that would arise if a failed turn's
//!    error message survived into the next iteration's `build_for_director`
//!    call (which always appends a fresh state user message). A reply that
//!    opens the log of an attempt is answered here as well (`log.rs`).
//! 5. Lifeguard `record_parse_failure` after the sub-loop exhausts its
//!    requery budget; escalation returns `DirectorError::Lifeguard`.
//! 6. Execute parsed actions through `WorkSpawner`; `NeedHelp` exits with
//!    `DirectorError::NeedHelp` and no restart. When the only open Work is the
//!    repair of an audit, that one is given up instead.
//! 7. Sleep `poll_interval_secs` (or `idle_interval_secs` when no actions
//!    were taken), interruptible by `deps.shutdown`.
//!
//! Restart story: `max_restarts` retries on transient failures (Llm,
//! Store, Context, Parse, Lifeguard). History is cleared on every restart
//! because the LLM context that led to the error is suspect; the reconcile
//! sweep re-derives ground truth from the store at the top of every
//! iteration. The limits on passes and time (`limits.rs`) go on over a
//! restart, and one that the budget forbids is not made. A model that refuses
//! is no transient failure: the Plan stalls.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::RwLock as StdRwLock;
use std::time::Duration;

use serde::Serialize;
use thiserror::Error;
use tokio::sync::Notify;
use tracing::{debug, info, instrument, warn};

use context::{ContextBuilder, ContextError};
use domain::{BundleId, BundleStatus, GivenUp, Guidance, NoteId, PlanId, Work, WorkId, WorkStatus};
use llm::{FatalReason, LlmClient, LlmError, Message, StageRun};
use store::StoreError;

use crate::config::DirectorConfig;
use crate::lifeguard::{Decision, ParseFailures};
use crate::reply::{self, Reply, ask_again, cut_off};
use crate::shutdown::Shutdown;

/// Errors emitted by `run_director`.
#[derive(Debug, Error)]
pub enum DirectorError {
    #[error("llm error: {0}")]
    Llm(#[from] llm::LlmError),
    #[error("lifeguard escalation: {0}")]
    Lifeguard(String),
    #[error("director emitted need_help: {0}")]
    NeedHelp(String),
    #[error("store error: {0}")]
    Store(#[from] StoreError),
    #[error("parse error: {0}")]
    Parse(String),
    #[error("context error: {0}")]
    Context(#[from] ContextError),
    #[error("invalid id: {0}")]
    Id(String),
    #[error("fsm transition failed: {0}")]
    Fsm(String),
}

/// Snapshot of a live Director task's mode FSM and pattern tracker
/// state, taken at the end of each iteration after the pattern tracker
/// block. Written into the daemon's per-Plan sidecar
/// (`DaemonContext::director_statuses`) and read by the `director.status`
/// IPC verb to surface "is this Plan in Conservative? what is the
/// no-progress streak?" without grepping `events.log`.
///
/// Entries are inserted on first write and removed by the Director
/// task body on exit (terminal Plan transition or daemon shutdown).
/// Absence from the map means the Plan has no live Director — the
/// status verb renders that as "director: not running".
#[derive(Debug, Clone, Serialize)]
pub struct DirectorStatusSnapshot {
    /// Current escalation mode. PascalCase wire form via `DirectorMode`'s
    /// `serde(rename_all = "PascalCase")`.
    pub mode: DirectorMode,
    /// Pattern tracker's no-progress streak depth. Compared against
    /// `PatternConfig::escalation_threshold` to predict when the mode
    /// FSM will next fire `EscalationTripped`.
    pub no_progress_streak: u32,
    /// Length of the trailing run of identical action fingerprints in
    /// the tracker's window. Compared against
    /// `PatternConfig::same_action_threshold` for the SameAction trip
    /// preview.
    pub same_action_streak: u32,
    /// Director iteration counter (1-based after the first reconcile).
    pub iteration: u32,
    /// Kind of the first action emitted this iteration:
    /// `accept_bundle` / `retry_work` / `assign_work` / `done` /
    /// `need_help`. `None` when the parse-retry sub-loop exhausted
    /// with no actions.
    pub last_action_kind: Option<String>,
    /// Bundle id / Work id targeted by the first action this
    /// iteration. `None` for `done` / `need_help`.
    pub last_action_target_id: Option<String>,
    /// Millis-since-epoch timestamp captured at the end of the
    /// iteration that emitted `last_action_kind`. `None` when
    /// `last_action_kind` is `None`.
    pub last_action_ts: Option<i64>,
    /// Number of unread operator notes returned by
    /// `list_unread_notes_for_plan` at the top of this iteration.
    pub unread_note_count: usize,
    /// Phase 10 grace counter: consecutive `NeedsOperator` iterations
    /// without an operator note. Compared against
    /// `DirectorConfig::needs_operator_grace_iters` for the Stalled
    /// escalation preview.
    pub needs_operator_iters: u32,
}

/// Typed alias for the daemon's per-Plan Director status sidecar.
/// `std::sync::RwLock` so the sync IPC read path does not need to
/// `.await` to peek; writes are a single `HashMap::insert` held for
/// microseconds.
pub type DirectorStatusMap = Arc<StdRwLock<HashMap<PlanId, DirectorStatusSnapshot>>>;

/// Dependencies injected into `run_director`. Mirrors the Implementer's
/// `Deps<L, T, S, C>` pattern: one generic flows through the function
/// signature; concrete trait bounds live here.
pub struct DirectorDeps<L, S, C, P>
where
    L: LlmClient,
    S: DirectorStore,
    C: ContextBuilder,
    P: WorkSpawner,
{
    pub llm: L,
    pub store: S,
    pub context: C,
    pub spawner: P,
    pub config: DirectorConfig,
    /// The target repo. The traces of its runs are found by it.
    pub target: PathBuf,
    /// Read before each model call, and ends every sleep.
    pub shutdown: Shutdown,
    /// Phase 9: per-Plan wake-up channel. The IPC handler for
    /// `director.chat` calls `notify_one()` on the matching Plan's
    /// `Notify` after persisting the OperatorNote so the Director
    /// preempts its inter-iteration sleep instead of waiting for the
    /// next `idle_interval_secs` tick. One `Arc<Notify>` per Plan
    /// keeps notes routed precisely; a process-wide channel would
    /// spuriously wake every Director task on every note.
    pub operator_notify: Arc<Notify>,
    /// Per-Plan status sidecar: the daemon's
    /// `Arc<RwLock<HashMap<PlanId, DirectorStatusSnapshot>>>`. The
    /// Director writes the freshly built snapshot at the end of every
    /// iteration after the pattern tracker block; the IPC handler for
    /// `director.status` reads it.
    pub director_statuses: DirectorStatusMap,
}

// Reconcile sweep (`reconcile_director`) lives in its own submodule
// (mirroring `mode.rs` / `pattern.rs`) to keep this file under the
// 1500-line bloat-task cap; re-exported below so `director::reconcile_director`
// keeps working for every existing caller.

/// Hard cap on the Director's in-memory `history` Vec. The prompt
/// assembler re-trims by token budget every iteration; this only bounds
/// the retained Vec so a multi-day Plan's history can't grow without
/// limit. 40 messages ≈ 20 turns — well beyond any token-budget trim.
const DIRECTOR_HISTORY_MAX_MESSAGES: usize = 40;

/// Maximum operator notes rendered into a single Director user prompt.
/// The Phase-2 design promised a "top 8 + N more" cap that was never
/// implemented, so a Plan accumulating notes could blow the prompt
/// budget. The newest 8 are rendered; older unread notes are summarized
/// by a trailing marker line.
const OPERATOR_NOTES_RENDER_CAP: usize = 8;

/// Iterations a Director session must complete before a subsequent
/// transient failure resets the restart budget. Without this, the
/// restart counter only ever climbs, so a multi-day Plan dies on its
/// `max_restarts + 1`-th transient blip EVER (bullet 7). A session that
/// ran healthily for this many iterations has proven the LLM/store path
/// works; a later blip is a fresh transient and gets a fresh budget.
const HEALTHY_ITERS_BEFORE_RESTART_RESET: u32 = 10;

/// Base unit for the exponential restart backoff. `restart` 1 sleeps
/// 1x, 2 sleeps 2x, 3 sleeps 4x, capped at `RESTART_BACKOFF_CAP`. A
/// store/LLM outage used to burn all restarts in milliseconds; the
/// backoff spaces them so a transient outage can clear.
const RESTART_BACKOFF_BASE: Duration = Duration::from_millis(250);
/// Ceiling on a single restart backoff sleep.
const RESTART_BACKOFF_CAP: Duration = Duration::from_secs(10);

/// Exponential backoff for restart attempt `restart` (1-based), capped.
pub fn restart_backoff(restart: u32) -> Duration {
    let shift = restart.saturating_sub(1).min(16);
    let scaled = RESTART_BACKOFF_BASE.saturating_mul(1u32 << shift);
    scaled.min(RESTART_BACKOFF_CAP)
}

/// Long-running per-Plan supervisor task.
#[instrument(
    name = "director.run",
    level = "info",
    skip_all,
    fields(
        plan_id = %plan_id,
        iteration = tracing::field::Empty,
        restart = tracing::field::Empty,
        restart_reason = tracing::field::Empty,
    ),
    err,
)]
pub async fn run_director<L, S, C, P>(plan_id: &PlanId, deps: &DirectorDeps<L, S, C, P>) -> Result<(), DirectorError>
where
    L: LlmClient,
    S: DirectorStore,
    C: ContextBuilder,
    P: WorkSpawner,
{
    let max_restarts = deps.config.max_restarts;
    let mut restart: u32 = 0;
    let mut limits = Limits::new();

    'restart: loop {
        let mut iterations_completed: u32 = 0;
        let result: Result<(), DirectorError> =
            run_director_inner(plan_id, deps, &mut limits, &mut iterations_completed).await;
        match result {
            Ok(()) => return Ok(()),
            Err(DirectorError::NeedHelp(reason)) => return Err(DirectorError::NeedHelp(reason)),
            Err(e) if restart < max_restarts || iterations_completed >= HEALTHY_ITERS_BEFORE_RESTART_RESET => {
                // Bullet 7: reset the restart budget when the failed
                // session ran healthily for a while — a long-lived Plan
                // must not accumulate restarts across unrelated transient
                // blips and die on the Nth-ever one.
                //
                // Phase 2 fix: the reset must fire on the FINAL-restart arm
                // too. The guard above is an `||`, not a bare
                // `restart < max_restarts`: even when the budget is already
                // exhausted (`restart == max_restarts`), a session that ran
                // healthily for `HEALTHY_ITERS_BEFORE_RESTART_RESET`
                // iterations before this failure still earns a fresh
                // budget instead of terminating on this, its
                // `max_restarts + 1`-th-ever transient blip.
                if iterations_completed >= HEALTHY_ITERS_BEFORE_RESTART_RESET {
                    debug!(plan_id = %plan_id, iterations_completed, "director: healthy run; resetting restart budget");
                    restart = 0;
                }
                restart += 1;
                let reason = restart_reason_for(&e);
                let backoff = restart_backoff(restart);
                tracing::Span::current().record("restart", restart);
                tracing::Span::current().record("restart_reason", reason);
                warn!(error = %e, restart, restart_reason = reason, max_restarts, backoff_ms = backoff.as_millis() as u64, "director restart");
                // Bullet 7: exponential backoff before the restart, so a
                // store/LLM outage doesn't burn the whole budget in
                // milliseconds. Interruptible by shutdown.
                tokio::select! {
                    biased;
                    _ = deps.shutdown.wait() => {
                        info!(plan_id = %plan_id, "director shutdown during restart backoff; exiting");
                        return Ok(());
                    }
                    _ = tokio::time::sleep(backoff) => {}
                }
                // The gate that the daemon asks before it starts a Director.
                if !deps.spawner.may_start_director(plan_id) {
                    warn!(plan_id = %plan_id, "director: no restart, the budget is spent");
                    return Ok(());
                }
                continue 'restart;
            }
            Err(e) => return Err(e),
        }
    }
}

/// Phase 7: classify a `DirectorError` into a stable `&'static str`
/// reason so log readers can grep `restart_reason="llm_retryable"`
/// vs `restart_reason="parse_failure"` without parsing the error
/// message. The set is closed; new error variants must extend this
/// table on landing.
fn restart_reason_for(err: &DirectorError) -> &'static str {
    match err {
        DirectorError::Llm(_) => "llm_retryable",
        DirectorError::Parse(_) => "parse_failure",
        DirectorError::Context(_) => "context_failure",
        DirectorError::Store(_) => "store_failure",
        DirectorError::Id(_) => "id_failure",
        DirectorError::Lifeguard(_) => "lifeguard_escalation",
        DirectorError::NeedHelp(_) => "need_help",
        DirectorError::Fsm(_) => "fsm_failure",
    }
}

/// Phase 7: routing event emitted when the Director's LLM-emitted
/// `accept_bundle` action fires. The Director does not transition
/// the Bundle itself (the daemon's WorkSpawner does); this span
/// records that the Director chose to accept this Bundle so a
/// `director.accept_bundle` grep finds every per-Bundle decision
/// without parsing the iteration log.
#[instrument(
    name = "director.accept_bundle",
    level = "info",
    skip_all,
    fields(plan_id = %plan_id, bundle_id = %bundle_id),
)]
pub fn director_accept_bundle<P: WorkSpawner>(plan_id: &PlanId, bundle_id: &BundleId, spawner: &P) {
    spawner.accept_bundle(bundle_id.clone());
    info!(
        plan_id = %plan_id,
        bundle_id = %bundle_id,
        "director: accept_bundle dispatched"
    );
}

/// Outcome of a single Director iteration.
///
/// - `GoalDone` — `reconcile_director` reported all works terminal with at
///   least one Done, or the last open one was given up; the outer loop returns `Ok(())` to the restart
///   dispatcher, which propagates it to the daemon as "Plan complete."
/// - `PlanInactive`: somebody else stalled or ended the Plan. The reply, if
///   there was one, is not carried out.
/// - `ShuttingDown`: the daemon ends, so no further model call is made.
/// - `Continue { took_action }` — the iteration ran to completion without
///   tripping a terminal error; the outer loop sleeps for
///   `poll_interval_secs` (if any action was dispatched) or
///   `idle_interval_secs` (no action this turn) then runs another
///   iteration.
///
/// Terminal errors (Lifeguard escalation, NeedHelp, retry-budget cap,
/// NeedsOperator grace exceeded) propagate via `Result::Err` and bypass
/// this outcome enum.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DirectorIterOutcome {
    GoalDone,
    PlanInactive,
    ShuttingDown,
    Continue { took_action: bool },
}

/// Per-Plan Director state that persists across iterations of the run
/// loop. Owns the cross-iteration cache the previous monolithic
/// `run_director_inner` kept on the stack: iteration counter, message
/// history, lifeguard, pattern tracker, mode FSM, NeedsOperator grace
/// counter, and the (config-derived) reconcile grace window.
///
/// Production: `run_director_inner` constructs one session per restart
/// attempt and drives it via `run_once` + a sleep/shutdown `select!`.
///
/// Tests: assertions about a single iteration ("did the Director route
/// this action to the spawner?") construct a session and call
/// `run_once(deps)` directly. There is no shutdown plumbing for those
/// tests to forget — the previous repeated-CI-hang failure mode.
pub struct DirectorSession {
    plan_id: PlanId,
    history: Vec<Message>,
    parse_failures: ParseFailures,
    iteration: u32,
    pattern_tracker: DirectorPatternTracker,
    current_mode: DirectorMode,
    needs_operator_iters: u32,
    grace_ms: i64,
    call_skip: CallSkip,
}

impl DirectorSession {
    /// Construct a fresh session. `config` seeds the lifeguard parse-failure
    /// budget, the pattern tracker thresholds, and the reconcile grace
    /// window; mode starts at `Normal` and the grace counter at 0, matching
    /// the previous loop-on-the-stack initial state.
    pub fn new(plan_id: PlanId, config: &DirectorConfig) -> Self {
        // `max_repeat_action` is irrelevant for Director — `check_action`
        // is never invoked. Pass 0 so the field is initialised; only
        // `record_parse_failure` is exercised, governed by `max_parse_failures`.
        let parse_failures = ParseFailures::new(config.max_parse_failures);
        let grace_ms: i64 = (config.reconcile_grace_secs as i64).saturating_mul(1000);
        let pattern_tracker = DirectorPatternTracker::new(config.patterns.clone());
        Self {
            plan_id,
            history: Vec::new(),
            parse_failures,
            iteration: 0,
            pattern_tracker,
            current_mode: DirectorMode::Normal,
            needs_operator_iters: 0,
            grace_ms,
            call_skip: CallSkip::default(),
        }
    }

    /// Iteration counter — observable for the outer loop's `debug!`
    /// telemetry so the `tokio::select!` arm can log which iteration the
    /// sleep/shutdown wait belongs to.
    pub fn iteration(&self) -> u32 {
        self.iteration
    }

    /// The body of [`run_once`](Self::run_once). `stage` collects the state it
    /// works on and the actions it takes.
    async fn iterate<L, S, C, P>(
        &mut self,
        deps: &DirectorDeps<L, S, C, P>,
        stage: &mut StageRun,
    ) -> Result<DirectorIterOutcome, DirectorError>
    where
        L: LlmClient,
        S: DirectorStore,
        C: ContextBuilder,
        P: WorkSpawner,
    {
        let plan_id = &self.plan_id;

        // The sweep below gives orders too.
        if !plan_is_active(plan_id, &deps.store).await? {
            stage.output("plan_inactive", &true);
            return Ok(DirectorIterOutcome::PlanInactive);
        }

        // Before the model is asked: it may not order another attempt of such a Work, and
        // the runner of the Plan does not look between two passes.
        for work in deps.store.list_works_for_plan(plan_id).await? {
            if let Some(why) = work.given_up(deps.config.max_work_attempts) {
                // Boxed, because this future is as large as the stack allows.
                Box::pin(give_up_repair(deps, work, why)).await?;
            }
        }

        // 1. Reconcile sweep.
        let goal_done = reconcile_director(plan_id, &deps.store, &deps.spawner, self.grace_ms).await?;
        if goal_done {
            info!(plan_id = %plan_id, "director: goal complete; exiting");
            stage.output("goal_done", &true);
            return Ok(DirectorIterOutcome::GoalDone);
        }

        let iteration = self.iteration;
        tracing::Span::current().record("iteration", iteration);
        info!(iteration, plan_id = %plan_id, "director iteration start");

        // 2. Build state; stamp the current mode so the user-prompt
        //    label tells the LLM which mode-aware block to apply.
        let mut state = build_director_state(plan_id, &deps.store).await?;
        // Before the model is asked: it can neither answer the question nor retry.
        if let Some(question) = stall::open_questions(&state.blocked) {
            warn!(plan_id = %plan_id, iteration, %question, "director: a Work waits for the operator; transitioning Plan -> Stalled");
            return Err(stall_plan_and_need_help(deps, plan_id, question).await);
        }
        state.mode = self.current_mode.as_str().to_string();
        // Render the operator-tunable retry budget into the user prompt
        // (bullet 16) so the LLM's retry guidance tracks config instead of
        // a hardcoded "3" in the cache-stable system prompt.
        state.max_work_attempts = deps.config.max_work_attempts;
        state.max_failure_chars = deps.config.max_failure_chars;

        // 2a. Phase 9: surface any unread operator notes. Notes are
        //     rendered into the `## Operator Notes` section of the user
        //     prompt; their arrival also drives the mode FSM via the
        //     out-of-band `PatternObservation::OperatorNoteArrived`
        //     variant (NOT emitted by the pattern tracker). Demotion
        //     from Conservative/NeedsOperator -> Normal also resets
        //     the tracker's `no_progress_streak` so the next iteration
        //     starts the no-progress detector fresh under operator
        //     watch. Mark-read is deferred until AFTER a successful
        //     LLM round-trip (step 4) so a parse-loop failure or LLM
        //     error does not lose the note's content.
        let unread_notes = deps.store.list_unread_notes_for_plan(plan_id).await?;
        let unread_note_ids: Vec<NoteId> = unread_notes.iter().map(|n| n.id.clone()).collect();
        // Phase 2 fix (bullet: operator-note loss): only the notes that are
        // actually RENDERED into this iteration's prompt may be marked read.
        // A note skipped by the render cap was never seen by the LLM; marking
        // it read anyway would drop it forever (it never re-renders on a
        // later iteration once "read"). `rendered_note_ids` starts as the
        // full unread set and is narrowed to the rendered tail below when
        // the cap trips.
        let mut rendered_note_ids: Vec<NoteId> = unread_note_ids.clone();
        if !unread_notes.is_empty() {
            // Cap rendered notes at OPERATOR_NOTES_RENDER_CAP (bullet 11):
            // render the newest N (the tail of the oldest-first list) plus
            // a marker for the remainder, so a Plan that accumulated many
            // notes cannot blow the prompt budget. Only the rendered tail
            // is marked read after the round-trip; notes beyond the cap
            // stay unread so they render (and get marked read) on a later
            // iteration once the queue drains below the cap.
            let skipped = unread_notes.len().saturating_sub(OPERATOR_NOTES_RENDER_CAP);
            let shown = &unread_notes[skipped..];
            state.operator_notes = shown.iter().map(|n| n.message.clone()).collect();
            state.omitted_notes = skipped;
            rendered_note_ids = shown.iter().map(|n| n.id.clone()).collect();
            let next = next_mode(self.current_mode, &PatternObservation::OperatorNoteArrived);
            if next != self.current_mode {
                info!(
                    plan_id = %plan_id,
                    iteration,
                    from = self.current_mode.as_str(),
                    to = next.as_str(),
                    trigger = "operator_note",
                    note_count = unread_notes.len(),
                    "director.mode_change"
                );
                self.pattern_tracker.reset_no_progress_streak();
                self.current_mode = next;
                // Re-stamp the mode label so the user prompt reflects
                // the post-demotion state on this very iteration.
                state.mode = self.current_mode.as_str().to_string();
            } else {
                debug!(
                    plan_id = %plan_id,
                    iteration,
                    mode = self.current_mode.as_str(),
                    note_count = unread_notes.len(),
                    "director: operator note observed; mode unchanged (idempotent edge)"
                );
            }
        }

        stage.input("state", &state);
        stage.start();
        let seen = Seen::new(&state);

        // 3. Context + LLM.
        let assembled = deps
            .context
            .build_for_director(&state, &self.history, deps.config.token_budget)?;
        let skip_call = self.call_skip.decide(&state, &assembled);
        stage.output("call_skipped", &skip_call);

        // 4. Same-iteration parse-retry sub-loop. Only a successful turn
        //    enters cross-iteration history; failed turns stay local to the
        //    sub-loop, preventing user/user adjacency on the next iteration.
        let mut messages = assembled.messages.clone();
        // Explicit per-iteration requery counter. The old
        // `(messages.len() - 1) / 2` derivation was wrong:
        // `assembled.messages` already contains the cross-iteration
        // history, so from iteration 3 on `messages.len()` was large and
        // a single parse failure tripped the budget immediately (zero
        // requeries). This counter resets every iteration (it is a local
        // binding) and counts only THIS iteration's parse-retry turns.
        let mut requeries_used: u32 = 0;
        let mut logs = Logs::default();
        let mut refused: Vec<String> = Vec::new();
        let actions: Vec<DirectorAction> = loop {
            if skip_call {
                break CallSkip::answer();
            }
            if deps.shutdown.requested() {
                stage.output("shutting_down", &true);
                return Ok(DirectorIterOutcome::ShuttingDown);
            }
            let model = deps.config.model.as_str();
            let system = assembled.system_prompt.as_str();
            let (reply, _usage) = match reply::call_until(&deps.shutdown, &deps.llm, system, &messages, model).await {
                Ok(reply) => reply,
                // Not an error to restart after.
                Err(e) if deps.shutdown.requested() => {
                    info!(plan_id = %plan_id, error = %e, "director: the last call failed during the shutdown");
                    stage.output("shutting_down", &true);
                    return Ok(DirectorIterOutcome::ShuttingDown);
                }
                // A new session would send the same state and pay for the same answer.
                Err(LlmError::Fatal {
                    reason: FatalReason::Refused { message, .. },
                }) => {
                    warn!(plan_id = %plan_id, iteration, "director: the model refused; transitioning Plan -> Stalled");
                    return Err(stall_plan_and_need_help(deps, plan_id, message).await);
                }
                Err(e) => return Err(e.into()),
            };
            let parsed = match &reply {
                Reply::Whole(raw) => parse_director_actions(raw).map(|parsed| (parsed, raw)),
                Reply::CutOff { limit, .. } => Err(DirectorError::Parse(cut_off(*limit))),
            };
            let (why, request) = match parsed {
                Ok((parsed, raw)) => {
                    // The model took long enough for the operator to stall the
                    // Plan. Its notes stay unread for the next Director.
                    if !plan_is_active(plan_id, &deps.store).await? {
                        stage.output("plan_inactive", &true);
                        stage.output("not_carried_out", &parsed.actions);
                        return Ok(DirectorIterOutcome::PlanInactive);
                    }
                    // The log goes into the messages of this pass alone, so no
                    // later one pays for it.
                    match logs.answer(plan_id, &parsed.actions, deps).await? {
                        Answer::NotAsked => {}
                        Answer::Text(text) => {
                            ask_again(&mut messages, reply, text);
                            continue;
                        }
                        Answer::GiveUp => {
                            warn!(plan_id = %plan_id, iteration, "director: it keeps asking for logs that it cannot have; ending the pass");
                            break Vec::new();
                        }
                    }
                    let misfits = seen.misfits(&parsed.actions);
                    if misfits.is_empty() {
                        self.parse_failures.reset();
                        self.call_skip.answered(&assembled, &parsed);
                        // Append the successful turn (state user msg + assistant)
                        // to cross-iteration history before breaking.
                        self.history.extend(state_to_keep(
                            state,
                            &assembled,
                            &deps.context,
                            deps.config.token_budget,
                        )?);
                        self.history.push(Message::assistant(raw.as_str()));
                        // Bound in-memory history (bullet 16): build_for_director
                        // trims by token budget for the PROMPT, but self.history
                        // itself grew unbounded across a long-lived Plan. Keep
                        // only the most recent DIRECTOR_HISTORY_MAX_MESSAGES;
                        // older turns are re-derived from store ground truth each
                        // iteration anyway.
                        if self.history.len() > DIRECTOR_HISTORY_MAX_MESSAGES {
                            let excess = self.history.len() - DIRECTOR_HISTORY_MAX_MESSAGES;
                            self.history.drain(0..excess);
                        }
                        // Phase 9: render-then-mark. The notes have now
                        // been observed by the LLM (their bodies were in
                        // the rendered user prompt), so it is safe to
                        // stamp `read_at`. Failures here log and continue
                        // — a re-read on the next iteration is benign
                        // (the body just re-renders), so we never let
                        // taskstore hiccups drop the iteration.
                        if !rendered_note_ids.is_empty()
                            && let Err(e) = deps.store.mark_notes_read(&rendered_note_ids).await
                        {
                            warn!(
                                plan_id = %plan_id,
                                iteration,
                                note_count = rendered_note_ids.len(),
                                error = %e,
                                "director: mark_notes_read failed; notes will re-render next iteration"
                            );
                        }
                        if !parsed.dropped.is_empty() {
                            warn!(
                                plan_id = %plan_id,
                                iteration,
                                dropped_arrays = parsed.dropped.arrays,
                                dropped_actions = parsed.dropped.actions,
                                dropped_kinds = ?parsed.dropped.kinds,
                                "director: later action arrays in reply were not executed"
                            );
                        }
                        break parsed.actions;
                    }
                    // None of its orders is carried out. They were given together, on
                    // a state that the model got wrong, and the next reply has all of
                    // them again: one that was carried out would be ordered twice.
                    let why = format!("the orders do not fit the state: {}", misfits.join(" "));
                    let request = format!(
                        "ERROR: Nothing of that reply was carried out, because it does not fit the state above:\n- {}\n\
                         Correct it, and repeat the other orders if they still hold. \
                         Respond with ONLY a valid JSON array of action objects.",
                        misfits.join("\n- ")
                    );
                    (why, request)
                }
                Err(e) => {
                    let request = format!(
                        "ERROR: Could not parse response as a JSON array of action objects. {e}\n\
                         Respond with ONLY a valid JSON array of action objects."
                    );
                    (e.to_string(), request)
                }
            };
            warn!(plan_id = %plan_id, iteration, why, "director: the reply cannot be used; asking again");
            ask_again(&mut messages, reply, request);
            refused.push(why.clone());
            requeries_used += 1;
            if requeries_used >= deps.config.max_requeries {
                if let Decision::Escalate(reason) = self.parse_failures.record() {
                    return Err(DirectorError::Lifeguard(format!("{reason}; the last one: {why}")));
                }
                // Lifeguard counts the strike but allows the outer
                // loop to try again on a fresh iteration.
                break Vec::new();
            }
        };

        if !logs.asked().is_empty() {
            stage.output("logs_asked_for", &logs.asked());
        }
        if !refused.is_empty() {
            stage.output("refused_replies", &refused);
        }
        stage.output("actions", &actions);

        // 5. Execute parsed actions. Each fits what the pass has shown.
        let mut took_action = false;
        for action in &actions {
            match action {
                DirectorAction::AcceptBundle { bundle_id } => {
                    let Ok(id) = bundle_id.parse::<BundleId>();
                    director_accept_bundle(plan_id, &id, &deps.spawner);
                    took_action = true;
                }
                DirectorAction::RetryWork {
                    work_id,
                    failed_attempt: attempt,
                    start,
                    guidance,
                } => {
                    let Ok(wid) = work_id.parse::<WorkId>();
                    let work = deps.store.get_work(&wid).await?;
                    // Orders are fire-and-forget, so an earlier one can land
                    // after the state this reply was based on. The Work's
                    // current attempt then already counts, and reading it as
                    // exhausted would stall a Plan whose last allowed attempt
                    // is running.
                    if work.status != WorkStatus::Blocked || work.attempt_count != *attempt {
                        warn!(plan_id = %plan_id, iteration, work_id = %wid, status = ?work.status, attempt_count = work.attempt_count, attempt, "director: the Work is not blocked on that attempt; skipping retry");
                        continue;
                    }
                    // Its attempt can have ended after this pass had looked for such Works.
                    if let Some(why) = work.given_up(deps.config.max_work_attempts) {
                        Box::pin(give_up_repair(deps, work, why)).await?;
                        took_action = true;
                        continue;
                    }
                    if let Some(why) = work.no_retry() {
                        warn!(plan_id = %plan_id, iteration, work_id = %wid, %why, "director: no further attempt; transitioning Plan -> Stalled");
                        let reason = format!("no further attempt of work {wid}: {why}");
                        return Err(stall_plan_and_need_help(deps, plan_id, reason).await);
                    }
                    // Layer 2 retry-budget cap. Persist Plan -> Stalled BEFORE
                    // returning NeedHelp so a daemon restart's
                    // `resume_live_plans` skips the Plan instead of
                    // respawning a Director that would immediately re-exhaust
                    // the same budget. Layer 1 (in
                    // `transition_and_persist_work`) makes `attempt_count`
                    // 1-based; a Work that has reached Ready three times has
                    // `attempt_count = 3`, and with default
                    // `max_work_attempts = 3` the cap refuses the 4th retry.
                    if work.attempt_count >= deps.config.max_work_attempts {
                        warn!(
                            plan_id = %plan_id,
                            work_id = %wid,
                            attempt_count = work.attempt_count,
                            max_work_attempts = deps.config.max_work_attempts,
                            "director: retry budget exhausted; transitioning Plan -> Stalled"
                        );
                        return Err(stall_plan_and_need_help(
                            deps,
                            plan_id,
                            format!(
                                "retry budget exhausted on work {wid} (attempt_count={} >= max_work_attempts={})",
                                work.attempt_count, deps.config.max_work_attempts
                            ),
                        )
                        .await);
                    }
                    let guidance = Guidance {
                        start: *start,
                        text: guidance.clone(),
                    };
                    deps.spawner.retry_work(plan_id, wid, *attempt, guidance);
                    took_action = true;
                }
                // Answered above.
                DirectorAction::OpenAttempt { .. } => {}
                DirectorAction::AssignWork { work_id } => {
                    let Ok(wid) = work_id.parse::<WorkId>();
                    deps.spawner.assign_work(wid);
                    took_action = true;
                }
                DirectorAction::Done { summary } => {
                    debug!(iteration, summary = %summary, "director done iteration");
                }
                DirectorAction::NeedHelp { reason } => {
                    // The Director of the audit knows the findings and the earlier
                    // repairs, and this one does not.
                    let works = deps.store.list_works_for_plan(plan_id).await?;
                    if let Some((work, why)) = GivenUp::by_the_director(&works, reason)
                        && Box::pin(give_up_repair(deps, work, why)).await?
                    {
                        stage.output("repair_given_up", &true);
                        return Ok(DirectorIterOutcome::GoalDone);
                    }
                    // An LLM-emitted need_help used to exit with the Plan
                    // still Active — an invisible stall: the daemon shows
                    // "not running (plan is Active)" while Reviewed bundles
                    // rot until restart. Persist Plan -> Stalled before
                    // returning, same as the retry-budget / grace exits.
                    warn!(plan_id = %plan_id, reason = %reason, "director emitted need_help; transitioning Plan -> Stalled");
                    return Err(stall_plan_and_need_help(deps, plan_id, reason.clone()).await);
                }
            }
        }

        // 6. Pattern tracker + mode FSM. Observe ONE fingerprint per
        //    iteration (the first emitted action, or `done` when the
        //    parse-retry sub-loop exhausted with no actions). The
        //    state hash is computed from a fresh works+bundles snapshot
        //    AFTER actions executed so spawner side effects (which are
        //    fire-and-forget) are observed on the NEXT iteration —
        //    correct for cycle detection because consecutive iterations
        //    with the same hash mean "actions had no measurable effect."
        let last_action_kind = actions.first().map(|action| action.kind().to_string());
        let last_action_target_id = actions.first().and_then(action_target_id);
        let fingerprint = actions
            .first()
            .map(fingerprint_for_action)
            .unwrap_or_else(ActionFingerprint::done);
        let works_after = deps.store.list_works_for_plan(plan_id).await?;
        let bundles_after = deps.store.list_bundles_for_plan(plan_id).await?;
        let state_hash = compute_state_hash(&works_after, &bundles_after);
        // Director-actionable: a Reviewed bundle (only `accept_bundle`
        // clears it; reconcile never touches Reviewed) or a Blocked Work
        // (the Director must retry it or ask for help; dependency-
        // waiting Works are Pending, not Blocked). Idling while either
        // sits unaddressed engages the no-progress gate below even when
        // the current action is non-mutating `done`.
        let actionable = bundles_after.iter().any(|b| b.status == BundleStatus::Reviewed)
            || works_after.iter().any(|w| w.status == WorkStatus::Blocked);
        if let Some(observation) = self.pattern_tracker.observe(fingerprint, state_hash, actionable) {
            let next = next_mode(self.current_mode, &observation);
            if next != self.current_mode {
                let trigger = pattern_observation_trigger(&observation);
                info!(
                    plan_id = %plan_id,
                    iteration,
                    from = self.current_mode.as_str(),
                    to = next.as_str(),
                    trigger = trigger,
                    "director.mode_change"
                );
                self.current_mode = next;
            }
        }

        // 6a. Phase 10: NeedsOperator -> Stalled grace counter. The note
        //     arrival check at step 2a already demoted the mode AND reset
        //     `no_progress_streak`, but it did NOT touch this counter —
        //     do it here so a single point owns the reset logic. The
        //     trip transitions the Plan to `Stalled` (Director role) and
        //     exits with `NeedHelp`; persist BEFORE NeedHelp so a daemon
        //     restart's `resume_live_plans` skips the Stalled
        //     Plan instead of respawning a Director that would re-trip
        //     the same counter.
        if self.current_mode == DirectorMode::NeedsOperator && unread_note_ids.is_empty() {
            self.needs_operator_iters = self.needs_operator_iters.saturating_add(1);
            if self.needs_operator_iters >= deps.config.needs_operator_grace_iters {
                warn!(
                    plan_id = %plan_id,
                    iteration,
                    needs_operator_iters = self.needs_operator_iters,
                    grace = deps.config.needs_operator_grace_iters,
                    "director: NeedsOperator grace exceeded; transitioning Plan -> Stalled"
                );
                return Err(stall_plan_and_need_help(
                    deps,
                    plan_id,
                    format!(
                        "NeedsOperator timeout: {} iterations without operator note",
                        self.needs_operator_iters
                    ),
                )
                .await);
            }
        } else {
            self.needs_operator_iters = 0;
        }

        // 6b. Phase 2 follow-ups (Item 3): publish the per-iteration
        //     status snapshot to the daemon's sidecar so `loopr director
        //     status <plan>` can render live mode + streak data without
        //     parsing `events.log`. Written AFTER the pattern tracker
        //     observation + Phase 10 grace counter so `mode`,
        //     `no_progress_streak`, and `needs_operator_iters` reflect
        //     this iteration's terminal state. `std::sync::RwLock`
        //     write is held only for the duration of the `insert`; no
        //     `.await` between acquire and drop. Poison degrades to a
        //     skipped snapshot — equivalent to "no update this
        //     iteration," which the IPC handler tolerates.
        let last_action_ts_ms = if last_action_kind.is_some() { Some(domain::now_millis()) } else { None };
        let snapshot = DirectorStatusSnapshot {
            mode: self.current_mode,
            no_progress_streak: self.pattern_tracker.no_progress_streak(),
            same_action_streak: self.pattern_tracker.same_action_streak(),
            iteration,
            last_action_kind,
            last_action_target_id,
            last_action_ts: last_action_ts_ms,
            unread_note_count: unread_note_ids.len(),
            needs_operator_iters: self.needs_operator_iters,
        };
        if let Ok(mut map) = deps.director_statuses.write() {
            map.insert(plan_id.clone(), snapshot);
        }

        Ok(DirectorIterOutcome::Continue { took_action })
    }
}

/// Give up the repair of an audit. `false` when the Work has moved on meanwhile.
async fn give_up_repair<L, S, C, P>(
    deps: &DirectorDeps<L, S, C, P>,
    repair: Work,
    why: GivenUp,
) -> Result<bool, DirectorError>
where
    L: LlmClient,
    S: DirectorStore,
    C: ContextBuilder,
    P: WorkSpawner,
{
    let work_id = repair.id.clone();
    info!(work_id = %work_id, %why, "director: loopr gives the repair of the audit up");
    let saved = deps.spawner.give_up_repair(repair, why).await;
    saved.map_err(|e| DirectorError::Fsm(format!("the repair {work_id} could not be given up: {e}")))
}

/// One restart-attempt of the Director loop. Returns `Ok(())` on
/// GoalComplete, on a Plan that is not active, or on a shutdown; surface-level errors propagate to the
/// outer restart dispatcher. Constructs a `DirectorSession` and drives
/// it via `run_once` + a sleep/shutdown `select!` per iteration.
async fn run_director_inner<L, S, C, P>(
    plan_id: &PlanId,
    deps: &DirectorDeps<L, S, C, P>,
    limits: &mut Limits,
    iterations_completed: &mut u32,
) -> Result<(), DirectorError>
where
    L: LlmClient,
    S: DirectorStore,
    C: ContextBuilder,
    P: WorkSpawner,
{
    let mut session = DirectorSession::new(plan_id.clone(), &deps.config);
    loop {
        match session.run_once(deps).await? {
            DirectorIterOutcome::GoalDone | DirectorIterOutcome::PlanInactive | DirectorIterOutcome::ShuttingDown => {
                return Ok(());
            }
            DirectorIterOutcome::Continue { took_action } => {
                // Record progress for the outer restart-budget reset
                // (bullet 7): this is the count of iterations that
                // completed without erroring.
                *iterations_completed = session.iteration();
                // The pattern tracker and the NeedsOperator grace are the
                // primary brakes; these are the hard caps.
                if let Some(limit) = limits.after_a_pass(&deps.config) {
                    warn!(plan_id = %plan_id, iteration = session.iteration(), %limit, "director: a limit is reached; transitioning Plan -> Stalled");
                    return Err(stall_plan_and_need_help(deps, plan_id, limit).await);
                }
                let secs = if took_action {
                    deps.config.poll_interval_secs
                } else {
                    deps.config.idle_interval_secs
                };
                debug!(
                    iteration = session.iteration(),
                    sleep_secs = secs,
                    took_action,
                    "director sleeping"
                );
                // `biased;` makes shutdown win deterministically when racing the
                // sleep timer. Production: a graceful shutdown should always
                // preempt a poll-interval sleep. Tests that exercise loop
                // semantics still wire shutdown via `FakeLlm::with_shutdown_after`;
                // tests asserting on a single iteration's side-effects call
                // `DirectorSession::run_once` directly and never reach this select.
                tokio::select! {
                    biased;
                    _ = deps.shutdown.wait() => {
                        info!(plan_id = %plan_id, "director shutdown notified; exiting");
                        return Ok(());
                    }
                    _ = deps.operator_notify.notified() => {
                        debug!(plan_id = %plan_id, iteration = session.iteration(), "director operator-note wakeup");
                    }
                    _ = tokio::time::sleep(Duration::from_secs(secs)) => {}
                }
            }
        }
    }
}

/// Stable `&'static str` trigger string for the `director.mode_change`
/// event so log readers can grep `trigger="no_progress"` without
/// parsing the full observation payload.
fn pattern_observation_trigger(obs: &PatternObservation) -> &'static str {
    match obs {
        PatternObservation::SameActionTripped { .. } => "same_action",
        PatternObservation::NoProgressTripped { .. } => "no_progress",
        PatternObservation::EscalationTripped { .. } => "escalation",
        PatternObservation::Recovered => "recovered",
        PatternObservation::OperatorNoteArrived => "operator_note",
    }
}

mod action;
mod active;
mod limits;
mod log;
pub mod mode;
pub mod pattern;
pub mod reconcile;
mod records;
mod seen;
mod skip;
mod spawner;
mod stage;
mod stall;
mod state;
pub use action::{DirectorAction, parse_director_actions};
use action::{action_target_id, fingerprint_for_action};
use active::plan_is_active;
use limits::Limits;
use log::{Answer, Logs};
pub use mode::{DirectorMode, next_mode};
pub use pattern::{ActionFingerprint, DirectorPatternTracker, PatternConfig, PatternObservation, compute_state_hash};
pub use reconcile::reconcile_director;
pub use records::DirectorStore;
use seen::Seen;
use skip::CallSkip;
pub use spawner::WorkSpawner;
use stall::stall_plan_and_need_help;
pub use stall::waits_for_an_answer;
pub use state::build_director_state;
use state::{bundle_status_str, state_to_keep, work_status_str};

#[cfg(test)]
mod tests;
