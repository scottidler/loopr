//! The config of the final audit, and what each reviewer may spend of its money.

use std::path::PathBuf;
use std::time::Duration;

use llm::ModelTiers;
use serde::{Deserialize, Serialize};
use telemetry::digest::cost::rate_for;

use super::codex::{CODEX, CodexConfig, codex_is_ready, default_home};

/// How long after its start the final audit of a Plan is expected to begin at the latest.
const LONGEST_PLAN: Duration = Duration::from_secs(24 * 60 * 60);
use crate::config::ConfigError;
use crate::proof::ProofConfig;

/// Below this the list of the changed files does not fit either.
const MIN_DIFF_BYTES: usize = 1000;

/// How many looks at the whole branch one audit can need: two of Codex, and one of its
/// replacement.
const BRANCH_LOOKS: u64 = 3;

/// The final audit of a Plan (`audit.*`).
#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(rename_all = "kebab-case", deny_unknown_fields, default)]
pub struct AuditConfig {
    /// `false`: every Plan goes through its audit without a look at the branch, and
    /// the record says "skipped".
    pub enabled: bool,
    /// The first one takes the plan sentence by sentence: a tier name or a model id.
    /// The second one looks at the whole branch, and only `codex` can do that. Without
    /// it every audit is degraded.
    pub reviewers: Vec<String>,
    /// How long one look at the whole branch may take, in seconds. Codex has two of
    /// them, and its replacement one.
    pub timeout_secs: u64,
    /// The program of Codex: a path, or a name in `PATH`.
    pub codex_program: PathBuf,
    /// The folder with the login of Codex. Default: `$CODEX_HOME`, or `~/.codex`.
    pub codex_home: Option<PathBuf>,
    /// The model that looks at the whole branch when Codex cannot, and that says whether
    /// the plan demands a finding when the other reviewer cannot: a tier name or a
    /// model id. Another one than the first reviewer.
    pub replacement: String,
    /// How many replies it has.
    pub replacement_rounds: u32,
    /// What it may cost in one audit, in U.S. dollars, with its answers about findings.
    /// Its look never gets more than half of what is left for the audit.
    pub replacement_cost_usd: f64,
    /// How many replies the first reviewer has for one goal, or for one group of
    /// other sentences. The last one is for its report.
    pub sentence_rounds: u32,
    /// What all audits of a Plan may cost together, in U.S. dollars.
    pub max_cost_usd: f64,
    /// How much of that has to be there for the audit after a repair, its questions about
    /// findings included. The first audit leaves it, and so does a question to the
    /// Director. With less, no repair is ordered.
    pub next_round_cost_usd: f64,
    /// A diff of the branch with more bytes is replaced by the list of its files.
    pub diff_byte_cap: usize,
    /// How many repairs loopr orders for one Plan, merged or given up. The first one needs
    /// no question, and the Director orders the others. A blocking finding that is open
    /// after the last one stalls the Plan.
    pub max_repairs: u32,
    /// How long one audit may take, in seconds. One that takes longer is ended
    /// and begins again, as after a restart of the daemon.
    pub time_limit_secs: u64,
    /// How to build a checkout of the target for the proofs of the findings. Each
    /// string is a bash command. Default `[]`: `Cargo.toml` and `uv.lock` say it.
    pub build_commands: Vec<String>,
    /// How long one of them may take, in seconds.
    pub build_timeout_secs: u64,
    /// How long one run of a proof may take, in seconds.
    pub proof_timeout_secs: u64,
}

impl Default for AuditConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            reviewers: vec![ModelTiers::default().advisor, CODEX.to_string()],
            timeout_secs: 1200,
            codex_program: PathBuf::from(CODEX),
            codex_home: None,
            replacement: ModelTiers::default().primary,
            replacement_rounds: 60,
            replacement_cost_usd: 2.5,
            sentence_rounds: 20,
            max_cost_usd: 10.0,
            next_round_cost_usd: 3.0,
            diff_byte_cap: 100_000,
            max_repairs: 3,
            time_limit_secs: 7200,
            build_commands: Vec::new(),
            build_timeout_secs: 1800,
            proof_timeout_secs: 90,
        }
    }
}

impl AuditConfig {
    /// With one of them at 0, no audit could end well. With an empty command, a
    /// target that needs a build would pass for one that has none.
    pub fn validate(&self) -> Result<(), ConfigError> {
        for (key, is_zero) in [
            ("time-limit-secs", self.time_limit_secs == 0),
            ("build-timeout-secs", self.build_timeout_secs == 0),
            ("proof-timeout-secs", self.proof_timeout_secs == 0),
            ("timeout-secs", self.timeout_secs == 0),
        ] {
            if is_zero {
                return Err(ConfigError::Audit(format!("{key} must be at least 1")));
            }
        }
        if self.build_commands.iter().any(|command| command.trim().is_empty()) {
            return Err(ConfigError::Audit("build-commands has an empty command".to_string()));
        }
        let refused = |text: String| Err(ConfigError::Audit(text));
        match &self.reviewers[..] {
            [first] if first != CODEX => {}
            [first, second] if first != CODEX && second == CODEX => {}
            _ => {
                return refused(format!(
                    "reviewers: the first one is a model that takes the plan sentence by sentence, and the second one \
                     is `{CODEX}` or missing. To run no audit, set audit.enabled: false"
                ));
            }
        }
        for (key, model) in [("reviewers", &self.reviewers[0]), ("replacement", &self.replacement)] {
            if rate_for(model).is_none() {
                return refused(format!(
                    "{key}: the price of {model} is not known, so audit.max-cost-usd could not limit it"
                ));
            }
        }
        if self.replacement == self.reviewers[0] {
            return refused(format!(
                "replacement: it has to be another model than the first reviewer, {}. It says whether the plan demands \
                 what that one has found",
                self.reviewers[0]
            ));
        }
        if self.has_codex() && self.time_limit_secs < self.timeout_secs.saturating_mul(BRANCH_LOOKS + 1) {
            return refused(format!(
                "time-limit-secs must be at least {} times timeout-secs: Codex can need two tries and then a \
                 replacement, and the first reviewer has to fit in too",
                BRANCH_LOOKS + 1
            ));
        }
        let is_name = self.codex_program.components().count() == 1;
        if !(self.codex_program.is_absolute() || is_name) {
            return refused("codex-program must be a name in PATH or an absolute path".to_string());
        }
        if self.codex_home.as_ref().is_some_and(|home| !home.is_absolute()) {
            return refused("codex-home must be an absolute path".to_string());
        }
        if self.replacement_rounds < 2 {
            return refused("replacement-rounds must be at least 2: one to look and one to report".to_string());
        }
        let replacement = self.replacement_cost_usd;
        if !(replacement.is_finite() && replacement > 0.0) {
            return refused(format!("replacement-cost-usd must be more than 0, got {replacement}"));
        }
        if self.sentence_rounds < 2 {
            return refused("sentence-rounds must be at least 2: one to look and one to report".to_string());
        }
        if self.diff_byte_cap < MIN_DIFF_BYTES {
            return refused(format!("diff-byte-cap must be at least {MIN_DIFF_BYTES}"));
        }
        let (all, next) = (self.max_cost_usd, self.next_round_cost_usd);
        if !(all.is_finite() && all > 0.0) {
            return refused(format!("max-cost-usd must be more than 0, got {all}"));
        }
        if !(0.0..all).contains(&next) {
            return refused(format!(
                "next-round-cost-usd must be from 0 to less than max-cost-usd ({all}), got {next}"
            ));
        }
        Ok(())
    }

    /// The Director can be asked about a failed repair, so its `model` needs a price.
    pub fn validate_director(&self, model: &str) -> Result<(), ConfigError> {
        if self.enabled && self.max_repairs > 0 && rate_for(model).is_none() {
            return Err(ConfigError::Audit(format!(
                "max-cost-usd could not limit the Director, which is asked about a failed repair: the price of its \
                 model {model} (agents.director.model) is not known"
            )));
        }
        Ok(())
    }

    /// What the audit of `round` may have spent, in millionths of a dollar, when the
    /// other audits of the Plan have spent `others`. A later one may spend what the first
    /// one has left.
    pub fn allowance_micros(&self, round: u32, others: u64) -> u64 {
        let kept = if round == 1 && self.max_repairs > 0 { self.next_round_cost_usd } else { 0.0 };
        micros(self.max_cost_usd - kept).saturating_sub(others)
    }

    /// The same after a question to the Director about an audit.
    pub fn allowance_with_a_question_micros(&self, others: u64) -> u64 {
        micros(self.max_cost_usd - self.next_round_cost_usd).saturating_sub(others)
    }

    /// Whether the audit after a repair can be paid, when all audits have spent `spent`.
    pub fn next_round_is_paid(&self, spent: u64) -> bool {
        micros(self.max_cost_usd).saturating_sub(spent) >= micros(self.next_round_cost_usd)
    }

    /// What the replacement of Codex may spend in one audit in all, in millionths of a
    /// dollar.
    pub fn replacement_cap_micros(&self) -> u64 {
        micros(self.replacement_cost_usd)
    }

    /// The same up to the end of its look, when the audit has `left` without it. The rest
    /// is for the first reviewer.
    pub fn replacement_micros(&self, left: u64) -> u64 {
        self.replacement_cap_micros().min(left / 2)
    }

    pub fn has_codex(&self) -> bool {
        self.reviewers.iter().any(|reviewer| reviewer == CODEX)
    }

    /// Why the audit of a Plan that begins now could lose Codex, which cannot renew its
    /// login in its jail. A person can still do something about it.
    pub fn codex_fault_ahead(&self) -> Option<String> {
        if !self.enabled || !self.has_codex() {
            return None;
        }
        let why = codex_is_ready(&self.codex_config(), LONGEST_PLAN).err()?;
        Some(format!(
            "the final audit of this Plan can lose its reviewer codex: {why}"
        ))
    }

    pub fn codex_config(&self) -> CodexConfig {
        // Without a home folder there is no login, and Codex says so.
        let home = self.codex_home.clone().or_else(default_home).unwrap_or_default();
        CodexConfig {
            timeout: Duration::from_secs(self.timeout_secs),
            diff_byte_cap: self.diff_byte_cap,
            ..CodexConfig::new(self.codex_program.clone(), home)
        }
    }

    pub fn proof_config(&self) -> ProofConfig {
        ProofConfig {
            build_commands: self.build_commands.clone(),
            build_timeout: Duration::from_secs(self.build_timeout_secs),
            run_timeout: Duration::from_secs(self.proof_timeout_secs),
            ..ProofConfig::default()
        }
    }
}

/// In millionths of a dollar.
fn micros(usd: f64) -> u64 {
    (usd * 1_000_000.0).round() as u64
}
