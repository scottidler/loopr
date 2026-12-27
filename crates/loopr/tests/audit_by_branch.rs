//! The second reviewer of the final audit in a real daemon: Codex, and what follows
//! when it cannot look. A stand-in takes the place of its program, the models are
//! scripted, and all of them run in the real sandbox. The login is invented.

#![allow(clippy::unwrap_used)]

mod common;

use std::os::unix::fs::PermissionsExt;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use domain::{Audit, PlanStatus, ReviewerJob, ReviewerOutcome};
use llm::{LlmClient, LlmError, Message, MessageContent, ToolCall, ToolSchema, Turn, Usage, asks};
use loopr::config::Config;
use serde_json::json;
use tempfile::TempDir;

use common::audited::{Target, wait_until};

const GOAL: &str = "## Goals\n- a list\n- a table\n";
const OPUS: &str = "claude-opus-4-7";
const SONNET: &str = "claude-sonnet-4-6";

/// 4,000 output tokens of Opus, and of Sonnet.
const OPUS_MICROS: u64 = 100_000;
const SONNET_MICROS: u64 = 60_000;

/// It ran a command and found nothing.
const CLEAN: &str = r#"
echo '{"type":"thread.started","thread_id":"t1"}'
echo '{"type":"item.completed","item":{"type":"command_execution","command":"ls","exit_code":0}}'
echo '{"type":"item.completed","item":{"type":"agent_message","text":"{\"findings\":[]}"}}'
echo '{"type":"turn.completed","usage":{"input_tokens":5,"cached_input_tokens":1,"output_tokens":2}}'
"#;

/// The models of loopr. Each runs one command per conversation and then reports.
#[derive(Clone, Default)]
struct Models {
    /// Who was called, once per call.
    called: Arc<Mutex<Vec<String>>>,
    /// The ones that cannot be reached.
    failing: Vec<&'static str>,
    /// The ones that never report.
    lost: Vec<&'static str>,
    is_silent: Arc<AtomicBool>,
}

impl Models {
    fn calls_of(&self, model: &str) -> usize {
        self.called.lock().unwrap().iter().filter(|m| *m == model).count()
    }
}

impl LlmClient for Models {
    async fn complete_with_tool(
        &self,
        _: &str,
        _: &str,
        _: ToolSchema,
        _: Option<&str>,
    ) -> Result<(ToolCall, Usage), LlmError> {
        panic!("only the reviewers call a model")
    }

    async fn complete_free(&self, _: &str, _: &[Message], _: Option<&str>) -> Result<(String, Usage), LlmError> {
        panic!("only the reviewers call a model")
    }

    async fn converse(
        &self,
        _: &str,
        messages: &[Message],
        _: &[ToolSchema],
        model: Option<&str>,
    ) -> Result<(Turn, Usage), LlmError> {
        let model = model.unwrap().to_string();
        self.called.lock().unwrap().push(model.clone());
        if self.is_silent.load(Ordering::SeqCst) {
            std::future::pending::<()>().await;
        }
        if self.failing.contains(&model.as_str()) {
            return Err(LlmError::Fatal {
                reason: llm::FatalReason::Auth("no key".to_string()),
            });
        }
        // One block for the whole branch, two for sentences.
        let blocks = messages[0].content.len();
        assert_eq!(blocks, if model == SONNET { 1 } else { 2 });
        assert!(matches!(messages[0].content[0], MessageContent::Text { .. }));
        let turn = if messages.len() == 1 || self.lost.contains(&model.as_str()) {
            asks([("bash", json!({ "version": "new", "command": "true" }))])
        } else {
            asks([("report", json!({ "findings": [] }))])
        };
        let usage = Usage {
            output_tokens: 4_000,
            model: Some(model),
            ..Usage::default()
        };
        Ok((turn, usage))
    }
}

/// The stand-in for Codex with its login, in a folder of its own.
struct Codex(TempDir);

impl Codex {
    fn new(stand_in: &str) -> Self {
        let codex = Self(TempDir::new().unwrap());
        codex.does(stand_in);
        let ends = chrono::Utc::now().timestamp() + 99_999;
        let token = ["{}", &json!({ "exp": ends }).to_string(), "an invented signature"];
        let token = token.map(|part| URL_SAFE_NO_PAD.encode(part)).join(".");
        let tokens =
            json!({ "id_token": token, "access_token": token, "refresh_token": "invented", "account_id": "a" });
        codex.write_login(&json!({ "auth_mode": "chatgpt", "tokens": tokens }).to_string());
        codex
    }

    fn program(&self) -> PathBuf {
        self.0.path().join("codex")
    }

    fn does(&self, stand_in: &str) {
        std::fs::write(self.program(), format!("#!/bin/bash\ncat > /dev/null\n{stand_in}")).unwrap();
        std::fs::set_permissions(self.program(), std::fs::Permissions::from_mode(0o755)).unwrap();
    }

    fn write_login(&self, login: &str) {
        std::fs::write(self.0.path().join("auth.json"), login).unwrap();
    }

    fn configure(&self, config: &mut Config) {
        config.audit.reviewers = vec![OPUS.to_string(), "codex".to_string()];
        config.audit.codex_program = self.program();
        config.audit.codex_home = Some(self.0.path().to_path_buf());
    }
}

/// Model, job and outcome of each reviewer, in their order.
fn reviewers(audit: &Audit) -> Vec<(&str, ReviewerJob, &ReviewerOutcome)> {
    let ended = audit.reviewers.iter();
    ended
        .map(|r| (r.model.as_str(), r.job, r.outcome.as_ref().unwrap()))
        .collect()
}

use ReviewerJob::{Branch, Sentences};
use ReviewerOutcome::{Failed, Finished};

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn codex_looks_before_anybody_spends_money() {
    let Some(target) = Target::new(GOAL).await else { return };
    let (codex, models) = (Codex::new(CLEAN), Models::default());
    let daemon = target.start(&models, |config| codex.configure(config)).await;
    let (_, audit) = target.ends(daemon, PlanStatus::Complete).await;
    let ended = [("codex", Branch, &Finished), (OPUS, Sentences, &Finished)];
    assert_eq!(reviewers(&audit), ended);
    assert!(audit.degraded.is_empty(), "{:?}", audit.degraded);
    for sentence in &audit.sentences {
        let looks: Vec<_> = sentence.looks.iter().map(|l| l.model.as_str()).collect();
        assert_eq!(looks, ["codex", OPUS]);
    }
    assert_eq!((models.calls_of(OPUS), models.calls_of(SONNET)), (4, 0));
    assert_eq!(audit.spent_micros(), 4 * OPUS_MICROS);
    assert_eq!(audit.reviewers[0].unpriced_tokens.unwrap().input, 5);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn sonnet_looks_when_codex_cannot_and_the_audit_is_degraded() {
    type Change = fn(&mut Config);
    let missing: Change = |config| config.audit.codex_program = PathBuf::from("no-such-codex");
    let too_slow: Change = |config| config.audit.timeout_secs = 2;
    let nothing: Change = |_| {};
    let unreadable = CLEAN.replace("findings", "defects");
    let cases = [
        (CLEAN, missing, "codex is not installed"),
        ("exit 3", nothing, "Its second try: it ended with exit 3"),
        ("sleep 60", too_slow, "it was not done after 2 seconds, its time limit"),
        (&unreadable, nothing, "Its second try: its report cannot be read"),
    ];
    for (stand_in, change, why) in cases {
        let Some(target) = Target::new(GOAL).await else { return };
        let (codex, models) = (Codex::new(stand_in), Models::default());
        let daemon = target
            .start(&models, |config| {
                codex.configure(config);
                change(config);
            })
            .await;
        let (_, audit) = target.ends(daemon, PlanStatus::Complete).await;
        let [codex_ended, sonnet_ended, opus_ended] = &reviewers(&audit)[..] else {
            panic!("{:?}", audit.reviewers)
        };
        assert!(
            matches!(codex_ended, ("codex", Branch, Failed(said)) if said.contains(why)),
            "{why}: {codex_ended:?}"
        );
        assert_eq!(*sonnet_ended, (SONNET, Branch, &Finished));
        assert_eq!(*opus_ended, (OPUS, Sentences, &Finished));
        let [line] = &audit.degraded[..] else {
            panic!("{:?}", audit.degraded)
        };
        assert!(
            line.contains(&format!("so {SONNET} did it instead")) && line.contains(why),
            "{line}"
        );
        assert_eq!((models.calls_of(OPUS), models.calls_of(SONNET)), (4, 2));
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn without_any_reviewer_the_plan_stalls_until_one_can_look() {
    let Some(target) = Target::new(GOAL).await else { return };
    let codex = Codex::new("echo 'login expired'; exit 1");
    let broken = Models {
        failing: vec![OPUS, SONNET],
        ..Models::default()
    };
    let daemon = target.start(&broken, |config| codex.configure(config)).await;
    let (plan, audit) = target.ends(daemon, PlanStatus::Stalled).await;
    assert_eq!(audit.outcome, None);
    let reason = plan.stalled_reason.unwrap();
    assert!(
        reason.contains("no reviewer finished the final audit:") && reason.contains("login expired"),
        "{reason}"
    );
    assert_eq!(reason.matches("no key").count(), 2, "{reason}");

    // The operator has repaired Codex. That it failed before does not count any more.
    codex.does(CLEAN);
    target.revive().await;
    let daemon = target.start(&broken, |config| codex.configure(config)).await;
    let (_, audit) = target.ends(daemon, PlanStatus::Complete).await;
    assert_eq!(broken.calls_of(SONNET), 1, "it was not needed again");
    let [first, second] = &audit.degraded[..] else {
        panic!("{:?}", audit.degraded)
    };
    assert!(
        first.contains(SONNET) && first.contains("so codex did it instead"),
        "{first}"
    );
    assert!(
        second.contains("covers [1], [2]: claude-opus-4-7: ") && second.contains("no key"),
        "{second}"
    );
}

/// The replacement gets its share, and a goal that nobody else reaches is covered by it.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_replacement_leaves_money_for_the_first_reviewer() {
    let Some(target) = Target::new(GOAL).await else { return };
    let codex = Codex::new("exit 3");
    let models = Models {
        lost: vec![SONNET],
        ..Models::default()
    };
    let daemon = target
        .start(&models, |config| {
            codex.configure(config);
            config.audit.max_cost_usd = 5.0;
            config.audit.replacement_cost_usd = 0.4;
        })
        .await;
    let (_, audit) = target.ends(daemon, PlanStatus::Complete).await;
    let spent = |model: &str| audit.reviewers.iter().find(|r| r.model == model).unwrap().spent_micros;
    // It is told to report when two more calls do not fit, and gets one more.
    assert_eq!(models.calls_of(SONNET) as u64 * SONNET_MICROS, spent(SONNET));
    assert!(spent(SONNET) <= 400_000 + SONNET_MICROS, "{}", spent(SONNET));
    assert_eq!(spent(OPUS), 4 * OPUS_MICROS, "it had its own share");
    assert!(audit.degraded.iter().any(|line| line.contains("its money ran out")));

    // Codex has looked at everything, and the money is enough for one goal alone.
    let Some(target) = Target::new(GOAL).await else { return };
    let (codex, models) = (Codex::new(CLEAN), Models::default());
    let daemon = target
        .start(&models, |config| {
            codex.configure(config);
            config.audit.max_cost_usd = 3.4;
        })
        .await;
    let (_, audit) = target.ends(daemon, PlanStatus::Complete).await;
    assert_eq!(models.calls_of(OPUS), 2);
    assert_eq!(
        audit.degraded,
        ["only the look at the whole branch covers [2]: the money of the audit ran out before"]
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_restart_runs_nobody_again_that_has_finished() {
    let Some(target) = Target::new(GOAL).await else { return };
    let (codex, models) = (Codex::new(CLEAN), Models::default());
    models.is_silent.store(true, Ordering::SeqCst);
    let daemon = target.start(&models, |config| codex.configure(config)).await;
    wait_until("codex is done", async || models.calls_of(OPUS) == 1).await;
    daemon.stop().await;
    models.is_silent.store(false, Ordering::SeqCst);
    codex.does("exit 3");
    let daemon = target.start(&models, |config| codex.configure(config)).await;
    let (_, audit) = target.ends(daemon, PlanStatus::Complete).await;
    assert_eq!(models.calls_of(SONNET), 0);
    assert!(audit.degraded.is_empty(), "{:?}", audit.degraded);
    assert_eq!(audit.sentences[0].looks.len(), 2, "codex looked once");
}

/// Codex failed before the restart. Another 40 minutes would show the same.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_restart_goes_on_with_the_replacement() {
    let Some(target) = Target::new(GOAL).await else { return };
    let (codex, models) = (Codex::new("exit 3"), Models::default());
    models.is_silent.store(true, Ordering::SeqCst);
    let daemon = target.start(&models, |config| codex.configure(config)).await;
    wait_until("sonnet looks", async || models.calls_of(SONNET) == 1).await;
    daemon.stop().await;
    models.is_silent.store(false, Ordering::SeqCst);
    codex.does(CLEAN);
    let daemon = target.start(&models, |config| codex.configure(config)).await;
    let (_, audit) = target.ends(daemon, PlanStatus::Complete).await;
    let [(_, _, Failed(why)), (SONNET, Branch, Finished), _] = &reviewers(&audit)[..] else {
        panic!("{:?}", audit.reviewers)
    };
    assert!(why.contains("exit 3"), "{why}");
}
