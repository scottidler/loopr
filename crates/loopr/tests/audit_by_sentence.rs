//! The first reviewer of the final audit in a real daemon: which sentences of a plan
//! it looks at, and what follows when it does not get through all of them. The model
//! is scripted, and its commands run in the real sandbox.

#![allow(clippy::unwrap_used)]

mod common;

use std::ops::RangeInclusive;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use domain::{
    Audit, AuditOutcome, Plan, PlanId, PlanStatus, ProofVerdict, ReviewerOutcome, Role, SentenceKind, TargetKind, Work,
    WorkStatus,
};
use llm::{LlmClient, LlmError, Message, MessageContent, ToolCall, ToolSchema, Turn, Usage, asks};
use loopr::config::Config;
use loopr::daemon::{DaemonContext, DaemonHandle, build_context, serve_core};
use serde_json::{Value, json};
use store::Store;
use telemetry::digest::process::ProcessSnapshot;
use telemetry::{ProcessId, SessionId};
use tempfile::TempDir;
use tokio::task::JoinHandle;
use tools::SandboxMode;

use common::{init_git_repo, test_trace};

/// The plan of the fourth `whitespace` run.
const WHITESPACE: &str = include_str!("../../decomposer/tests/fixtures/whitespace-goal.md");
const LONG_ENOUGH: Duration = Duration::from_secs(30);

/// 4,000 output tokens of Opus.
const CALL_MICROS: u64 = 100_000;

/// A reviewer that runs one command per conversation and then reports.
#[derive(Clone, Default)]
struct Model {
    /// The sentences of each conversation, as they were shown.
    asked: Arc<Mutex<Vec<String>>>,
    calls: Arc<Mutex<u32>>,
    findings: Vec<Value>,
    /// It never reports.
    is_lost: bool,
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
}

impl LlmClient for Model {
    async fn complete_with_tool(
        &self,
        _: &str,
        _: &str,
        _: ToolSchema,
        _: Option<&str>,
    ) -> Result<(ToolCall, Usage), LlmError> {
        panic!("only the reviewer calls the model")
    }

    async fn complete_free(&self, _: &str, _: &[Message], _: Option<&str>) -> Result<(String, Usage), LlmError> {
        panic!("only the reviewer calls the model")
    }

    async fn converse(
        &self,
        _: &str,
        messages: &[Message],
        _: &[ToolSchema],
        _: Option<&str>,
    ) -> Result<(Turn, Usage), LlmError> {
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
            model: Some("claude-opus-4-7".to_string()),
            ..Usage::default()
        };
        Ok((turn, usage))
    }
}

/// A target whose Plan waits for its audit.
struct Target {
    dir: TempDir,
    plan_id: PlanId,
}

struct Daemon {
    ctx: Arc<DaemonContext<Model>>,
    handle: DaemonHandle,
    served: JoinHandle<()>,
}

impl Target {
    /// `None` on a host that cannot make a sandbox.
    async fn new(goal: &str) -> Option<Self> {
        if !tools::detect_bwrap_functional() {
            eprintln!("skipped: bwrap is not functional on this host");
            return None;
        }
        let dir = TempDir::new().unwrap();
        init_git_repo(dir.path());
        let head = std::fs::read_to_string(dir.path().join(".git/refs/heads/main")).unwrap();
        let mut plan = Plan::new(goal.to_string());
        plan.branch = Some("main".to_string());
        plan.base_commit = Some(head.trim().to_string());
        plan.status = PlanStatus::Auditing;
        let mut work = Work::new(plan.id.clone(), "Build it".to_string());
        work.status = WorkStatus::Done;
        let plan_id = plan.id.clone();
        let store = Store::open(dir.path()).await.unwrap();
        store.works().create(work).await.unwrap();
        store.plans().create(plan).await.unwrap();
        store.close().await.unwrap();
        Some(Self { dir, plan_id })
    }

    async fn start(&self, model: &Model, customize: impl FnOnce(&mut Config)) -> Daemon {
        let path = self.dir.path().to_path_buf();
        let mut config = Config::default();
        config.tools.sandbox = SandboxMode::Off;
        config.integrator.require_validation = false;
        customize(&mut config);
        config.audit.validate().unwrap();
        let mut snapshot = ProcessSnapshot::new("test-stub-model");
        snapshot.llm_cost_micros = 1_000_000;
        let ctx = build_context(
            path.clone(),
            SessionId::parse("20260422-000000").unwrap(),
            "-test-audit".to_string(),
            ProcessId::parse("pc-audit1").unwrap(),
            0,
            model.clone(),
            config,
            false,
            Arc::new(Mutex::new(snapshot)),
            test_trace(&path),
        )
        .await
        .unwrap();
        let handle = DaemonHandle::from_context(&ctx);
        let serving = Arc::clone(&ctx);
        let served = tokio::spawn(async move { drop(serve_core(serving).await.unwrap()) });
        Daemon { ctx, handle, served }
    }

    /// The Plan and its only audit, once the Plan is `status`. Its daemon is gone then.
    async fn ends(&self, daemon: Daemon, status: PlanStatus) -> (Plan, Audit) {
        wait_until(&format!("the Plan is {status}"), async || {
            daemon.plan(&self.plan_id).await.status == status
        })
        .await;
        let plan = daemon.plan(&self.plan_id).await;
        let mut audits = daemon.ctx.store.audits().list_by_plan_id(&self.plan_id).await.unwrap();
        assert_eq!(audits.len(), 1);
        daemon.stop().await;
        (plan, audits.pop().unwrap())
    }

    /// `loopr plan override --to active`, with the daemon that starts next.
    async fn revive(&self) {
        let store = Store::open(self.dir.path()).await.unwrap();
        let mut plan = store.plans().get(&self.plan_id).await.unwrap();
        let version = plan.updated_at;
        plan.override_status(PlanStatus::Active, Role::Director).unwrap();
        let (role, kind) = (Role::Director, TargetKind::Override);
        store.plans().update(plan, version, role, kind).await.unwrap();
        store.close().await.unwrap();
    }
}

impl Daemon {
    async fn plan(&self, id: &PlanId) -> Plan {
        self.ctx.store.plans().get(id).await.unwrap()
    }

    async fn stop(self) {
        drop(self.ctx);
        self.handle.shutdown();
        let ended = tokio::time::timeout(LONG_ENOUGH, self.served).await;
        ended.expect("the daemon ends").unwrap();
    }
}

async fn wait_until(what: &str, done: impl AsyncFn() -> bool) {
    let start = Instant::now();
    while !done().await {
        assert!(start.elapsed() < LONG_ENOUGH, "timed out waiting until {what}");
        tokio::time::sleep(Duration::from_millis(5)).await;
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
    assert!(audit.sentences.iter().all(|s| s.looks.len() == 1 && s.unseen.is_none()));
    assert!(audit.degraded.is_empty() && audit.findings.is_empty());
    assert_eq!(audit.reviewers[0].outcome, Some(ReviewerOutcome::Finished));
    assert_eq!(audit.spent_micros(), 26 * CALL_MICROS);
}

/// The last goal leaves two calls, and a reviewer does not begin with that.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn without_money_for_the_rest_the_audit_is_degraded() {
    let Some(target) = Target::new(WHITESPACE).await else {
        return;
    };
    let model = Model::default();
    let daemon = target
        .start(&model, |config| config.audit.max_cost_usd = 3.0 + dollars(22))
        .await;
    let (_, audit) = target.ends(daemon, PlanStatus::Complete).await;
    assert_eq!(model.asked().len(), 10);
    assert_eq!(audit.reviewers[0].outcome, Some(ReviewerOutcome::OutOfMoney));
    let unseen: Vec<_> = audit.unseen().collect();
    assert_eq!(unseen.len(), 12);
    assert!(unseen.iter().all(|s| s.kind != SentenceKind::Rule));
    assert_eq!(audit.degraded.len(), 12);
    for (line, sentence) in audit.degraded.iter().zip(unseen) {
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
    let model = Model::default();
    let cap = 3.0 + dollars(14);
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
        reason.contains("has cost $1.20") && reason.contains("raise `audit.max-cost-usd`"),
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
    assert!(audit.interruptions.is_empty() && audit.degraded.is_empty());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_look_that_was_cut_off_says_so_and_no_report_is_no_look() {
    let goal = "## Goals\n- a list\n- a table\n";
    let Some(target) = Target::new(goal).await else { return };
    let two_rounds = |config: &mut Config| config.audit.sentence_rounds = 2;
    let model = Model::default();
    let daemon = target.start(&model, two_rounds).await;
    let (_, audit) = target.ends(daemon, PlanStatus::Complete).await;
    for sentence in &audit.sentences {
        assert_eq!(sentence.looks[0].cut_off.as_deref(), Some("it used all its 2 rounds"));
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
        let is_seen = audits.iter().flat_map(|a| &a.sentences).any(|s| !s.looks.is_empty());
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
