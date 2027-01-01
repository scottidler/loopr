//! Top-level `Config` composed from each stage crate's own config. Loaded
//! from `<target>/.loopr/config.yml` if present; otherwise falls back to
//! each sub-config's `Default`.
//!
//! Stage 6 composes only `LlmConfig`; future stages add their own keys
//! (scoped under their crate name). The top-level struct owns the
//! composition so `loopr` never re-derives stage-specific defaults.

use std::fmt;
use std::fs;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use std::time::Duration;

use agents::AgentsConfig;
use agents::auditor::{AuditConfig, CODEX, DEFAULT_MAX_AMENDMENTS, MEASURED_CHECKER};
use llm::{LlmConfig, ModelTiers};
use telemetry::digest::cost::rate_for;
use tools::ToolsConfig;
use worktree::WorktreeConfig;

use crate::error::LooprError;

/// Relative path (from target root) to the loopr config file.
const CONFIG_SUBPATH: &str = ".loopr/config.yml";

/// YAML-facing integrator knobs. Only the user-configurable fields are
/// exposed here; `IntegratorConfig::git_timeout` stays internal (not
/// user-tunable). Converted to `integrator::IntegratorConfig` in
/// `build_context`.
#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(rename_all = "kebab-case", deny_unknown_fields, default)]
pub struct IntegratorSection {
    /// Shell commands run after a successful git merge, before Tick
    /// persistence. Each string is passed to `sh -c`. First non-zero
    /// exit rolls back the merge and returns ValidationFailed.
    /// Default: `[]`. Phase 12 of `docs/design/2026-07-11-verified-swarm.md`
    /// makes an empty list a STARTUP error (not a silent skip) unless
    /// `require_validation` is explicitly opted out below.
    pub validation_commands: Vec<String>,

    /// Wall-clock cap in seconds for each individual validation command.
    /// Default: 300.
    pub validation_timeout_secs: u64,

    /// Phase C: when `true` (default), the daemon creates the per-Plan
    /// branch `loopr/plan-<id>`, integrates onto it, and the operator
    /// merges to `main`. When `false`, the daemon skips branch creation
    /// and the Integrator merges directly onto the checked-out branch
    /// (refusing on a dirty tree). loopr never merges to `main` itself.
    pub integration_branch: bool,

    /// Fail-closed gate (Phase 12): when `true` (the default), an empty
    /// `validation_commands` refuses daemon startup — see
    /// `IntegratorSection::validate`. The explicit operator escape hatch
    /// is `false`, which permits Ticks with no executed validation
    /// evidence and logs a `WARN` on every boot. Default: `true`.
    pub require_validation: bool,
}

impl Default for IntegratorSection {
    fn default() -> Self {
        Self {
            validation_commands: vec![],
            validation_timeout_secs: 300,
            integration_branch: true,
            require_validation: true,
        }
    }
}

impl IntegratorSection {
    pub fn into_integrator_config(self) -> integrator::IntegratorConfig {
        integrator::IntegratorConfig {
            validation_commands: self.validation_commands,
            validation_timeout: Duration::from_secs(self.validation_timeout_secs),
            integration_branch: self.integration_branch,
            ..integrator::IntegratorConfig::default()
        }
    }

    /// Fail-closed startup gate: `require_validation` defaults `true`, so
    /// an empty `validation_commands` is a config error naming the knob,
    /// not a silently-skipped phase — the daemon refuses to start rather
    /// than producing Ticks with no executed proof. The escape hatch is
    /// the explicit `require_validation: false`, logged loudly on every
    /// boot so an operator running that way cannot miss it.
    pub fn validate(&self) -> Result<(), LooprError> {
        if self.require_validation && self.validation_commands.is_empty() {
            return Err(LooprError::DaemonStartup(
                "integrator.require-validation is true but integrator.validation-commands is \
                 empty; the daemon refuses to start without a way to produce executed validation \
                 evidence. Configure at least one command under `integrator.validation-commands` \
                 (e.g. \"cargo test\"), or set `integrator.require-validation: false` to opt out \
                 (not recommended: Ticks will carry no executed proof)."
                    .to_string(),
            ));
        }
        if !self.require_validation {
            tracing::warn!(
                "integrator.require-validation is false: this target's Ticks are produced \
                 WITHOUT executed validation evidence. This is the explicit operator escape \
                 hatch (Phase 12, docs/design/2026-07-11-verified-swarm.md); reconsider before \
                 pointing loopr at real work."
            );
        }
        Ok(())
    }
}

/// Default startup budget, in seconds, shared by `daemon-startup-secs`
/// (how long the grandchild may take to `build_context` + bind) and the
/// client socket-wait `client-connect-secs`. Tying them means a client
/// waits at least as long as the daemon is allowed to spend on a slow
/// crash-recovery reconcile before its socket appears — the client-side
/// wait was a hard 3s, which spuriously failed connects against a daemon
/// still reconciling (Phase 5 fix).
pub const DEFAULT_STARTUP_BUDGET_SECS: u64 = 60;

/// Default cadence, in seconds, for the keepalive frames the daemon sends
/// on a long-lived `events.subscribe` stream (`loopr watch`). Phase 17 of
/// `docs/design/2026-07-11-verified-swarm.md`. Chosen well below the
/// `server-idle-secs` read-idle budget so a subscribe stream (which is
/// exempt from that budget anyway) still proves liveness frequently and a
/// dropped client socket is detected promptly (the heartbeat write fails,
/// tearing down the server-side subscription).
pub const DEFAULT_SERVER_HEARTBEAT_SECS: u64 = 5;

/// IPC transport timeouts. Bounds every place where the daemon, its
/// per-connection handlers, or a short-lived client could otherwise wait
/// forever on a peer or on disk. See
/// `docs/design/2026-05-09-ipc-timeouts.md` for the full rationale.
#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(rename_all = "kebab-case", deny_unknown_fields, default)]
pub struct TransportSection {
    /// Wall-clock cap on `IpcClient::request_impl` (initial send + response
    /// loop). Catches a daemon that accepted the connection but is now
    /// hung. Default: 10s.
    pub client_request_secs: u64,

    /// Wall-clock cap on read silence inside `handle_client`. The pinned
    /// `Sleep` driving this is reset only when `framed.next()` yields real
    /// client traffic; broadcast events do NOT reset it. Default: 15s.
    pub server_idle_secs: u64,

    /// Wall-clock cap on each `framed.send(...).await` inside
    /// `handle_client` (both response-write and event-broadcast-write
    /// paths). Bounds the SIGSTOPped-client / full-send-buffer hang.
    /// Default: 10s.
    pub server_write_secs: u64,

    /// Wall-clock cap on `build_context` (Store::open + startup::reconcile +
    /// excludes install). Beyond this, the grandchild exits with
    /// `LooprError::DaemonStartup` rather than orphaning. Default: 60s.
    pub daemon_startup_secs: u64,

    /// Ceiling on the client's socket-wait poll while a freshly-forked
    /// daemon binds its socket — `connect_or_wait_with_timeouts` and the
    /// fork parent's `wait_for_socket`. Defaults to the daemon startup
    /// budget so a client does not give up before a slow-reconcile daemon
    /// has bound its socket. Was a hard 3s (Phase 5 fix). Default: 60s.
    pub client_connect_secs: u64,

    /// Cadence, in seconds, of the keepalive frames the daemon sends on a
    /// long-lived `events.subscribe` stream (`loopr watch`). Phase 17 of
    /// `docs/design/2026-07-11-verified-swarm.md`. Default: 5s
    /// (`DEFAULT_SERVER_HEARTBEAT_SECS`).
    pub server_heartbeat_secs: u64,
}

impl Default for TransportSection {
    fn default() -> Self {
        Self {
            client_request_secs: 10,
            server_idle_secs: 15,
            server_write_secs: 10,
            daemon_startup_secs: DEFAULT_STARTUP_BUDGET_SECS,
            client_connect_secs: DEFAULT_STARTUP_BUDGET_SECS,
            server_heartbeat_secs: DEFAULT_SERVER_HEARTBEAT_SECS,
        }
    }
}

/// Default cap on concurrently-InProgress Implementer runs
/// (`budgets.max-concurrent-implementers`). Bounds the N-plans x
/// M-works LLM fan-out: every `spawn_implementer_for_work` call
/// acquires a permit from `DaemonContext`'s global `Semaphore` before
/// doing any work, so at most this many Implementer loops run at
/// once regardless of how many Works are Ready across however many
/// live Plans. Phase 15 of `docs/design/2026-07-11-verified-swarm.md`.
pub const DEFAULT_MAX_CONCURRENT_IMPLEMENTERS: usize = 4;

/// Cost budgets (vision "Budgets"). Both cost caps default to `None`
/// (unlimited) per the options-with-sane-defaults rule — a fresh target
/// runs uncapped until an operator opts into a ceiling. Enforcement is
/// soft-pause only: hitting a cap stops new agent spawns and emits a
/// `budget.exceeded` event; in-flight agents finish and are never killed.
/// `max_concurrent_implementers` is a concurrency brake, not a cost cap,
/// and always has a concrete (non-`Option`) default: an unbounded
/// implementer fan-out is never the sane default, per
/// `DEFAULT_MAX_CONCURRENT_IMPLEMENTERS`.
#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(rename_all = "kebab-case", deny_unknown_fields, default)]
pub struct BudgetsSection {
    /// Per-run (per-daemon-process) cumulative LLM cost cap in U.S.
    /// dollars. Checked at the daemon's spawn gates against the live
    /// `ProcessSnapshot` cost; on breach the daemon stops spawning new
    /// implementers and Directors. `None` = unlimited.
    pub per_run_cost_usd: Option<f64>,
    /// Per-Work cumulative LLM cost cap in U.S. dollars. The implementer
    /// accumulates its calls' cost across iterations; on breach it
    /// escalates the Work (the implementer's "stop this Work" signal).
    /// `None` = unlimited.
    pub per_work_cost_usd: Option<f64>,
    /// Global cap on concurrently-InProgress Implementer runs. See
    /// `DEFAULT_MAX_CONCURRENT_IMPLEMENTERS`.
    pub max_concurrent_implementers: usize,
}

impl Default for BudgetsSection {
    fn default() -> Self {
        Self {
            per_run_cost_usd: None,
            per_work_cost_usd: None,
            max_concurrent_implementers: DEFAULT_MAX_CONCURRENT_IMPLEMENTERS,
        }
    }
}

/// The lowest layer of `Config::load`: the tier of every role that has a model of
/// its own. Every other layer is merged over it, so a `models:` block moves each
/// role that no layer names a model for.
const ROLE_TIERS: &str = "\
llm: { model: primary }
agents:
  implementer: { model: primary }
  reviewer: { model: primary }
  director: { model: advisor }
audit:
  reviewers: [advisor]
  replacement: primary
";

/// Keys that are gone: the section, the key, and what does its work now.
const RETIRED_KEYS: [(&str, &str, &str); 2] = [
    (
        "audit",
        "max-rounds",
        "`audit.max-repairs`, which counts the repairs and not the audits",
    ),
    ("audit", "second-round-cost-usd", "`audit.next-round-cost-usd`"),
];

/// The error of the parser would say only that the key is unknown.
fn refuse_retired_keys(config: &serde_yaml::Value) -> Result<(), String> {
    let used = |section: &str, key: &str| config.get(section).is_some_and(|section| section.get(key).is_some());
    let lines = RETIRED_KEYS
        .iter()
        .filter(|(section, key, _)| used(section, key))
        .map(|(section, key, now)| format!("`{section}.{key}` is gone. Use {now}"));
    let lines: Vec<String> = lines.collect();
    if lines.is_empty() { Ok(()) } else { Err(lines.join(". ")) }
}

/// Top-level configuration composed from each stage crate's config.
#[derive(Debug, Clone, Default, Deserialize, Serialize)]
#[serde(rename_all = "kebab-case", deny_unknown_fields, default)]
pub struct Config {
    pub llm: LlmConfig,
    /// Named model tiers (`models.primary` / `lightweight` / `advisor`).
    /// Roles reference a tier by name or supply a literal model ID;
    /// `resolve_model_tiers` rewrites every role's model reference to a
    /// concrete model ID after load, so downstream consumers never see a
    /// tier name. Swapping every role's model version is a one-line edit
    /// here (vision "Role-to-model mapping").
    #[serde(default)]
    pub models: ModelTiers,
    #[serde(default, skip_serializing)]
    pub tools: ToolsConfig,
    #[serde(default)]
    pub worktree: WorktreeConfig,
    /// Per-role agent knobs: `agents.implementer.*` and
    /// `agents.reviewer.*` on disk. Stage 8 wiring capstone will
    /// thread these through the daemon so `ImplementerConfig::default()`
    /// and `ReviewerConfig::default()` call sites become
    /// `ctx.config.agents.implementer.clone()` etc.
    #[serde(default)]
    pub agents: AgentsConfig,
    /// Decomposition knobs (`decomposer.max-children`).
    #[serde(default)]
    pub decomposer: decomposer::DecomposerConfig,
    /// Integrator knobs. Validation commands and timeout are the
    /// user-facing surface; git_timeout stays internal.
    #[serde(default)]
    pub integrator: IntegratorSection,
    /// The final audit of a Plan.
    #[serde(default)]
    pub audit: AuditConfig,
    /// IPC transport timeouts. Bounds dead-daemon, zombie-connection,
    /// and stuck-startup hangs.
    #[serde(default)]
    pub transport: TransportSection,
    /// Cost budgets (per-run and per-Work). Both unlimited by default.
    #[serde(default)]
    pub budgets: BudgetsSection,
}

impl Config {
    /// Load the composed config with the layered precedence
    /// **baked-in < role tiers < XDG user < target < env** (CLI flags for config knobs
    /// remain future work — only `--log-level` and the worktree-cleanup
    /// override exist today, applied by their own callers/passes).
    ///
    /// - **baked-in:** every field's `Default`.
    /// - **role tiers:** `ROLE_TIERS`, which names the tier of every role.
    /// - **XDG user:** `$XDG_CONFIG_HOME/loopr/loopr.yml` (or
    ///   `~/.config/loopr/loopr.yml`), via the `telemetry::xdg_config_dir`
    ///   helper, NOT `dirs::config_dir()`, which ignores `$XDG_CONFIG_HOME` on macOS.
    /// - **target:** `<target>/.loopr/config.yml`.
    /// - **env:** generic `LOOPR_<SECTION>__<KEY>` overrides plus the
    ///   dedicated `LOOPR_WORKTREE_CLEANUP_POLICY`.
    ///
    /// XDG and target are deep-merged as YAML `Value`s (serde has no native
    /// deep-merge), so a key set only in the XDG layer survives a target
    /// file that omits it. Without any file or override, every role has the
    /// model of its tier and all else is its default. Parse / deserialize errors and an `llm:` block
    /// that `LlmConfig::validate` refuses surface as
    /// `LooprError::DaemonStartup`.
    pub fn load(target: &Path) -> Result<Self, LooprError> {
        let mut merged: serde_yaml::Value =
            serde_yaml::from_str(ROLE_TIERS).map_err(|e| LooprError::DaemonStartup(format!("role tiers: {e}")))?;

        // XDG user layer (lowest file layer). Best-effort: the
        // `~/.config/loopr/loopr.yml` path is shared across ALL loopr
        // versions on the machine (v3, v4, v5, ...), so this version
        // cannot demand it conform to its own schema. A file that does not
        // validate as a v5 `Config` (e.g. a leftover v3/v4 config with
        // keys like `debug` / `agents.enabled`) is WARNED about and
        // skipped rather than bricking daemon startup. Files this version
        // OWNS — the target `.loopr/config.yml`, written by `loopr init` —
        // stay strict below.
        match Self::read_user_layer() {
            Ok(Some(value)) => deep_merge(&mut merged, value),
            Ok(None) => {}
            Err(skipped) => {
                tracing::warn!(
                    path = %skipped.path.display(),
                    reason = %skipped.reason,
                    "XDG user config is not valid for this loopr version; ignoring it \
                     (it is shared across loopr versions). Remove or migrate it to silence this."
                );
            }
        }

        // Target layer (overrides XDG).
        let target_path = target.join(CONFIG_SUBPATH);
        if target_path.exists() {
            let body = fs::read_to_string(&target_path)
                .map_err(|e| LooprError::DaemonStartup(format!("read {}: {e}", target_path.display())))?;
            let value: serde_yaml::Value = serde_yaml::from_str(&body)
                .map_err(|e| LooprError::DaemonStartup(format!("parse {}: {e}", target_path.display())))?;
            deep_merge(&mut merged, value);
        }

        // Generic env layer (overrides both files): LOOPR_<SECTION>__<KEY>.
        apply_env_overrides(&mut merged);

        refuse_retired_keys(&merged).map_err(|e| LooprError::DaemonStartup(format!("config: {e}")))?;
        let mut config: Self = serde_yaml::from_value(merged)
            .map_err(|e| LooprError::DaemonStartup(format!("config deserialize: {e}")))?;

        // Dedicated worktree-cleanup env override (back-compat; also
        // expressible as `LOOPR_WORKTREE__CLEANUP_POLICY` via the generic
        // pass above).
        if let Ok(value) = std::env::var(WORKTREE_CLEANUP_ENV) {
            let parsed: worktree::AttemptCleanupPolicy = serde_yaml::from_str(value.trim())
                .map_err(|e| LooprError::DaemonStartup(format!("invalid {WORKTREE_CLEANUP_ENV}={value:?}: {e}")))?;
            config.worktree.cleanup_policy = parsed;
        }

        config.llm.validate().map_err(LooprError::DaemonStartup)?;
        config.resolve_model_tiers()?;
        Ok(config)
    }

    /// The XDG user layer. `Ok(None)` when there is no file or it is empty. A
    /// symlink whose target is gone is not "no file": the user has a config, and
    /// it does not work.
    fn read_user_layer() -> Result<Option<serde_yaml::Value>, SkippedUserConfig> {
        let Some(path) = xdg_config_file().filter(|path| path.symlink_metadata().is_ok()) else {
            return Ok(None);
        };
        Self::read_optional_layer(&path).map_err(|reason| SkippedUserConfig { path, reason })
    }

    /// Read a best-effort config layer (the shared XDG user config) and
    /// return its YAML `Value` only if it both parses AND validates as a
    /// v5 `Config` standalone (every key known, under `deny_unknown_fields`;
    /// `#[serde(default)]` fills the absent ones, so a partial file is
    /// fine). `Ok(None)` is reserved for an empty file; `Err(reason)` means
    /// the caller should warn and skip the layer. Validating standalone
    /// keeps the later merged deserialize strict (target typos still fail)
    /// while letting a foreign/legacy XDG file be ignored instead of
    /// bricking startup.
    fn read_optional_layer(path: &Path) -> Result<Option<serde_yaml::Value>, String> {
        let body = fs::read_to_string(path).map_err(|e| format!("read: {e}"))?;
        let value: serde_yaml::Value = serde_yaml::from_str(&body).map_err(|e| format!("parse: {e}"))?;
        if value.is_null() {
            return Ok(None);
        }
        refuse_retired_keys(&value).map_err(|e| format!("not valid for this version: {e}"))?;
        // Validate as a standalone Config (strict) before accepting it.
        serde_yaml::from_value::<Self>(value.clone()).map_err(|e| format!("not valid for this version: {e}"))?;
        Ok(Some(value))
    }

    /// Rewrite every role's model reference to a concrete model ID by
    /// resolving it against the `models:` tier table. A tier name
    /// (`primary` / `lightweight` / `advisor`) becomes that tier's model;
    /// a literal model ID is left unchanged. Run once after load so the
    /// `AnthropicClient`, the `ProcessSnapshot`, and the per-role agent
    /// configs all see concrete model IDs, never tier names.
    ///
    /// `llm.model` and `agents.director.model` keep the lenient
    /// `ModelTiers::resolve` (unchanged by Phase 13 of
    /// `docs/design/2026-07-11-verified-swarm.md`: the decomposer keeps
    /// `llm.model`, and the Director's routing is untouched by this
    /// phase). `agents.implementer.model` and `agents.reviewer.model`
    /// (Phase 13's per-role routing) go through the fail-closed
    /// `resolve_checked`: an unknown tier name fails config load with a
    /// typed error instead of silently becoming a literal "model" the
    /// Anthropic API would reject at call time. Both also refuse Haiku: see
    /// `reject_haiku`.
    fn resolve_model_tiers(&mut self) -> Result<(), LooprError> {
        self.llm.model = self.models.resolve(&self.llm.model);
        self.agents.director.model = self.models.resolve(&self.agents.director.model);
        self.agents.implementer.model = self
            .models
            .resolve_checked(&self.agents.implementer.model)
            .map_err(|e| LooprError::DaemonStartup(format!("agents.implementer.model: {e}")))?;
        self.agents.reviewer.model = self
            .models
            .resolve_checked(&self.agents.reviewer.model)
            .map_err(|e| LooprError::DaemonStartup(format!("agents.reviewer.model: {e}")))?;
        reject_haiku("agents.implementer.model", &self.agents.implementer.model)?;
        reject_haiku("agents.reviewer.model", &self.agents.reviewer.model)?;
        let reviewers = self.audit.reviewers.iter_mut().filter(|reviewer| **reviewer != CODEX);
        let audit = reviewers.map(|reviewer| ("audit.reviewers", reviewer));
        for (key, model) in audit.chain([("audit.replacement", &mut self.audit.replacement)]) {
            *model = self
                .models
                .resolve_checked(model)
                .map_err(|e| LooprError::DaemonStartup(format!("{key}: {e}")))?;
            reject_haiku(key, model)?;
        }
        Ok(())
    }

    /// Every role needs a model with a known price: loopr counts any other one as free, so
    /// no cost cap would hold it. `AuditConfig::validate` says it for those of the audit.
    pub fn validate_prices(&self) -> Result<(), LooprError> {
        let agents = &self.agents;
        for (key, model) in [
            ("llm.model", &self.llm.model),
            ("agents.implementer.model", &agents.implementer.model),
            ("agents.reviewer.model", &agents.reviewer.model),
            ("agents.director.model", &agents.director.model),
        ] {
            if rate_for(model).is_none() {
                return Err(LooprError::DaemonStartup(format!(
                    "{key}: the price of {model} is not known, so no cost cap could limit it"
                )));
            }
        }
        Ok(())
    }

    /// The model that checks a change to the plan may not be the Director's, which writes it.
    /// A target that has both on one model, and has never named the limit, still starts.
    /// Asked here because `AuditConfig` does not know the Director, and after the tiers are
    /// resolved.
    pub fn amendment_limit(&self) -> Result<AmendmentLimit, LooprError> {
        let (named, checker) = (self.audit.max_amendments, &self.audit.replacement);
        let changes = named.unwrap_or(DEFAULT_MAX_AMENDMENTS);
        let is_the_director = *checker == self.agents.director.model;
        if is_the_director && named.is_some_and(|limit| limit > 0) {
            return Err(LooprError::DaemonStartup(format!(
                "audit.max-amendments is {changes}, but `audit.replacement` and `agents.director.model` are both \
                 {checker}, so the model that writes a change to the plan would check it. Give one of them another \
                 model, or set audit.max-amendments: 0"
            )));
        }
        if is_the_director && named.is_none() {
            return Ok(AmendmentLimit {
                changes: 0,
                warning: Some(format!(
                    "`audit.replacement` and `agents.director.model` are both {checker}, so nobody else could check a \
                     change to the plan. audit.max-amendments is 0: every change waits for the author"
                )),
            });
        }
        let is_measured = changes == 0 || checker == MEASURED_CHECKER;
        Ok(AmendmentLimit {
            changes,
            warning: (!is_measured).then(|| {
                format!(
                    "audit.max-amendments is {changes}, and {checker} checks the changes to the plan. Only \
                     {MEASURED_CHECKER} was ever measured at that"
                )
            }),
        })
    }
}

/// How many changes to the plan loopr may apply by itself, and what the operator has to know
/// about that.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AmendmentLimit {
    pub changes: u32,
    pub warning: Option<String>,
}

/// Haiku never writes or reviews code (CLAUDE.md, working rule 4). Takes the
/// resolved model id, so a tier that points at Haiku is caught too.
fn reject_haiku(key: &str, model: &str) -> Result<(), LooprError> {
    if model.to_lowercase().contains("haiku") {
        return Err(LooprError::DaemonStartup(format!(
            "{key}: {model} may not write or review code; use Sonnet or better (tier `primary` or `advisor`)"
        )));
    }
    Ok(())
}

/// A user config file that `Config::load` leaves out, and why.
#[derive(Debug)]
pub struct SkippedUserConfig {
    pub path: PathBuf,
    pub reason: String,
}

impl fmt::Display for SkippedUserConfig {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "warning: ignoring user config {}: {}",
            self.path.display(),
            self.reason.replace('\n', " ")
        )
    }
}

/// `None` when the user config is used, empty or absent.
pub fn skipped_user_config() -> Option<SkippedUserConfig> {
    Config::read_user_layer().err()
}

/// The daemon's own output goes to `/dev/null`, so whoever starts it calls this
/// while it still has a terminal.
pub fn announce_skipped_user_config() {
    if let Some(skipped) = skipped_user_config() {
        eprintln!("{skipped}");
    }
}

/// Environment variable that overrides the worktree cleanup policy.
pub const WORKTREE_CLEANUP_ENV: &str = "LOOPR_WORKTREE_CLEANUP_POLICY";

/// Path to the XDG user config file: `<xdg-config>/loopr/loopr.yml`.
/// Uses the shared `telemetry::xdg_config_dir` helper (honors
/// `$XDG_CONFIG_HOME`, falls back to `$HOME/.config`), NOT
/// `dirs::config_dir()` which ignores `$XDG_CONFIG_HOME` on macOS.
fn xdg_config_file() -> Option<PathBuf> {
    telemetry::xdg_config_dir().map(|d| d.join("loopr").join("loopr.yml"))
}

/// Deep-merge `overlay` into `base`: mappings merge key-by-key
/// (recursively); scalars and sequences are replaced wholesale by the
/// overlay. Used to layer the target config over the XDG user config so a
/// key present only in the lower layer survives an upper layer that omits
/// it (serde_yaml has no native deep-merge).
///
/// A `Null` overlay (an empty or all-comment YAML document — e.g. the
/// `loopr init` config template, which is documentation-only until an
/// operator uncomments a knob) is a no-op, not a wholesale replace: a
/// comment-only target file must never erase a real XDG-layer config.
/// `serde_yaml::from_str("")` and an all-`#` file both parse to `Null`.
fn deep_merge(base: &mut serde_yaml::Value, overlay: serde_yaml::Value) {
    match (base, overlay) {
        (serde_yaml::Value::Mapping(b), serde_yaml::Value::Mapping(o)) => {
            for (k, ov) in o {
                match b.get_mut(&k) {
                    Some(bv) => deep_merge(bv, ov),
                    None => {
                        b.insert(k, ov);
                    }
                }
            }
        }
        (_, serde_yaml::Value::Null) => {}
        (base, overlay) => *base = overlay,
    }
}

/// Set `val` at the nested `path` inside `root`, creating intermediate
/// mappings as needed. A mapping is merged into the one that is there, so that
/// the keys it does not name stay, as with a file. Used by the generic
/// env-override pass.
fn set_at_path(root: &mut serde_yaml::Value, path: &[String], val: serde_yaml::Value) {
    let Some((head, rest)) = path.split_first() else {
        return;
    };
    if !root.is_mapping() {
        *root = serde_yaml::Value::Mapping(serde_yaml::Mapping::new());
    }
    let serde_yaml::Value::Mapping(map) = root else {
        return;
    };
    let key = serde_yaml::Value::String(head.clone());
    if rest.is_empty() {
        match map.get_mut(&key) {
            Some(there) if there.is_mapping() && val.is_mapping() => deep_merge(there, val),
            _ => {
                map.insert(key, val);
            }
        }
        return;
    }
    if !map.get(&key).map(serde_yaml::Value::is_mapping).unwrap_or(false) {
        map.insert(key.clone(), serde_yaml::Value::Mapping(serde_yaml::Mapping::new()));
    }
    if let Some(child) = map.get_mut(&key) {
        set_at_path(child, rest, val);
    }
}

/// Apply generic `LOOPR_<SECTION>__<KEY>` environment overrides onto the
/// merged config `Value`. The double-underscore `__` separates nesting
/// levels; within each segment a single `_` becomes `-` (kebab) and the
/// segment is lowercased, matching the config's serde key naming. Examples:
/// `LOOPR_LLM__MODEL` -> `llm.model`,
/// `LOOPR_BUDGETS__PER_RUN_COST_USD` -> `budgets.per-run-cost-usd`,
/// `LOOPR_TRANSPORT__CLIENT_REQUEST_SECS` -> `transport.client-request-secs`.
///
/// The `__` marker is required: `LOOPR_*` vars without it (e.g.
/// `LOOPR_TARGET`, `LOOPR_WORKTREE_CLEANUP_POLICY`, `LOOPR_LOG`) are NOT
/// config-field overrides and are skipped. Values are parsed as YAML
/// scalars (so `30` is an int, `true` a bool), falling back to a string.
/// An override naming an unknown field surfaces later as a `deny_unknown_
/// fields` deserialize error — a loud signal for a typo, not a silent drop.
fn apply_env_overrides(value: &mut serde_yaml::Value) {
    for (k, v) in std::env::vars() {
        let Some(rest) = k.strip_prefix("LOOPR_") else {
            continue;
        };
        if !rest.contains("__") {
            continue;
        }
        let path: Vec<String> = rest
            .split("__")
            .map(|seg| seg.to_ascii_lowercase().replace('_', "-"))
            .collect();
        if path.iter().any(String::is_empty) {
            continue;
        }
        let parsed: serde_yaml::Value =
            serde_yaml::from_str(&v).unwrap_or_else(|_| serde_yaml::Value::String(v.clone()));
        set_at_path(value, &path, parsed);
    }
}

/// Resolve the API key for the configured LLM. Env-only in Stage 6:
/// reads the env var named by `config.llm.api_key_env`. When the env
/// var is unset, returns a placeholder string that makes
/// `AnthropicClient::new` succeed but any actual LLM call will fail
/// with 401. The daemon still starts; `plan.create` records the
/// `Plan`, and the decomposer's retry-and-bail path logs the
/// failure without tearing down the process. This is the Stage 6
/// "graceful degradation" compromise — real users set the env var
/// and get real decomposition; CI without a key keeps booting.
pub const PLACEHOLDER_API_KEY: &str = "unset-placeholder";

pub fn resolve_api_key(llm: &LlmConfig) -> String {
    std::env::var(&llm.api_key_env).unwrap_or_else(|_| PLACEHOLDER_API_KEY.to_string())
}

#[cfg(test)]
mod tests;
