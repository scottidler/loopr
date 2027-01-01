//! The config of the final audit, and what each reviewer may spend of its money.

use std::path::PathBuf;
use std::time::Duration;

use domain::{Audit, ReviewerJob};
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

/// How many looks at the whole branch one audit with Codex can need: two of Codex, and one
/// of the replacement. Without Codex it is that last one.
const LOOKS_WITH_CODEX: u64 = 3;

/// `audit.max-amendments` when the config does not name it. The checker has passed the trial in
/// `docs/plan/2026-12-31-plan-intent-and-amendments.md`, Phase 5. A second change in one Plan is
/// a sign that the plan needs its author.
pub const DEFAULT_MAX_AMENDMENTS: u32 = 1;

/// The only model whose check of a change was ever measured, in the same trial.
pub const MEASURED_CHECKER: &str = "claude-sonnet-5-6";

/// The final audit of a Plan (`audit.*`).
#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(rename_all = "kebab-case", deny_unknown_fields, default)]
pub struct AuditConfig {
    /// `false`: every Plan goes through its audit without a look at the branch, and
    /// the record says "skipped".
    pub enabled: bool,
    /// The first one takes the plan sentence by sentence: a tier name or a model id.
    /// `codex` can follow it. Then Codex looks at the whole branch instead of
    /// `replacement`, and checks a change to the plan after it.
    pub reviewers: Vec<String>,
    /// How long one look at the whole branch may take, in seconds. Codex has two of
    /// them, and its replacement one.
    pub timeout_secs: u64,
    /// The program of Codex: a path, or a name in `PATH`. Default: `codex`.
    pub codex_program: Option<PathBuf>,
    /// The folder with the login of Codex. Default: `$CODEX_HOME`, or `~/.codex`.
    pub codex_home: Option<PathBuf>,
    /// The model that looks at the whole branch, unless Codex is switched on and does it.
    /// It also says whether the plan demands a finding when the other reviewer cannot, and
    /// checks every change to the plan. A tier name or a model id. Another one than the
    /// first reviewer.
    pub replacement: String,
    /// How many replies it has.
    pub replacement_rounds: u32,
    /// What its look may cost in one audit, in U.S. dollars. It never gets more than half
    /// of what is left for the audit.
    pub replacement_cost_usd: f64,
    /// What its answers about findings and its check of a change may cost together in one
    /// audit, in U.S. dollars. Apart from its look, which could leave nothing for them.
    pub answers_cost_usd: f64,
    /// How many changes to the plan loopr applies by itself per Plan. Any other waits for the
    /// author. `None` is a config that does not say it: see [`DEFAULT_MAX_AMENDMENTS`].
    pub max_amendments: Option<u32>,
    /// How many replies the first reviewer has for one goal, or for one group of
    /// other sentences. The last one is for its report.
    pub sentence_rounds: u32,
    /// What all audits of a Plan may cost together, in U.S. dollars, while nobody has changed
    /// the plan. See [`Self::limit_usd`].
    pub max_cost_usd: f64,
    /// What each applied change to the plan adds to that, whoever made it. The round after a
    /// change looks at everything again, and a repair can follow it.
    pub change_cost_usd: f64,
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
            reviewers: vec![ModelTiers::default().advisor],
            timeout_secs: 1200,
            codex_program: None,
            codex_home: None,
            replacement: ModelTiers::default().primary,
            replacement_rounds: 60,
            replacement_cost_usd: 2.5,
            answers_cost_usd: 1.0,
            max_amendments: None,
            sentence_rounds: 20,
            max_cost_usd: 10.0,
            change_cost_usd: 5.0,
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
        let (looks, why) = match self.has_codex() {
            true => (LOOKS_WITH_CODEX, "Codex can need two tries and then a replacement"),
            false => (1, "the look at the whole branch can take one"),
        };
        if self.time_limit_secs < self.timeout_secs.saturating_mul(looks + 1) {
            return refused(format!(
                "time-limit-secs must be at least {} times timeout-secs: {why}, and the first reviewer has to fit in \
                 too",
                looks + 1
            ));
        }
        let program = self.codex_program();
        let is_name = program.components().count() == 1;
        if !(program.is_absolute() || is_name) {
            return refused("codex-program must be a name in PATH or an absolute path".to_string());
        }
        if self.codex_home.as_ref().is_some_and(|home| !home.is_absolute()) {
            return refused("codex-home must be an absolute path".to_string());
        }
        if self.replacement_rounds < 2 {
            return refused("replacement-rounds must be at least 2: one to look and one to report".to_string());
        }
        for (key, usd) in [
            ("replacement-cost-usd", self.replacement_cost_usd),
            ("answers-cost-usd", self.answers_cost_usd),
        ] {
            if !(usd.is_finite() && usd > 0.0) {
                return refused(format!("{key} must be more than 0, got {usd}"));
            }
        }
        if self.sentence_rounds < 2 {
            return refused("sentence-rounds must be at least 2: one to look and one to report".to_string());
        }
        if self.diff_byte_cap < MIN_DIFF_BYTES {
            return refused(format!("diff-byte-cap must be at least {MIN_DIFF_BYTES}"));
        }
        let change = self.change_cost_usd;
        if !(change.is_finite() && change >= 0.0) {
            return refused(format!("change-cost-usd must be at least 0, got {change}"));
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

    /// What all audits of a Plan may cost together, in U.S. dollars, when `audit` is the last
    /// one: it has the number of changes to the plan. The one place that reads the two keys.
    pub fn limit_usd(&self, audit: &Audit) -> f64 {
        self.max_cost_usd + audit.amendments as f64 * self.change_cost_usd
    }

    /// The same for a person: the sum, and the keys that it comes from.
    pub fn limit_in_words(&self, audit: &Audit) -> String {
        let (max, change) = (self.max_cost_usd, self.change_cost_usd);
        let for_changes = match audit.amendments {
            0 => return format!("`audit.max-cost-usd`, which is ${max}"),
            1 => "the applied change".to_string(),
            number => format!("each of the {number} applied changes"),
        };
        format!(
            "${}, which is ${max} (`audit.max-cost-usd`) and ${change} for {for_changes} to the plan \
             (`audit.change-cost-usd`)",
            self.limit_usd(audit)
        )
    }

    /// What `audit` may have spent, in millionths of a dollar, when the other audits of the
    /// Plan have spent `others`. A later round may spend what the first one has left.
    pub fn allowance_micros(&self, audit: &Audit, others: u64) -> u64 {
        let leaves_a_round = audit.round == 1 && self.max_repairs > 0;
        let kept = if leaves_a_round { self.next_round_cost_usd } else { 0.0 };
        micros(self.limit_usd(audit) - kept).saturating_sub(others)
    }

    /// The same after a question about `audit` that is asked before a repair.
    pub fn allowance_with_a_question_micros(&self, audit: &Audit, others: u64) -> u64 {
        micros(self.limit_usd(audit) - self.next_round_cost_usd).saturating_sub(others)
    }

    /// Whether the audit after a repair of `audit` can be paid, when all audits have spent
    /// `spent`.
    pub fn next_round_is_paid(&self, audit: &Audit, spent: u64) -> bool {
        micros(self.limit_usd(audit)).saturating_sub(spent) >= micros(self.next_round_cost_usd)
    }

    /// What the look of `replacement` may cost, in millionths of a dollar, when the audit has
    /// `left` without it. The rest is for the first reviewer.
    pub fn replacement_micros(&self, left: u64) -> u64 {
        micros(self.replacement_cost_usd).min(left / 2)
    }

    /// What `audit` may have spent when `model` has answered a question, within `allowance`.
    /// The answers of `replacement` have a limit of their own.
    pub(super) fn allowance_of_an_answer(&self, audit: &Audit, model: &str, allowance: u64) -> u64 {
        if model != self.replacement {
            return allowance;
        }
        let answers = spent_on(audit, model, ReviewerJob::is_answer);
        allowance.min(audit.spent_micros() - answers + micros(self.answers_cost_usd))
    }

    /// Who checks a change to the plan, in this order. Every one of them has to agree.
    pub fn checkers(&self) -> Vec<&str> {
        let mut checkers = vec![self.replacement.as_str()];
        checkers.extend(self.has_codex().then_some(CODEX));
        checkers
    }

    pub fn has_codex(&self) -> bool {
        self.reviewers.iter().any(|reviewer| reviewer == CODEX)
    }

    pub fn codex_program(&self) -> PathBuf {
        self.codex_program.clone().unwrap_or_else(|| PathBuf::from(CODEX))
    }

    /// A key that only Codex reads, in a config that does not switch Codex on. Until the
    /// release with this check, Codex was on by default, so such a config had it.
    pub fn codex_key_without_codex(&self) -> Option<String> {
        let keys = [
            ("audit.codex-program", self.codex_program.is_some()),
            ("audit.codex-home", self.codex_home.is_some()),
        ];
        let (key, _) = keys.into_iter().find(|(_, is_set)| *is_set && !self.has_codex())?;
        Some(format!(
            "{key} is set, but `{CODEX}` is not in audit.reviewers, so Codex looks at nothing and {key} has no effect. \
             Codex is off by default. To switch it on, add `{CODEX}` behind the first reviewer, such as \
             `reviewers: [advisor, {CODEX}]`. Otherwise take the key out"
        ))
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
            ..CodexConfig::new(self.codex_program(), home)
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

/// What `model` has spent on `audit` in these jobs, in millionths of a dollar.
pub(super) fn spent_on(audit: &Audit, model: &str, is_counted: fn(ReviewerJob) -> bool) -> u64 {
    let entries = audit.reviewers.iter().filter(|r| r.model == model && is_counted(r.job));
    entries.map(|r| r.spent_micros).sum()
}

/// In millionths of a dollar.
fn micros(usd: f64) -> u64 {
    (usd * 1_000_000.0).round() as u64
}
