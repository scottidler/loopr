//! Agent-role configs.
//!
//! `ImplementerConfig` (Stage 7) and `ReviewerConfig` (Stage 8) live
//! side by side; `AgentsConfig` composes both. Flat knob bags, no
//! trait, no nested substructs. Keys on disk are kebab-case (see
//! `#[serde(rename_all = "kebab-case")]`) per the project naming
//! convention; Rust field names remain snake_case.

use std::time::Duration;

use llm::ModelTiers;
use serde::{Deserialize, Serialize};

use crate::conversation::ResultLimits;
use crate::director::PatternConfig;
use crate::reviewer::breaks::Limits;

/// Below this a result shows too little of an ordinary source file to work with.
const MIN_RESULT_CHARS: usize = 4_000;

/// Below this a failed attempt loses the reason that it is shown for.
const MIN_FAILURE_CHARS: usize = 4_000;

/// Below this the log of an attempt has too few lines to show a pattern.
const MIN_LOG_CHARS: usize = 4_000;

/// Below this the Director sees too little of a file to judge a request for it.
const MIN_REQUEST_CHARS: usize = 4_000;

/// Typed rejection for an invalid agent config value. Returned by the
/// `validate` methods so the caller (the daemon's config-load path) can fail
/// closed with a named cause instead of silently accepting a value that would
/// misbehave downstream (a negative/NaN cost cap saturates the `f64 -> u64`
/// cast to 0 and escalates every Work instantly).
#[derive(Debug, thiserror::Error, PartialEq)]
pub enum ConfigError {
    /// `per_work_cost_cap_usd` was present but not a non-negative finite
    /// number. Carries the offending value for the error message.
    #[error("per-work cost cap must be a non-negative finite dollar amount, got {0}")]
    InvalidCostCap(f64),
    /// A limit for tool results that hides from the agent what it just read.
    #[error("{key} must be at least {MIN_RESULT_CHARS}, got {got}")]
    ResultCharsTooSmall { key: &'static str, got: usize },
    /// A limit that hides from the Director why a Work is Blocked.
    #[error("max-failure-chars must be at least {MIN_FAILURE_CHARS}, got {0}")]
    FailureCharsTooSmall(usize),
    #[error("max-log-chars must be at least {MIN_LOG_CHARS}, got {0}")]
    LogCharsTooSmall(usize),
    /// The Director's orders offer it a log.
    #[error("max-log-opens must be at least 1")]
    ZeroLogOpens,
    /// The tool would be offered, and every request refused.
    #[error("max-file-requests must be at least 1")]
    ZeroFileRequests,
    #[error("max-request-chars must be at least {MIN_REQUEST_CHARS}, got {0}")]
    RequestCharsTooSmall(usize),
    /// A limit that would ask the reviewer for breaks and then run none.
    #[error("{key} must be at least 1; to run no break, leave check-commands empty")]
    ZeroBreakLimit { key: &'static str },
    /// The key and what is wrong with it.
    #[error("audit.{0}")]
    Audit(String),
}

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(rename_all = "kebab-case", deny_unknown_fields, default)]
pub struct ImplementerConfig {
    /// Rounds per attempt: one reply of the model and the results of its
    /// tools. After the last one, loopr proposes what is in the worktree.
    pub max_iterations: u32,

    /// Consecutive identical actions (structurally canonical hash)
    /// before the Lifeguard escalates the action-repeat path.
    pub max_repeat_action: u32,

    /// Force-propose guard: if more than this many tracked files are
    /// modified when loopr proposes, escalate instead of committing.
    pub max_force_propose_files: u32,

    /// Force-propose guard: if any single staged file exceeds this
    /// size in bytes when loopr proposes, escalate instead of committing.
    pub max_force_propose_file_size_bytes: u64,

    /// GPG-sign agent commits. Default `false` appends `--no-gpg-sign`
    /// to every agent commit (the historical behavior); `true` omits it
    /// so git applies its configured signing (vision Git Posture). The
    /// `Loopr-*` commit trailers are emitted regardless of this flag.
    pub gpg_sign: bool,

    /// Per-Work cumulative LLM cost cap in U.S. dollars (vision Budgets).
    /// `None` = unlimited. The implementer accumulates its calls' cost
    /// across iterations and escalates the Work when it exceeds this cap.
    /// NOT a YAML knob on `agents.implementer` (`#[serde(skip)]`): the
    /// canonical surface is the top-level `budgets.per-work-cost-usd`,
    /// which `loopr` overlays onto this field at daemon-context build time
    /// so the budget config stays in one place.
    #[serde(skip)]
    pub per_work_cost_cap_usd: Option<f64>,

    /// Per-role model routing (Phase 13 of
    /// `docs/design/2026-07-11-verified-swarm.md`). A tier name
    /// (`primary` / `lightweight` / `advisor`) or a literal model ID;
    /// `loopr::config::Config::resolve_model_tiers` resolves this to a
    /// concrete model ID at config-load time (fail-closed on an unknown
    /// tier name -- see `llm::ModelTiers::resolve_checked`), so the
    /// implementer loop always sees a concrete id, never a tier name.
    /// Default is the id in `ModelTiers::default().primary`, NOT the
    /// bare tier name `"primary"` -- mirrors `DirectorConfig::model`'s
    /// existing literal-default convention below, and matters here
    /// because this crate's own test harnesses build `ImplementerConfig`
    /// via `Default` directly (never through `loopr::Config::load`'s
    /// resolution pass); a literal default means the field is already a
    /// valid model id with zero resolution step, in every context.
    pub model: String,

    /// Characters of one tool result that the model sees. A longer one loses
    /// its middle. At least `MIN_RESULT_CHARS`.
    pub max_result_chars: usize,

    /// Characters of all tool results of one round together, shared over them.
    /// At least `MIN_RESULT_CHARS`.
    pub max_round_chars: usize,

    /// When a call had more input tokens than this, cached or not, the older
    /// messages are replaced by a summary before the next one.
    pub compact_at_tokens: u64,

    /// How often one Work may ask the Director for files, over all its attempts. Each
    /// call can name several files. At least 1.
    pub max_file_requests: u32,
}

impl ImplementerConfig {
    pub fn result_limits(&self) -> ResultLimits {
        ResultLimits {
            max_result_chars: self.max_result_chars,
            max_round_chars: self.max_round_chars,
        }
    }

    /// Validate the result sizes and the overlaid budget knob at config-load time. `loopr` sets
    /// `per_work_cost_cap_usd` from `budgets.per-work-cost-usd` when it builds
    /// the daemon context; a negative or NaN cap is a config error, not a
    /// per-Work runtime surprise. `None` (unlimited) and any non-negative
    /// finite value pass.
    pub fn validate(&self) -> Result<(), ConfigError> {
        if let Some(cap) = self.per_work_cost_cap_usd
            && (!cap.is_finite() || cap < 0.0)
        {
            return Err(ConfigError::InvalidCostCap(cap));
        }
        for (key, got) in [
            ("max-result-chars", self.max_result_chars),
            ("max-round-chars", self.max_round_chars),
        ] {
            if got < MIN_RESULT_CHARS {
                return Err(ConfigError::ResultCharsTooSmall { key, got });
            }
        }
        if self.max_file_requests == 0 {
            return Err(ConfigError::ZeroFileRequests);
        }
        Ok(())
    }
}

impl Default for ImplementerConfig {
    fn default() -> Self {
        Self {
            max_iterations: 100,
            max_repeat_action: 3,
            max_force_propose_files: 100,
            max_force_propose_file_size_bytes: 10 * 1024 * 1024,
            gpg_sign: false,
            per_work_cost_cap_usd: None,
            model: ModelTiers::default().primary,
            max_result_chars: 50_000,
            max_round_chars: 100_000,
            compact_at_tokens: 150_000,
            max_file_requests: 5,
        }
    }
}

/// Knob bag for the Reviewer agent. One LLM turn per invocation with
/// a bounded parse-retry sub-loop; no outer iterations, so there is
/// no `max_iterations` analog.
#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(rename_all = "kebab-case", deny_unknown_fields, default)]
pub struct ReviewerConfig {
    /// Maximum LLM re-prompts for a single `run_reviewer` invocation,
    /// shared by malformed replies and accepts without valid evidence.
    /// Strict-greater-than check: the first call is "free"; the (N+1)th
    /// failure escalates, or becomes `ChangeRequested` when any reply was
    /// such an accept. Default 3 -> up to 4 total completions.
    pub max_requeries: u32,
    /// Maximum aggregate bytes of diff content rendered into the user
    /// message. Larger diffs are truncated with an explicit marker;
    /// the prompt guides the LLM to prefer `change_requested` when
    /// the visible portion alone doesn't demonstrate the AC are met.
    pub diff_byte_cap: usize,
    /// Maximum aggregate bytes of file-content rendered for noop
    /// bundles across ALL files in `bundle.paths`. Per-file cap is
    /// `noop_files_byte_cap / paths.len().max(1)`, floor 2048.
    pub noop_files_byte_cap: usize,
    /// Executed check commands (Phase 10 of
    /// `docs/design/2026-07-11-verified-swarm.md`). Each is run in the
    /// Bundle's checkout BEFORE the LLM turn; a nonzero exit code-gates an
    /// LLM `Accept` down to `ChangeRequested`, and an environment failure
    /// (command not found, or timed out) Blocks the Work as an environment problem.
    /// Empty (the default) = checks skipped, verdict proceeds LLM-only.
    /// Opt-in per target: the universal merge gate is the Integrator's
    /// validation (Phase 12), not these.
    pub check_commands: Vec<String>,
    /// Breaks that one review runs. What is over it is `unclear`. At least 1.
    pub breaks_max: usize,
    /// How long the checks may run for all breaks of one review together.
    /// What is over it is `unclear`. At least 1.
    pub breaks_timeout_secs: u64,
    /// Per-role model routing (Phase 13 of
    /// `docs/design/2026-07-11-verified-swarm.md`). Same tier-name-or-
    /// literal shape, resolution seam, and literal-default rationale as
    /// `ImplementerConfig::model`.
    pub model: String,
}

impl ReviewerConfig {
    pub fn break_limits(&self) -> Limits {
        Limits {
            max: self.breaks_max,
            timeout: Duration::from_secs(self.breaks_timeout_secs),
        }
    }

    pub fn validate(&self) -> Result<(), ConfigError> {
        for (key, is_zero) in [
            ("breaks-max", self.breaks_max == 0),
            ("breaks-timeout-secs", self.breaks_timeout_secs == 0),
        ] {
            if is_zero {
                return Err(ConfigError::ZeroBreakLimit { key });
            }
        }
        Ok(())
    }
}

impl Default for ReviewerConfig {
    fn default() -> Self {
        Self {
            max_requeries: 3,
            diff_byte_cap: 64 * 1024,
            noop_files_byte_cap: 64 * 1024,
            check_commands: Vec::new(),
            breaks_max: 40,
            breaks_timeout_secs: 1800,
            model: ModelTiers::default().primary,
        }
    }
}

/// Knob bag for the Director agent. Director Phase 1 (long-lived per-Plan
/// supervisor running on Opus) reads `poll_interval_secs`,
/// `idle_interval_secs`, `max_restarts`, `max_requeries`,
/// `max_parse_failures`, `model`, and `token_budget`.
#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(rename_all = "kebab-case", deny_unknown_fields, default)]
pub struct DirectorConfig {
    /// Seconds between iterations when actions were taken.
    pub poll_interval_secs: u64,
    /// Seconds between iterations when no actions were taken.
    pub idle_interval_secs: u64,
    /// Max restarts on transient failure.
    pub max_restarts: u32,
    /// Maximum LLM re-prompts within the parse-retry sub-loop for a
    /// single iteration.
    /// Strict-greater-than check: the first call is "free"; the (N+1)th
    /// parse failure within one iteration triggers a `record_parse_failure`
    /// strike from the lifeguard.
    pub max_requeries: u32,
    /// Consecutive full-iteration parse failures before the lifeguard
    /// escalates. A
    /// strike fires only when every requery within an iteration also
    /// fails.
    pub max_parse_failures: u32,
    /// Anthropic model for Director calls.
    pub model: String,
    /// Token budget per LLM call (system + history + state summary).
    pub token_budget: usize,
    /// Cross-iteration cap on retries of a single Work. The Director's
    /// `Blocked -> Ready` retry path increments `Work.attempt_count`
    /// (Layer 1 in `transition_and_persist_work`); when
    /// `work.attempt_count >= max_work_attempts`, the soft cap (Layer 2)
    /// transitions the Plan to `Stalled` and exits the Director with
    /// `NeedHelp` instead of dispatching another retry. Default 3 to
    /// match the system prompt's "3 attempts" framing.
    pub max_work_attempts: u32,
    /// Characters that the Director sees of one Blocked Work: its files,
    /// criteria and Brief, and its failed attempts. The newest attempt is cut
    /// last. At least `MIN_FAILURE_CHARS`.
    pub max_failure_chars: usize,
    /// Characters of the log of one attempt that the Director opened. The middle
    /// is left out. At least `MIN_LOG_CHARS`.
    pub max_log_chars: usize,
    /// Logs that the Director may open in one pass. At least 1.
    pub max_log_opens: u32,
    /// Characters that the Director sees of the changes, and of each file, when a phase
    /// asks for files. At least `MIN_REQUEST_CHARS`.
    pub max_request_chars: usize,
    /// Grace window (seconds) gating reconcile-sweep stuck-state recovery
    /// against a record's `updated_at`. Bundles / Works whose current
    /// status is fresher than this window skip recovery; the window
    /// absorbs the spawn-chain race (sidecar map insert lands a few
    /// hundred ms after the FSM transition persists). Phase 2 of
    /// `docs/design/2026-05-09-director-phase-2.md`.
    pub reconcile_grace_secs: u64,
    /// Cross-iteration pattern tracker thresholds. Phase 4 of
    /// `docs/design/2026-05-09-director-phase-2.md`. The tracker watches
    /// for repeated actions, recurring state hashes, and sustained
    /// no-progress streaks; the consumer wires (mode FSM in Phase 5,
    /// user-prompt label in Phase 6) live in the Director loop.
    #[serde(default)]
    pub patterns: PatternConfig,
    /// Phase 10 grace counter: consecutive `NeedsOperator` iterations
    /// without an operator note before the Director transitions the
    /// Plan to `Stalled` and exits with `NeedHelp`. Default 5.
    /// `docs/design/2026-05-09-director-phase-2.md` Phase 10. Tunable
    /// via `agents.director.needs-operator-grace-iters`.
    pub needs_operator_grace_iters: u32,
    /// Absolute backstop on Director iterations per run, its internal restarts
    /// included.
    /// The pattern tracker + NeedsOperator grace are the primary brakes;
    /// this is the hard cap so a stuck Plan cannot poll the LLM forever
    /// (the comment on the old `DirectorConfig` claimed a cap existed
    /// where none did). On exhaustion the Director transitions the Plan
    /// to `Stalled` and exits with `NeedHelp`. The revival of the Plan
    /// starts a new run; the wall-clock budget is the time-based peer.
    /// Default 10_000 — generous enough for legitimately long Plans.
    pub max_iterations: u32,
    /// Absolute wall-clock backstop (seconds) on a Director run, measured
    /// from its start over all internal restarts. The time-based peer of
    /// `max_iterations` (which a `poll_interval_secs = 0` test config or
    /// a fast-idling Plan could blow through quickly). On exhaustion the
    /// Director transitions the Plan to `Stalled` and exits with
    /// `NeedHelp`. Default 86_400 (24h).
    pub max_wall_clock_secs: u64,
}

impl DirectorConfig {
    pub fn validate(&self) -> Result<(), ConfigError> {
        if self.max_failure_chars < MIN_FAILURE_CHARS {
            return Err(ConfigError::FailureCharsTooSmall(self.max_failure_chars));
        }
        if self.max_log_chars < MIN_LOG_CHARS {
            return Err(ConfigError::LogCharsTooSmall(self.max_log_chars));
        }
        if self.max_log_opens == 0 {
            return Err(ConfigError::ZeroLogOpens);
        }
        if self.max_request_chars < MIN_REQUEST_CHARS {
            return Err(ConfigError::RequestCharsTooSmall(self.max_request_chars));
        }
        Ok(())
    }

    /// The same with more iterations and time, for a Plan with `works` Works that run
    /// one after the other. The values in the config are for up to `usual` of them.
    pub fn for_a_chain(mut self, works: usize, usual: usize) -> Self {
        let times = u32::try_from(works.div_ceil(usual.max(1))).unwrap_or(u32::MAX).max(1);
        self.max_iterations = self.max_iterations.saturating_mul(times);
        self.max_wall_clock_secs = self.max_wall_clock_secs.saturating_mul(times.into());
        self
    }
}

impl Default for DirectorConfig {
    fn default() -> Self {
        Self {
            poll_interval_secs: 5,
            idle_interval_secs: 15,
            max_restarts: 3,
            max_requeries: 3,
            max_parse_failures: 3,
            model: ModelTiers::default().advisor,
            token_budget: 100_000,
            max_work_attempts: 3,
            max_failure_chars: 16_000,
            max_log_chars: 20_000,
            max_log_opens: 2,
            max_request_chars: 16_000,
            reconcile_grace_secs: 30,
            patterns: PatternConfig::default(),
            needs_operator_grace_iters: 5,
            max_iterations: 10_000,
            max_wall_clock_secs: 86_400,
        }
    }
}

/// Composes every role-level agent config. The top-level loopr
/// `Config` embeds `agents: AgentsConfig`.
#[derive(Debug, Clone, Default, Deserialize, Serialize)]
#[serde(rename_all = "kebab-case", deny_unknown_fields, default)]
pub struct AgentsConfig {
    pub implementer: ImplementerConfig,
    pub reviewer: ReviewerConfig,
    pub director: DirectorConfig,
}

#[cfg(test)]
mod tests;
