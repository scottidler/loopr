//! A Plan from a planning doc, in a real daemon: one Work per phase, in the order of the
//! doc, also after a restart. The model is scripted. The merges are real.

#![allow(clippy::unwrap_used)]

mod common;

use std::fmt::Write;
use std::str::FromStr;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use domain::{AcceptanceCriteria, BackgroundItem, FailureCause, PathUse, Plan, PlanId, PlanStatus, Work, WorkStatus};
use ipc::{DaemonResponse, MethodName, PlanCreateDocResult, PlanOverrideResult, RecordResult};
use llm::{CallContext, LlmClient, LlmError, Message, MessageContent, ToolCall, ToolSchema, Turn, Usage, asks};
use loopr::config::Config;
use loopr::daemon::DaemonHandle;
use serde_json::{Value, json};
use tempfile::TempDir;

use common::audited::{Daemon, Target, wait_until};
use common::command::{Sentinel, ask, loopr};
use common::init_git_repo;

const REPO: &str = "acme/shop";

fn heading(phase: usize) -> String {
    // The same number twice: the heading is the key.
    let number = if phase == 3 { 2 } else { phase };
    format!("Phase {number}: Build part {phase}")
}

fn file(phase: usize) -> String {
    format!("part-{phase}.txt")
}

fn criterion(phase: usize) -> String {
    format!("`grep -c  built part-{phase}.txt` prints \"1\"")
}

/// A planning doc with `phases` phases, two goals and a criterion that no phase can meet.
fn doc(phases: usize) -> String {
    let mut text = "# Planning Doc: A shop\n\n## Goals\n\n- Every part is there\n- The first part is the oldest\n\n\
                    ## Implementation Plan\n\n"
        .to_string();
    for phase in 1..=phases {
        let _ = write!(
            text,
            "### {}\n**Model:** opus\n- Write `parts/{}`\n- **Success criteria:**\n  - {}\n\n",
            heading(phase),
            file(phase),
            criterion(phase)
        );
    }
    text.push_str("## Acceptance Criteria\n\n- [ ] Two shops use it\n");
    text
}

/// Which item of the doc has this text.
fn item(doc: &str, text: &str) -> usize {
    let items = decomposer::plan_items(doc);
    items.iter().find(|item| item.text.contains(text)).unwrap().number
}

/// A good reply for [`doc`].
fn filled(doc: &str, phases: usize) -> Value {
    let (all, first) = (item(doc, "Every part"), item(doc, "the oldest"));
    let entries = (1..=phases).map(|phase| {
        let part = format!("part {phase} is there");
        let mut owned = vec![json!({ "items": [all.to_string()], "part": part })];
        if phase == 1 {
            owned.push(json!({ "items": [first.to_string()] }));
        }
        json!({
            "phase": heading(phase),
            "brief": format!("Write part {phase}."),
            "paths": [
                { "path": format!("parts/{}", file(phase)), "use": "change" },
                { "path": "README.md", "use": "read" },
            ],
            "plan_requirements": owned,
        })
    });
    let other = item(doc, "Two shops");
    json!({
        "phases": entries.collect::<Vec<_>>(),
        "background": [{ "items": [other.to_string()], "reason": "it needs a second shop" }],
    })
}

/// Fills the phases with `reply`, builds each of them, and accepts and audits everything.
#[derive(Clone, Default)]
struct Models {
    /// The doc of `reply`.
    text: String,
    reply: Value,
    /// The calls for the phases, with what they were shown.
    filled: Arc<Mutex<Vec<String>>>,
    /// The first message of each attempt.
    built: Arc<Mutex<Vec<String>>>,
    /// The first message of each look of the auditor.
    audited: Arc<Mutex<Vec<String>>>,
    /// While it is set, an attempt gets no reply.
    paused: Arc<AtomicBool>,
    /// The calls about the owners of the goals, with the plan of each in the trace.
    owned: Arc<Mutex<Vec<Option<String>>>>,
    /// While it is set, they get no reply.
    undecided: Arc<AtomicBool>,
    /// They get a reply that nobody can read.
    is_mute: bool,
    /// The first reply about the phases, when it is another one. While `undecided` is set, the
    /// repair of it gets no reply.
    slip: Option<Value>,
}

impl Models {
    fn new(text: &str, reply: Value) -> Self {
        Self {
            text: text.to_string(),
            reply,
            ..Default::default()
        }
    }

    /// The owners that `reply` names, each with the first task of its phase as the proof.
    fn owners(&self, user: &str) -> Value {
        let goals = user.split("## Goals and non-goals to decide\n").nth(1).unwrap();
        let goals = goals.split("\n## ").next().unwrap().lines();
        let goals = goals.filter_map(|line| Some(line.strip_prefix("- [")?.split_once(']')?.0));
        let first_task = |heading: &str| {
            let phase = &self.text.split(heading).nth(1).unwrap();
            let task = phase.lines().find_map(|line| line.strip_prefix("- ")).unwrap();
            item(&self.text, task).to_string()
        };
        let goals = goals.map(|goal| {
            let phases = self.reply["phases"].as_array().unwrap().iter();
            let owners = phases.filter_map(|phase| {
                let mut owned = phase["plan_requirements"].as_array()?.iter();
                let entry = owned.find(|entry| entry["items"].as_array().unwrap().contains(&json!(goal)))?;
                let heading = phase["phase"].as_str()?;
                Some(json!({ "phase": heading, "items": [first_task(heading)], "part": entry["part"] }))
            });
            let owners: Vec<Value> = owners.collect();
            json!({ "goal": goal, "needs": ["a line"], "owners": owners, "reason": "nothing else is there" })
        });
        json!({ "goals": goals.collect::<Vec<_>>() })
    }

    fn fill_calls(&self) -> usize {
        self.filled.lock().unwrap().len()
    }

    /// The headings of the phases that were begun, in that order.
    fn order(&self, phases: usize) -> Vec<usize> {
        let built = self.built.lock().unwrap();
        let phase_of = |shown: &String| {
            (1..=phases)
                .find(|phase| shown.contains(&format!("# Work: {}\n", heading(*phase))))
                .unwrap()
        };
        built.iter().map(phase_of).collect()
    }
}

fn texts(message: &Message) -> String {
    let texts = message.content.iter().filter_map(|block| match block {
        MessageContent::Text { text } => Some(text.as_str()),
        _ => None,
    });
    texts.collect::<Vec<_>>().join("\n")
}

fn direct(state: &str) -> Value {
    let reviewed = state
        .lines()
        .find(|l| l.starts_with("- **") && l.contains(": Reviewed"));
    match reviewed {
        Some(line) => {
            let id = line["- **".len()..].split("**").next().unwrap();
            json!({ "action": "accept_bundle", "bundle_id": id })
        }
        None => json!({ "action": "done", "summary": "waiting" }),
    }
}

impl LlmClient for Models {
    async fn complete_with_tool(
        &self,
        _: &str,
        user: &str,
        tool: ToolSchema,
        _: Option<&str>,
    ) -> Result<(ToolCall, Usage), LlmError> {
        let input = if tool.name == "submit_owners" {
            let context = CallContext::current();
            assert_eq!(context.role.as_deref(), Some("decomposer"));
            self.owned.lock().unwrap().push(context.plan_id);
            while self.undecided.load(Ordering::Relaxed) {
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
            if self.is_mute { json!("no") } else { self.owners(user) }
        } else {
            assert_eq!(tool.name, "submit_phases");
            self.filled.lock().unwrap().push(user.to_string());
            match &self.slip {
                Some(slip) if self.fill_calls() == 1 => slip.clone(),
                Some(_) => {
                    while self.undecided.load(Ordering::Relaxed) {
                        tokio::time::sleep(Duration::from_millis(5)).await;
                    }
                    self.reply.clone()
                }
                None => self.reply.clone(),
            }
        };
        let call = ToolCall {
            tool_name: tool.name,
            input,
        };
        Ok((call, Usage::default()))
    }

    async fn complete_free(&self, _: &str, messages: &[Message], _: Option<&str>) -> Result<(String, Usage), LlmError> {
        let message = texts(messages.last().unwrap());
        let reply = if CallContext::current().role.as_deref() == Some("reviewer") {
            let criteria = message.lines().filter(|l| l.starts_with("- Criterion ")).count();
            let evidence = (1..=criteria).map(|n| json!({ "criterion": n, "sources": [{ "run": 1 }] }));
            json!({ "kind": "accept", "summary": "fine", "evidence": evidence.collect::<Vec<_>>() }).to_string()
        } else {
            json!([direct(&message)]).to_string()
        };
        Ok((reply, Usage::default()))
    }

    async fn converse(
        &self,
        _: &str,
        messages: &[Message],
        _: &[ToolSchema],
        _: Option<&str>,
    ) -> Result<(Turn, Usage), LlmError> {
        let first = texts(&messages[0]);
        let turn = if CallContext::current().role.as_deref() == Some("auditor") {
            if messages.len() == 1 {
                self.audited.lock().unwrap().push(first);
                asks([("bash", json!({ "version": "new", "command": "ls parts" }))])
            } else {
                asks([("report", json!({ "findings": [] }))])
            }
        } else {
            while self.paused.load(Ordering::Relaxed) {
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
            self.built.lock().unwrap().push(first);
            let phase = self.order(12).pop().unwrap();
            let path = format!("parts/{}", file(phase));
            asks([
                ("write", json!({ "path": path, "content": "built\n" })),
                ("bash", json!({ "command": format!("grep -c built {path}") })),
                ("propose_bundle", json!({ "claims": ["it is built"] })),
            ])
        };
        Ok((turn, Usage::default()))
    }
}

// ---------- The target ----------

fn target() -> Target {
    let dir = TempDir::new().unwrap();
    init_git_repo(dir.path());
    std::fs::write(dir.path().join(".git/info/exclude"), ".loopr/\n.taskstore/\n").unwrap();
    Target {
        dir,
        plan_id: PlanId::new(),
    }
}

fn quick(config: &mut Config) {
    config.agents.director.poll_interval_secs = 0;
    config.agents.director.idle_interval_secs = 0;
    config.agents.director.max_iterations = u32::MAX;
    config.agents.director.needs_operator_grace_iters = u32::MAX;
    config.audit.enabled = false;
}

async fn create(daemon: &Daemon<Models>, doc: &str) -> PlanId {
    let answer = ask(daemon, MethodName::PlanCreateDoc, json!({ "doc": doc, "repo": REPO })).await;
    assert!(answer.error.is_none(), "{:?}", answer.error);
    let created: PlanCreateDocResult = serde_json::from_value(answer.result.unwrap()).unwrap();
    assert_eq!(created.plan.goal, "Planning Doc: A shop", "the title, not the doc");
    created.plan.id
}

/// The Works of the Plan along the chain of their dependencies, the first one first.
async fn chain(daemon: &Daemon<Models>, plan: &PlanId) -> Vec<Work> {
    wait_until("the Plan has Works", async || {
        !daemon
            .ctx
            .store
            .works()
            .list_by_parent_id(plan)
            .await
            .unwrap()
            .is_empty()
    })
    .await;
    let mut left = daemon.ctx.store.works().list_by_parent_id(plan).await.unwrap();
    let mut chain: Vec<Work> = Vec::new();
    while !left.is_empty() {
        let before: Vec<_> = chain.last().map(|w| w.id.clone()).into_iter().collect();
        let at = left.iter().position(|w| w.dependencies == before);
        chain.push(left.remove(at.expect("each Work waits for exactly the one before")));
    }
    chain
}

fn titles(works: &[Work]) -> Vec<String> {
    works.iter().map(|w| w.title.clone()).collect()
}

// ---------- The tests ----------

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_doc_with_12_phases_gives_12_works_in_order_with_their_own_criteria() {
    let text = doc(12);
    let models = Models::new(&text, filled(&text, 12));
    models.paused.store(true, Ordering::Relaxed);
    let target = target();
    let daemon = target.start(&models, quick).await;
    let plan = create(&daemon, &text).await;

    let works = chain(&daemon, &plan).await;
    assert_eq!(titles(&works), (1..=12).map(heading).collect::<Vec<_>>());
    for (work, phase) in works.iter().zip(1..) {
        let criteria: Vec<&str> = work.acceptance_criteria.iter().map(|c| c.text.as_str()).collect();
        let own = format!("[{}] {} (", item(&text, &criterion(phase)), criterion(phase));
        assert!(matches!(criteria[..], [only] if only.starts_with(&own)), "{criteria:?}");
        assert_eq!(work.files, [format!("parts/{}", file(phase))]);
        assert_eq!(work.sorted_paths[1].purpose, PathUse::Read);
    }
    // One at a time, and all the others wait.
    let waiting = works.iter().filter(|w| w.status == WorkStatus::Pending).count();
    assert!(waiting >= 11, "{waiting} wait");

    let stored = daemon.plan(&plan).await;
    assert_eq!(stored.goal, text);
    let kept = stored.doc.unwrap();
    assert_eq!((kept.phases.len(), kept.repo.as_str()), (12, REPO));
    assert_eq!(kept.phases[0].model.as_deref(), Some("opus"));
    let unchecked: Vec<_> = stored
        .background
        .unwrap()
        .into_iter()
        .filter(|b| b.checked_by_no_work)
        .collect();
    assert_eq!(unchecked.len(), 1);
    assert_eq!(unchecked[0].text, "Two shops use it");
}

/// The limits of the Director are made for at most `max-children` Works, 10 by default.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_director_of_12_phases_gets_twice_the_iterations() {
    for (phases, expected) in [(2, "(30 iterations)"), (12, "(60 iterations)")] {
        let text = doc(phases);
        let models = Models::new(&text, filled(&text, phases));
        models.paused.store(true, Ordering::Relaxed);
        let target = target();
        let limited = |config: &mut Config| {
            quick(config);
            config.agents.director.max_iterations = 30;
        };
        let daemon = target.start(&models, limited).await;
        let plan = create(&daemon, &text).await;
        wait_until("the Plan is stalled", async || {
            daemon.plan(&plan).await.status == PlanStatus::Stalled
        })
        .await;
        let reason = daemon.plan(&plan).await.stalled_reason.unwrap();
        assert!(reason.contains(expected), "{phases} phases: {reason}");
    }
}

/// The first daemon ends before it can ask the model.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn after_a_restart_before_the_works_the_plan_is_still_built_from_the_doc() {
    let text = doc(3);
    let models = Models::new(&text, filled(&text, 3));
    models.paused.store(true, Ordering::Relaxed);
    let target = target();
    // The run has spent a dollar already, so nothing starts.
    let daemon = target
        .start(&models, |config| {
            quick(config);
            config.budgets.per_run_cost_usd = Some(0.5);
        })
        .await;
    let plan = create(&daemon, &text).await;
    daemon.stop().await;
    assert_eq!(models.fill_calls(), 0);

    let daemon = target.start(&models, quick).await;
    let works = chain(&daemon, &plan).await;
    assert_eq!(titles(&works), (1..=3).map(heading).collect::<Vec<_>>());
    assert_eq!(models.fill_calls(), 1);
}

/// The daemon has to end while the model decides who owns the goals.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_shutdown_during_the_call_about_the_goals_loses_no_answer() {
    let text = doc(3);
    let models = Models::new(&text, filled(&text, 3));
    models.paused.store(true, Ordering::Relaxed);
    models.undecided.store(true, Ordering::Relaxed);
    let target = target();
    let daemon = target.start(&models, quick).await;
    let plan = create(&daemon, &text).await;
    wait_until("the goals are asked about", async || {
        !models.owned.lock().unwrap().is_empty()
    })
    .await;
    let works = daemon.ctx.store.works().list_by_parent_id(&plan).await.unwrap();
    assert!(works.is_empty(), "no phase starts without its goals");
    DaemonHandle::from_context(&daemon.ctx).shutdown();
    models.undecided.store(false, Ordering::Relaxed);
    daemon.stop().await;
    assert!(models.built.lock().unwrap().is_empty());

    let daemon = target.start(&models, quick).await;
    let works = chain(&daemon, &plan).await;
    let goal = item(&text, "Every part");
    assert!(
        works
            .iter()
            .all(|w| w.plan_requirements.contains(&goal) && w.rule_items[0].rule == goal)
    );
    assert_eq!(models.fill_calls(), 1, "the drain waits for the answer");
    assert_eq!(
        *models.owned.lock().unwrap(),
        [Some(plan.to_string())],
        "its line in the trace"
    );
}

/// The daemon has to end while the model repairs its reply. What was right in the first one is
/// in the Works, and no Work is there before.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_shutdown_during_a_repair_loses_neither_reply() {
    let text = doc(3);
    let mut slip = filled(&text, 3);
    slip["phases"][1]["brief"] = json!("");
    let mut models = Models::new(&text, filled(&text, 3));
    models.reply["phases"][0]["brief"] = json!("Nobody asked for this one.");
    models.slip = Some(slip);
    models.paused.store(true, Ordering::Relaxed);
    models.undecided.store(true, Ordering::Relaxed);
    let target = target();
    let daemon = target.start(&models, quick).await;
    let plan = create(&daemon, &text).await;
    wait_until("the repair is asked for", async || models.fill_calls() == 2).await;
    let works = daemon.ctx.store.works().list_by_parent_id(&plan).await.unwrap();
    assert!(works.is_empty());
    DaemonHandle::from_context(&daemon.ctx).shutdown();
    models.undecided.store(false, Ordering::Relaxed);
    daemon.stop().await;

    let daemon = target.start(&models, quick).await;
    let works = chain(&daemon, &plan).await;
    let briefs: Vec<&str> = works.iter().map(|work| work.brief.as_deref().unwrap()).collect();
    assert!(
        briefs[0].contains("Write part 1.") && briefs[1].contains("Write part 2."),
        "{briefs:#?}"
    );
    assert_eq!(models.fill_calls(), 2, "the drain waits for the answer");
}

/// Its reply can never be read. That never costs the Plan.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn without_an_answer_about_the_goals_the_plan_is_built_and_says_so() {
    let text = doc(2);
    let mut models = Models::new(&text, filled(&text, 2));
    models.is_mute = true;
    models.paused.store(true, Ordering::Relaxed);
    let target = target();
    let daemon = target.start(&models, quick).await;
    let plan = create(&daemon, &text).await;
    let works = chain(&daemon, &plan).await;
    let calls = models.owned.lock().unwrap().len();
    assert_eq!(calls, 5, "two of them are none of the three attempts");
    let goal = item(&text, "Every part");
    assert!(
        works
            .iter()
            .all(|w| w.plan_requirements.contains(&goal) && w.rule_items.is_empty())
    );
    let why = daemon.plan(&plan).await.unproven_owners.expect("it is saved");
    assert!(why.contains("gave no usable answer"), "{why}");
    let summary = target
        .dir
        .path()
        .join(format!(".loopr/records/plans/{plan}/summary.md"));
    wait_until("the summary says so", async || {
        std::fs::read_to_string(&summary).is_ok_and(|s| s.contains("**Without a proof:** "))
    })
    .await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn after_a_restart_in_the_first_phase_the_rest_is_built_and_audited_by_the_same_numbers() {
    if !tools::detect_bwrap_functional() {
        eprintln!("skipped: bwrap is not functional on this host");
        return;
    }
    let text = doc(3);
    let models = Models::new(&text, filled(&text, 3));
    models.paused.store(true, Ordering::Relaxed);
    let target = target();
    let with_audit = |config: &mut Config| {
        quick(config);
        config.audit.enabled = true;
    };
    let daemon = target.start(&models, with_audit).await;
    let plan = create(&daemon, &text).await;
    let before = chain(&daemon, &plan).await;
    // The first attempt runs when the daemon has to end.
    DaemonHandle::from_context(&daemon.ctx).shutdown();
    models.paused.store(false, Ordering::Relaxed);
    daemon.stop().await;
    let ended_early = models.order(3);
    assert!(ended_early.iter().all(|phase| *phase == 1), "{ended_early:?}");

    let daemon = target.start(&models, with_audit).await;
    wait_until("the Plan is complete", async || {
        daemon.plan(&plan).await.status == PlanStatus::Complete
    })
    .await;
    let after = chain(&daemon, &plan).await;
    let ids = |works: &[Work]| works.iter().map(|w| w.id.clone()).collect::<Vec<_>>();
    assert_eq!(ids(&after), ids(&before), "nothing was read a second time");
    assert_eq!(models.fill_calls(), 1);
    let mut order = models.order(3);
    order.dedup();
    assert_eq!(order, [1, 2, 3], "in the order of the doc");

    // The Works, the audit and the plan that it shows call an item by the same number.
    let goal = item(&text, "Every part");
    let audits = daemon.ctx.store.audits().list_by_plan_id(&plan).await.unwrap();
    let sentence = audits[0].sentences.iter().find(|s| s.number == goal).unwrap();
    assert_eq!(sentence.text, "Every part is there");
    let line = format!("[{goal}] - Every part is there");
    let audited = models.audited.lock().unwrap().clone();
    assert!(audited.iter().any(|shown| shown.contains(&line)), "{audited:?}");
    let built = models.built.lock().unwrap().clone();
    let last = built.last().unwrap();
    assert!(last.contains(&format!("[{goal}] Every part is there")), "{last}");
    daemon.stop().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_daemon_refuses_a_doc_that_it_cannot_build() {
    let models = Models::new("", json!({}));
    let target = target();
    let daemon = target.start(&models, quick).await;
    let params = json!({ "doc": "# Notes\n\n- nothing\n", "repo": REPO });
    let answer = ask(&daemon, MethodName::PlanCreateDoc, params).await;
    let error = answer.error.expect("refused");
    assert!(error.message().contains("The doc has no phase to build."), "{error:?}");
    assert!(daemon.ctx.store.plans().list().await.unwrap().is_empty());
    daemon.stop().await;
}

/// [`filled`], and the goal of the first phase asks for no work.
fn without_an_owner(doc: &str) -> Value {
    let mut reply = filled(doc, 1);
    reply["phases"][0]["plan_requirements"].as_array_mut().unwrap().pop();
    let goal = item(doc, "the oldest").to_string();
    let entry = json!({ "items": [goal], "reason": "nothing else is there" });
    reply["background"].as_array_mut().unwrap().push(entry);
    reply
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_goal_that_no_work_owns_is_audited_on_the_merged_branch() {
    if !tools::detect_bwrap_functional() {
        eprintln!("skipped: bwrap is not functional on this host");
        return;
    }
    let text = doc(1);
    let models = Models::new(&text, without_an_owner(&text));
    let target = target();
    let with_audit = |config: &mut Config| {
        quick(config);
        config.audit.enabled = true;
    };
    let daemon = target.start(&models, with_audit).await;
    let plan = create(&daemon, &text).await;
    wait_until("the Plan is complete", async || {
        daemon.plan(&plan).await.status == PlanStatus::Complete
    })
    .await;
    assert_eq!(models.fill_calls(), 1);
    assert_eq!(models.owned.lock().unwrap().len(), 2, "it is asked about once");
    let goal = item(&text, "the oldest");
    let background = daemon.plan(&plan).await.background.unwrap();
    let kept = background.iter().find(|b| b.number == goal).unwrap();
    assert!(kept.checked_by_no_work);
    let audits = daemon.ctx.store.audits().list_by_plan_id(&plan).await.unwrap();
    let sentence = audits[0].sentences.iter().find(|s| s.number == goal).unwrap();
    assert!(!sentence.looks.is_empty(), "nobody has looked at it: {sentence:?}");
    let audited = models.audited.lock().unwrap().clone();
    let asked = format!("# Your sentences\n\n## [{goal}] Goals\n\n```\nThe first part is the oldest\n");
    assert!(audited.iter().any(|shown| shown.contains(&asked)), "{audited:?}");
    daemon.stop().await;
}

/// Without the audit nobody would check it.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn without_the_audit_a_goal_that_no_work_owns_stalls_the_plan() {
    let text = doc(1);
    let models = Models::new(&text, without_an_owner(&text));
    let target = target();
    let daemon = target.start(&models, quick).await;
    let plan = create(&daemon, &text).await;
    let reason = stalls(&daemon, &plan).await;
    let fault = format!(
        "in `background`, which belong to a Work: {}.",
        item(&text, "the oldest")
    );
    assert!(reason.contains(&fault), "{reason}");
    assert_eq!(models.fill_calls(), 3);
    daemon.stop().await;
}

/// Three such replies stall the Plan, and it says why.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_goal_that_two_works_share_without_parts_stalls_the_plan() {
    let text = doc(2);
    let mut reply = filled(&text, 2);
    reply["phases"][1]["plan_requirements"][0]
        .as_object_mut()
        .unwrap()
        .remove("part");
    let models = Models::new(&text, reply);
    let target = target();
    let daemon = target.start(&models, quick).await;
    let plan = create(&daemon, &text).await;
    wait_until("the Plan is stalled", async || {
        daemon.plan(&plan).await.status == PlanStatus::Stalled
    })
    .await;
    let reason = daemon.plan(&plan).await.stalled_reason.unwrap();
    let fault = format!(
        "Items with several owners, where {:?} does not say its `part`",
        heading(2)
    );
    assert!(reason.contains(&fault), "{reason}");
    assert_eq!(models.fill_calls(), 3);
    daemon.stop().await;
}

// ---------- Works that are not the phases ----------

async fn order(daemon: &Daemon<Models>, plan: &PlanId, status: &str) -> DaemonResponse {
    let params = json!({ "plan_id": plan.to_string(), "target_status": status });
    ask(daemon, MethodName::PlanOverride, params).await
}

async fn stalls(daemon: &Daemon<Models>, plan: &PlanId) -> String {
    wait_until("the Plan is stalled", async || {
        daemon.plan(plan).await.status == PlanStatus::Stalled
    })
    .await;
    daemon.plan(plan).await.stalled_reason.unwrap()
}

/// A Plan from [`doc`] that is in the store already, with one Work per status.
fn stored(text: &str, statuses: &[WorkStatus]) -> (Plan, Vec<Work>) {
    let mut plan = Plan::new(text.to_string());
    plan.doc = Some(decomposer::read_doc(text, REPO).unwrap().source(REPO));
    plan.branch = Some("main".to_string());
    plan.background = Some(Vec::new());
    let mut works: Vec<Work> = Vec::new();
    for (status, phase) in statuses.iter().zip(1..) {
        let mut work = Work::new(plan.id.clone(), heading(phase));
        work.acceptance_criteria = AcceptanceCriteria::from_texts(vec!["it is there".to_string()]);
        work.status = *status;
        work.blocked_cause = (*status == WorkStatus::Blocked).then_some(FailureCause::Rejected);
        work.dependencies = works.last().map(|w| w.id.clone()).into_iter().collect();
        works.push(work);
    }
    (plan, works)
}

async fn save(target: &Target, plan: &Plan, works: &[Work]) {
    let store = store::Store::open(target.dir.path()).await.unwrap();
    store.plans().create(plan.clone()).await.unwrap();
    store.works().create_many(works.to_vec()).await.unwrap();
    store.close().await.unwrap();
}

/// The store writes its file first and its index after that. When the second write fails,
/// a new decomposition would save every phase twice.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn works_that_were_saved_halfway_are_found_by_a_restart_and_not_made_twice() {
    let text = doc(3);
    let models = Models::new(&text, filled(&text, 3));
    models.paused.store(true, Ordering::Relaxed);
    let target = target();
    let daemon = target.start(&models, quick).await;
    let index = rusqlite::Connection::open(target.dir.path().join(".loopr/taskstore/taskstore.db")).unwrap();
    let broken = "CREATE TRIGGER no_works BEFORE INSERT ON records WHEN NEW.collection = 'works' \
                  BEGIN SELECT RAISE(ABORT, 'no'); END";
    index.execute_batch(broken).unwrap();
    let plan = create(&daemon, &text).await;
    let reason = stalls(&daemon, &plan).await;
    assert!(reason.starts_with("the Works could not be saved: "), "{reason}");
    index.execute_batch("DROP TRIGGER no_works").unwrap();
    drop(index);

    order(&daemon, &plan, "active").await;
    let reason = stalls(&daemon, &plan).await;
    assert!(
        reason.starts_with("3 Works of the Plan were saved only halfway"),
        "{reason}"
    );
    daemon.stop().await;

    let daemon = target.start(&models, quick).await;
    order(&daemon, &plan, "active").await;
    let works = chain(&daemon, &plan).await;
    assert_eq!(titles(&works), (1..=3).map(heading).collect::<Vec<_>>());
    assert_eq!(models.fill_calls(), 1);
    let kept = daemon.plan(&plan).await;
    assert_eq!(kept.status, PlanStatus::Active);
    assert!(kept.background.unwrap().iter().any(|b| b.text == "Two shops use it"));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_missing_or_double_phase_stalls_the_plan_at_the_start_and_nothing_is_built() {
    let text = doc(3);
    for status in [PlanStatus::Active, PlanStatus::Auditing] {
        let first = if status == PlanStatus::Active {
            WorkStatus::Pending
        } else {
            WorkStatus::Done
        };
        for is_double in [true, false] {
            let (mut plan, mut works) = stored(&text, &[first; 3]);
            plan.status = status;
            let told = if is_double {
                let mut twin = Work::new(plan.id.clone(), heading(1));
                twin.status = first;
                works.push(twin);
                format!("{:?} has 2 Works: ", heading(1))
            } else {
                works.pop();
                format!("{:?} has no Work", heading(3))
            };
            let target = target();
            save(&target, &plan, &works).await;
            let models = Models::new("", json!({}));
            let daemon = target.start(&models, quick).await;
            let reason = stalls(&daemon, &plan.id).await;
            assert!(reason.contains(&told), "{reason}");

            // A revival changes nothing about it.
            order(&daemon, &plan.id, "active").await;
            assert_eq!(stalls(&daemon, &plan.id).await, reason);
            wait_until("no Implementer is left", async || {
                let mut tasks = daemon.ctx.implementer_tasks.lock().await;
                while tasks.try_join_next().is_some() {}
                tasks.is_empty()
            })
            .await;
            assert!(models.built.lock().unwrap().is_empty());
            let after = daemon.ctx.store.works().list().await.unwrap();
            assert!(after.iter().all(|w| w.status == first), "{after:?}");
            daemon.stop().await;
        }
    }
}

// ---------- The orders of the operator ----------

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn my_order_for_a_phase_is_refused_until_the_one_before_is_done() {
    let (mut plan, works) = stored(&doc(3), &[WorkStatus::Blocked; 3]);
    plan.stall("it stalled".to_string(), domain::Role::Director).unwrap();
    let target = target();
    save(&target, &plan, &works).await;
    let models = Models::new("", json!({}));
    models.paused.store(true, Ordering::Relaxed);
    let daemon = target.start(&models, quick).await;
    let to = async |work: &Work, status: &str| {
        let params = json!({ "work_id": work.id.to_string(), "target_status": status });
        ask(&daemon, MethodName::WorkOverride, params).await.error
    };

    let error = to(&works[2], "ready").await.expect("refused").to_string();
    let next = format!("`loopr work override {} --status ready`", works[0].id);
    assert!(
        error.contains("work override refused: ") && error.contains(&next),
        "{error}"
    );

    assert!(to(&works[0], "abandoned").await.is_none());
    for work in &works[1..] {
        let error = to(work, "ready").await.expect("refused").to_string();
        assert!(error.contains("was given up"), "{error}");
        assert!(error.contains("loopr plan create --doc"), "{error}");
        let after = daemon.ctx.store.works().get(&work.id).await.unwrap();
        assert_eq!((after.status, after.attempt_count), (WorkStatus::Blocked, 0));
    }
    daemon.stop().await;
}

/// From before loopr measured the record of a new Plan.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_plan_that_is_too_long_for_one_answer_is_shown_stalled_and_revived() {
    let (mut plan, mut works) = stored(&doc(2), &[WorkStatus::Blocked; 2]);
    let long = "l".repeat(1_100);
    let items = (1..=1_000).map(|number| BackgroundItem {
        number,
        text: "a".to_string(),
        headings: Vec::new(),
        context: vec![long.clone()],
        reason: "a reference".to_string(),
        checked_by_no_work: false,
    });
    plan.background = Some(items.collect());
    works[0].brief = Some("b".repeat(ipc::MAX_LINE_BYTES));
    let target = target();
    save(&target, &plan, &works).await;
    let models = Models::new("", json!({}));
    models.paused.store(true, Ordering::Relaxed);
    let daemon = target.start(&models, quick).await;

    for status in ["stalled", "active"] {
        let answer = order(&daemon, &plan.id, status).await;
        assert!(answer.error.is_none(), "{:?}", answer.error);
        let answer: PlanOverrideResult = serde_json::from_value(answer.result.unwrap()).unwrap();
        assert_eq!(answer.plan.status.to_string(), status);
        let shown = ask(&daemon, MethodName::RecordGet, json!({ "id": plan.id.to_string() })).await;
        assert!(shown.error.is_none(), "{:?}", shown.error);
        match serde_json::from_value(shown.result.unwrap()).unwrap() {
            RecordResult::Plan(shown) => assert_eq!(shown.plan.background.unwrap().len(), 1_000),
            other => panic!("{other:?}"),
        }
    }
    let params = json!({ "work_id": works[0].id.to_string(), "target_status": "ready" });
    let answer = ask(&daemon, MethodName::WorkOverride, params).await;
    assert!(answer.error.is_none(), "{:?}", answer.error);
    let saved = daemon.ctx.store.plans().get(&plan.id).await.unwrap();
    assert_eq!(
        saved.background.unwrap()[0].context,
        [long],
        "the store keeps all of it"
    );
}

// ---------- The command ----------

#[test]
fn the_command_refuses_a_doc_without_phases_and_starts_no_daemon() {
    let target = target();
    let repo = target.dir.path();
    std::fs::write(repo.join("notes.md"), "# Notes\n\n- nothing\n").unwrap();
    let output = loopr(repo, &["plan", "create", "--doc", "notes.md"]);
    let told = String::from_utf8_lossy(&output.stderr).into_owned();
    assert_eq!(output.status.code(), Some(1), "{told}");
    assert!(told.contains("The doc has no phase to build."), "{told}");
    assert!(output.stdout.is_empty());
    assert!(!repo.join(".loopr").exists(), "nothing was begun");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_command_lists_the_phases_and_show_says_what_a_work_may_change() {
    let text = doc(2).replace(
        "## Acceptance",
        "### Operator step 1: buy paper (before Phase 1)\n- now\n\n## Acceptance",
    );
    let mut models = Models::new(&text, filled(&text, 2));
    models.paused = Arc::new(AtomicBool::new(true));
    let target = target();
    let daemon = target.start(&models, quick).await;
    ask(&daemon, MethodName::SystemStatus, Value::Null).await;
    let repo = target.dir.path().to_path_buf();
    let sentinel = Sentinel::new(&repo);
    std::fs::write(repo.join("doc.md"), &text).unwrap();
    let run = async |args: &[&str]| {
        let args: Vec<String> = args.iter().map(ToString::to_string).collect();
        let repo = repo.clone();
        let output =
            tokio::task::spawn_blocking(move || loopr(&repo, &args.iter().map(String::as_str).collect::<Vec<_>>()));
        let output = output.await.unwrap();
        let told = String::from_utf8_lossy(&output.stderr).into_owned();
        assert!(output.status.success(), "{told}");
        (serde_json::from_slice::<Value>(&output.stdout).unwrap(), told)
    };

    let (created, told) = run(&["plan", "create", "--doc", "doc.md", "--repo", REPO]).await;
    // Afterwards the file has no effect.
    std::fs::write(repo.join("doc.md"), "# Something else\n").unwrap();
    let expected = format!(
        "come before the first phase. loopr does not wait for them:\n- Operator step 1: buy paper (before Phase 1)\n\
         2 phases of \"Planning Doc: A shop\" will be built, one after the other:\n\
         - {} (Model: opus, only shown)\n- {} (Model: opus, only shown)\n",
        heading(1),
        heading(2)
    );
    assert!(told.contains(&expected), "{told}");
    assert_eq!(created["plan"]["goal"], "Planning Doc: A shop");

    let id = created["plan"]["id"].as_str().unwrap().to_string();
    let works = chain(&daemon, &PlanId::from_str(&id).unwrap()).await;
    let (shown, _) = run(&["show", works[0].id.as_ref()]).await;
    let paths = json!([
        { "path": "parts/part-1.txt", "use": "change" },
        { "path": "README.md", "use": "read" },
    ]);
    assert_eq!(shown["record"]["work"]["sorted_paths"], paths, "{shown}");
    let items = json!([
        { "rule": item(&text, "Every part"), "items": [{ "number": item(&text, "parts/part-1.txt"), "text": "Write `parts/part-1.txt`" }] },
        { "rule": item(&text, "the oldest"), "items": [{ "number": item(&text, "parts/part-1.txt"), "text": "Write `parts/part-1.txt`" }] },
    ]);
    assert_eq!(shown["record"]["work"]["rule_items"], items, "{shown}");
    let (shown, _) = run(&["show", &id]).await;
    assert_eq!(shown["record"]["plan"]["unproven_owners"], Value::Null);
    let plan = &shown["record"]["plan"];
    assert_eq!(plan["doc"]["phases"][1]["heading"], heading(2));
    let unchecked = plan["background"].as_array().unwrap().iter();
    let unchecked: Vec<&Value> = unchecked.filter(|b| b["checked_by_no_work"] == true).collect();
    assert_eq!(unchecked.len(), 1, "{plan}");
    drop(sentinel);
}
