//! The final audit in a real daemon, as the default config runs it: no Codex, one look at
//! the whole branch, and the sentences of the plan one by one. What follows when the first
//! reviewer does not get through all of them. The model is scripted, and its commands run in
//! the real sandbox.

#![allow(clippy::unwrap_used)]

mod common;

use std::ops::RangeInclusive;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use domain::{AuditOutcome, PlanStatus, ProofVerdict, ReviewerJob, ReviewerOutcome, Role, SentenceKind, TargetKind};
use llm::{FatalReason, LlmClient, LlmError, Message, MessageContent, ToolCall, ToolSchema, Turn, Usage, asks};
use loopr::config::Config;
use serde_json::{Value, json};

use common::audited::{Target, wait_until};

/// What an audit says when the look at the whole branch failed.
const NO_BRANCH: &str = "claude-sonnet-5-6 did not finish its look at the whole branch: ";

/// The plan of the fourth `whitespace` run.
const WHITESPACE: &str = include_str!("../../decomposer/tests/fixtures/whitespace-goal.md");

/// 4,000 output tokens of Opus.
const CALL_MICROS: u64 = 80_000;

/// A reviewer that runs one command per conversation and then reports.
#[derive(Clone, Default)]
struct Model {
    /// The sentences of each conversation, as they were shown.
    asked: Arc<Mutex<Vec<String>>>,
    calls: Arc<Mutex<u32>>,
    findings: Vec<Value>,
    /// It never reports.
    is_lost: bool,
    /// The conversations about the whole branch. They cost nothing here.
    branch_looks: Arc<Mutex<u32>>,
    /// Nobody can look at the whole branch.
    is_half: bool,
    /// No answer from here on.
    is_silent: Arc<AtomicBool>,
}

impl Model {
    fn asked(&self) -> Vec<String> {
        self.asked.lock().unwrap().clone()
    }

    fn calls(&self) -> u32 {
        *self.calls.lock().unwrap()
    }

    fn look_at_the_branch(&self, is_first: bool, message: &str) -> Result<(Turn, Usage), LlmError> {
        assert!(message.contains("# The change\n"), "the whole branch: {message}");
        if self.is_half {
            return Err(LlmError::Fatal {
                reason: FatalReason::Auth("no key".to_string()),
            });
        }
        if is_first {
            *self.branch_looks.lock().unwrap() += 1;
        }
        let turn = match is_first || self.is_lost {
            true => asks([("bash", json!({ "version": "new", "command": "true" }))]),
            false => asks([("report", json!({ "findings": [] }))]),
        };
        Ok((turn, Usage::default()))
    }
}

impl LlmClient for Model {
    /// Whether the plan demands a finding.
    async fn complete_with_tool(
        &self,
        _: &str,
        _: &str,
        tool: ToolSchema,
        model: Option<&str>,
    ) -> Result<(ToolCall, Usage), LlmError> {
        assert_eq!((tool.name.as_str(), model), ("answer", Some("claude-sonnet-5-6")));
        let no = json!({ "finding": 1, "answer": "no", "quote": "build it", "why": "it names no file" });
        let call = ToolCall {
            tool_name: tool.name,
            input: json!({ "answers": [no] }),
        };
        Ok((call, Usage::default()))
    }

    async fn complete_free(&self, _: &str, _: &[Message], _: Option<&str>) -> Result<(String, Usage), LlmError> {
        panic!("only the reviewer calls the model")
    }

    async fn converse(
        &self,
        _: &str,
        messages: &[Message],
        _: &[ToolSchema],
        model: Option<&str>,
    ) -> Result<(Turn, Usage), LlmError> {
        if let [MessageContent::Text { text }] = &messages[0].content[..] {
            assert_eq!(model, Some("claude-sonnet-5-6"));
            return self.look_at_the_branch(messages.len() == 1, text);
        }
        assert_eq!(model, Some("claude-opus-5-6"));
        *self.calls.lock().unwrap() += 1;
        if self.is_silent.load(Ordering::SeqCst) {
            std::future::pending::<()>().await;
        }
        let [_, MessageContent::Text { text: own }] = &messages[0].content[..] else {
            panic!("the first message has two blocks: {:?}", messages[0])
        };
        let turn = if messages.len() == 1 {
            self.asked.lock().unwrap().push(own.clone());
            asks([("bash", json!({ "version": "new", "command": "git log --oneline" }))])
        } else if self.is_lost {
            asks([("bash", json!({ "version": "new", "command": "true" }))])
        } else {
            asks([("report", json!({ "findings": self.findings }))])
        };
        let usage = Usage {
            output_tokens: 4_000,
            model: Some("claude-opus-5-6".to_string()),
            ..Usage::default()
        };
        Ok((turn, usage))
    }
}

fn lines(plan: &str, range: RangeInclusive<usize>) -> Vec<&str> {
    let lines = plan.lines().skip(range.start() - 1).take(range.count());
    lines.map(|line| line.trim_start_matches("- ")).collect()
}

fn dollars(calls: u64) -> f64 {
    (calls * CALL_MICROS) as f64 / 1_000_000.0
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn each_goal_has_its_own_audit_and_the_rest_is_in_groups() {
    let Some(target) = Target::new(WHITESPACE).await else {
        return;
    };
    let model = Model::default();
    let daemon = target.start(&model, |config| config.audit.max_cost_usd = 100.0).await;
    let (_, audit) = target.ends(daemon, PlanStatus::Complete).await;

    let asked = model.asked();
    let rules = [lines(WHITESPACE, 36..=39), lines(WHITESPACE, 43..=48)].concat();
    assert_eq!(rules.len(), 10);
    for (own, rule) in asked.iter().zip(&rules) {
        assert!(own.contains(&format!("```\n{rule}\n```")), "{rule}: {own}");
        assert_eq!(own.matches("\n## [").count(), 1, "{own}");
    }
    // Ten decisions, then two criteria.
    let sizes: Vec<_> = asked[10..].iter().map(|own| own.matches("\n## [").count()).collect();
    assert_eq!(sizes, [5, 5, 2]);
    assert!(asked[10].contains("] Resolved Decisions") && asked[12].contains("] Acceptance Criteria"));

    assert_eq!(audit.outcome, Some(AuditOutcome::Reviewed));
    assert_eq!((audit.sentences.len(), audit.unseen().count()), (22, 0));
    assert!(audit.sentences.iter().all(|s| s.looks.len() == 2 && s.unseen.is_none()));
    assert!(audit.degraded.is_empty(), "a full audit: {:?}", audit.degraded);
    assert!(audit.findings.is_empty());
    // Somebody has looked at the whole branch first, and Codex was never asked.
    let finished = Some(ReviewerOutcome::Finished);
    let who: Vec<_> = audit.reviewers.iter().map(|r| (r.model.as_str(), r.job)).collect();
    assert_eq!(
        who,
        [
            ("claude-sonnet-5-6", ReviewerJob::Branch),
            ("claude-opus-5-6", ReviewerJob::Sentences)
        ]
    );
    assert!(audit.reviewers.iter().all(|r| r.outcome == finished));
    assert_eq!(*model.branch_looks.lock().unwrap(), 1);
    assert_eq!(audit.spent_micros(), 26 * CALL_MICROS);
}

/// The last goal leaves less than a reviewer begins with.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn without_money_for_the_rest_the_audit_is_degraded() {
    let Some(target) = Target::new(WHITESPACE).await else {
        return;
    };
    let model = Model::default();
    let daemon = target
        .start(&model, |config| config.audit.max_cost_usd = 3.0 + dollars(23))
        .await;
    let (_, audit) = target.ends(daemon, PlanStatus::Complete).await;
    assert_eq!(model.asked().len(), 10);
    assert_eq!(audit.reviewers[1].outcome, Some(ReviewerOutcome::OutOfMoney));
    assert_eq!(audit.unseen().count(), 0);
    let [line] = &audit.degraded[..] else {
        panic!("{:?}", audit.degraded)
    };
    assert!(line.starts_with("only the look at the whole branch covers [") && line.matches('[').count() == 12);

    // Without that look, nobody has seen them.
    let Some(target) = Target::new(WHITESPACE).await else {
        return;
    };
    let model = Model {
        is_half: true,
        ..Model::default()
    };
    let daemon = target
        .start(&model, |config| config.audit.max_cost_usd = 3.0 + dollars(23))
        .await;
    let (_, audit) = target.ends(daemon, PlanStatus::Complete).await;
    let unseen: Vec<_> = audit.unseen().collect();
    assert_eq!(unseen.len(), 12);
    assert!(unseen.iter().all(|s| s.kind != SentenceKind::Rule));
    assert_eq!(audit.degraded.len(), 13);
    assert!(audit.degraded[0].starts_with(NO_BRANCH), "{}", audit.degraded[0]);
    for (line, sentence) in audit.degraded[1..].iter().zip(unseen) {
        assert!(
            line.starts_with(&format!("nobody looked at [{}] ", sentence.number)),
            "{line}"
        );
        assert!(line.contains("the money of the audit ran out"), "{line}");
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn without_money_for_a_goal_the_plan_stalls_and_goes_on_from_there() {
    let Some(target) = Target::new(WHITESPACE).await else {
        return;
    };
    let model = Model {
        is_half: true,
        ..Model::default()
    };
    let cap = 3.0 + dollars(15);
    let daemon = target.start(&model, |config| config.audit.max_cost_usd = cap).await;
    let (plan, audit) = target.ends(daemon, PlanStatus::Stalled).await;
    assert_eq!((model.asked().len(), audit.outcome), (6, None));
    assert_eq!(audit.spent_micros(), 12 * CALL_MICROS);
    let reason = plan.stalled_reason.unwrap();
    let rules = [lines(WHITESPACE, 36..=39), lines(WHITESPACE, 43..=48)].concat();
    assert_eq!(reason.matches("\n- [").count(), 4, "{reason}");
    for rule in &rules[6..] {
        assert!(reason.contains(&rule[..60]), "{rule}: {reason}");
    }
    assert!(
        reason.contains("has cost $0.96") && reason.contains("raise `audit.max-cost-usd`"),
        "{reason}"
    );
    assert!(audit.unseen().all(|s| s.unseen.is_some()), "it names every one");

    // The same money again, and then more.
    target.revive().await;
    let daemon = target.start(&model, |config| config.audit.max_cost_usd = cap).await;
    target.ends(daemon, PlanStatus::Stalled).await;
    assert_eq!(model.asked().len(), 6, "it started from zero");
    target.revive().await;
    let daemon = target.start(&model, |config| config.audit.max_cost_usd = 100.0).await;
    let (_, audit) = target.ends(daemon, PlanStatus::Complete).await;
    assert_eq!(model.asked().len(), 13);
    assert_eq!(audit.spent_micros(), 26 * CALL_MICROS);
    assert!(audit.interruptions.is_empty());
    assert!(audit.degraded.len() == 1 && audit.degraded[0].starts_with(NO_BRANCH));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_look_that_was_cut_off_says_so_and_no_report_is_no_look() {
    let goal = "## Goals\n- a list\n- a table\n";
    let Some(target) = Target::new(goal).await else { return };
    let two_rounds = |config: &mut Config| {
        config.audit.sentence_rounds = 2;
        config.audit.replacement_rounds = 2;
    };
    let model = Model::default();
    let daemon = target.start(&model, two_rounds).await;
    let (_, audit) = target.ends(daemon, PlanStatus::Complete).await;
    for sentence in &audit.sentences {
        let own = sentence.looks.iter().find(|look| look.job == ReviewerJob::Sentences);
        assert_eq!(own.unwrap().cut_off.as_deref(), Some("it used all its 2 rounds"));
    }

    let Some(target) = Target::new(goal).await else { return };
    let lost = Model {
        is_lost: true,
        ..Model::default()
    };
    let daemon = target.start(&lost, two_rounds).await;
    let (plan, audit) = target.ends(daemon, PlanStatus::Stalled).await;
    assert_eq!((lost.asked().len(), audit.outcome), (2, None));
    let reason = plan.stalled_reason.unwrap();
    assert!(
        reason.contains("] a list (it used all its 2 rounds, and no report"),
        "{reason}"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_finding_is_recorded_with_its_proof() {
    let Some(target) = Target::new("build it").await else {
        return;
    };
    let model = Model {
        findings: vec![json!({
            "sentence": 1, "defect": "it is not there", "start_command": "true", "script": "test -e \"$1/it\" || exit 10",
        })],
        ..Model::default()
    };
    let daemon = target.start(&model, |_| {}).await;
    let (_, audit) = target.ends(daemon, PlanStatus::Complete).await;
    // A plan of one item without a goal.
    assert_eq!(audit.sentences.len(), 1);
    assert_eq!(audit.sentences[0].kind, SentenceKind::Requirement);
    assert!(model.asked()[0].contains("```\nbuild it\n```"));
    let [finding] = &audit.findings[..] else {
        panic!("{:?}", audit.findings)
    };
    let proof = finding.proof.as_ref().unwrap();
    assert_eq!(
        (proof.old.verdict(), proof.new.verdict()),
        (ProofVerdict::Broken, ProofVerdict::Broken)
    );
    assert!(!finding.blocking && !finding.opinion.as_ref().unwrap().demanded);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_restart_goes_on_with_the_sentences_that_are_left() {
    let Some(target) = Target::new("## Goals\n- a list\n- a table\n").await else {
        return;
    };
    let model = Model::default();
    let daemon = target.start(&model, |_| {}).await;
    wait_until("the first goal is done", async || {
        let audits = daemon
            .ctx
            .store
            .audits()
            .list_by_plan_id(&target.plan_id)
            .await
            .unwrap();
        let is_seen = audits.iter().flat_map(|a| &a.sentences).any(|s| s.was_audited_alone());
        // Meanwhile it can only be in the second one.
        is_seen && {
            model.is_silent.store(true, Ordering::SeqCst);
            true
        }
    })
    .await;
    daemon.stop().await;
    let before = model.asked().len();
    model.is_silent.store(false, Ordering::SeqCst);
    let daemon = target.start(&model, |_| {}).await;
    let (_, audit) = target.ends(daemon, PlanStatus::Complete).await;
    let asked = model.asked();
    assert!(asked[before..].iter().all(|own| !own.contains("a list")), "{asked:?}");
    assert!(audit.interruptions.len() <= 1 && audit.unseen().count() == 0);
    assert_eq!(*model.branch_looks.lock().unwrap(), 1, "that look had finished");
    assert!(audit.spent_micros() >= 4 * CALL_MICROS, "what was spent before is lost");
}

/// The audit asks before every call. Nobody pays for a Plan that is stalled.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_stall_by_the_operator_ends_the_calls() {
    let Some(target) = Target::new(WHITESPACE).await else {
        return;
    };
    let model = Model::default();
    let daemon = target.start(&model, |config| config.audit.max_cost_usd = 100.0).await;
    wait_until("the audit runs", async || model.calls() >= 2).await;
    let mut plan = daemon.plan(&target.plan_id).await;
    let version = plan.updated_at;
    plan.stall("not now".to_string(), Role::Director).unwrap();
    let (role, kind) = (Role::Director, TargetKind::Normal);
    daemon
        .ctx
        .store
        .plans()
        .update(plan, version, role, kind)
        .await
        .unwrap();
    wait_until("its runner has ended", async || {
        let mut tasks = daemon.ctx.director_tasks.lock().await;
        while tasks.try_join_next().is_some() {}
        tasks.is_empty()
    })
    .await;
    let calls = model.calls();
    assert!(calls < 20, "it went on to the end: {calls}");
    let (plan, audit) = target.ends(daemon, PlanStatus::Stalled).await;
    assert_eq!((plan.stalled_reason.as_deref(), audit.outcome), (Some("not now"), None));

    target.revive().await;
    let daemon = target.start(&model, |config| config.audit.max_cost_usd = 100.0).await;
    let (_, audit) = target.ends(daemon, PlanStatus::Complete).await;
    assert!(audit.interruptions.is_empty(), "a stall is no interruption");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn what_an_audit_needs_and_does_not_have_stalls_the_plan() {
    let Some(target) = Target::new("## Goals\n- a list\n").await else {
        return;
    };
    let model = Model::default();
    let daemon = target
        .start(&model, |config| config.budgets.per_run_cost_usd = Some(1.0))
        .await;
    let (plan, _) = target.ends(daemon, PlanStatus::Stalled).await;
    let reason = plan.stalled_reason.unwrap();
    assert!(reason.contains("Raise `budgets.per-run-cost-usd`"), "{reason}");

    target.revive().await;
    let daemon = target
        .start(&model, |config| {
            config.audit.build_commands = vec!["echo no compiler; exit 1".to_string()]
        })
        .await;
    let (plan, audit) = target.ends(daemon, PlanStatus::Stalled).await;
    let reason = plan.stalled_reason.unwrap();
    assert!(
        reason.contains("`audit.build-commands` says how") && reason.contains("no compiler"),
        "{reason}"
    );
    assert_eq!((model.calls(), audit.outcome), (0, None));

    target.revive().await;
    let daemon = target.start(&model, |config| config.audit.enabled = false).await;
    let (_, audit) = target.ends(daemon, PlanStatus::Complete).await;
    assert_eq!((model.calls(), audit.outcome), (0, Some(AuditOutcome::Skipped)));
}
