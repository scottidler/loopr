//! One runner per Plan: what a stall, a revival, a panic, a failed write, the
//! budget and a shutdown leave behind, through the real daemon.

#![allow(clippy::unwrap_used)]

mod common;

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use domain::{AcceptanceCriteria, Plan, PlanId, PlanStatus, Role, Work, WorkStatus};
use ipc::{DaemonResponse, MethodName};
use llm::{FatalReason, LlmClient, LlmError, Message, ToolCall, ToolSchema, Turn, Usage};
use loopr::config::Config;
use loopr::daemon::{DaemonContext, DaemonHandle, build_context, serve_core};
use loopr::transport::{ClientTimeouts, IpcClient};
use serde_json::json;
use store::Store;
use telemetry::digest::process::ProcessSnapshot;
use telemetry::{ProcessId, SessionId};
use tempfile::TempDir;
use tokio::task::JoinHandle;
use tools::SandboxMode;

use common::{init_git_repo, test_trace};

const GOAL: &str = "- build it";
const LONG_ENOUGH: Duration = Duration::from_secs(5);

// ---------- A model that answers when the test says so ----------

#[derive(Clone)]
enum Reply {
    Text(&'static str),
    Fail,
    Panic,
}

const DONE: Reply = Reply::Text(r#"[{"action": "done", "summary": "ok"}]"#);
const NEED_HELP: Reply = Reply::Text(r#"[{"action": "need_help", "reason": "stuck"}]"#);

/// The calls of one role. A call waits until its number, from 0, has a reply.
#[derive(Default)]
struct Calls {
    begun: u32,
    replies: BTreeMap<u32, Reply>,
    /// For every call without a reply of its own.
    otherwise: Option<Reply>,
}

#[derive(Clone, Default)]
struct Answers(Arc<Mutex<Calls>>);

impl Answers {
    fn always(reply: Reply) -> Self {
        let role = Self::default();
        role.0.lock().unwrap().otherwise = Some(reply);
        role
    }

    fn begun(&self) -> u32 {
        self.0.lock().unwrap().begun
    }

    fn answer(&self, number: u32, reply: Reply) {
        self.0.lock().unwrap().replies.insert(number, reply);
    }

    async fn call(&self) -> Result<String, LlmError> {
        let number = {
            let mut calls = self.0.lock().unwrap();
            calls.begun += 1;
            calls.begun - 1
        };
        loop {
            let reply = {
                let calls = self.0.lock().unwrap();
                calls.replies.get(&number).or(calls.otherwise.as_ref()).cloned()
            };
            match reply {
                Some(Reply::Text(text)) => return Ok(text.to_string()),
                Some(Reply::Fail) => {
                    return Err(LlmError::Fatal {
                        reason: FatalReason::BadRequest("the test says no".to_string()),
                    });
                }
                Some(Reply::Panic) => panic!("the test says panic"),
                None => tokio::time::sleep(Duration::from_millis(2)).await,
            }
        }
    }
}

/// Every attempt of an Implementer fails, unless the test holds it back.
#[derive(Clone)]
struct Model {
    decomposer: Answers,
    director: Answers,
    implementer: Answers,
}

impl Default for Model {
    fn default() -> Self {
        Self {
            decomposer: Answers::default(),
            director: Answers::default(),
            implementer: Answers::always(Reply::Fail),
        }
    }
}

impl LlmClient for Model {
    async fn complete_with_tool(
        &self,
        _system: &str,
        _user: &str,
        _tool: ToolSchema,
        _model: Option<&str>,
    ) -> Result<(ToolCall, Usage), LlmError> {
        self.decomposer.call().await?;
        let call = ToolCall {
            tool_name: "submit_decomposition".to_string(),
            input: json!({
                "children": [{
                    "title": "Build it",
                    "content": "Build it.",
                    "acceptance_criteria": ["it is there"],
                    "files": ["it.txt"],
                    "plan_requirements": [{"items": ["1"]}],
                }],
                "background": [],
            }),
        };
        Ok((call, Usage::default()))
    }

    async fn complete_free(
        &self,
        _system: &str,
        _messages: &[Message],
        _model: Option<&str>,
    ) -> Result<(String, Usage), LlmError> {
        Ok((self.director.call().await?, Usage::default()))
    }

    async fn converse(
        &self,
        _system: &str,
        _messages: &[Message],
        _tools: &[ToolSchema],
        _model: Option<&str>,
    ) -> Result<(Turn, Usage), LlmError> {
        self.implementer.call().await?;
        panic!("no test lets an Implementer get this far")
    }

    fn model(&self) -> &str {
        "answers-on-command"
    }
}

// ---------- A daemon on a Plan that is in the store already ----------

struct Daemon {
    dir: TempDir,
    ctx: Arc<DaemonContext<Model>>,
    handle: DaemonHandle,
    served: JoinHandle<()>,
    plan_id: PlanId,
    works: Vec<Work>,
}

/// A target whose store holds `plan` with one Work per status.
async fn target_with(mut plan: Plan, statuses: &[WorkStatus]) -> (TempDir, PlanId, Vec<Work>) {
    let dir = TempDir::new().unwrap();
    init_git_repo(dir.path());
    plan.branch = Some("main".to_string());
    let store = Store::open(dir.path()).await.unwrap();
    let mut works = Vec::new();
    for status in statuses {
        let mut work = Work::new(plan.id.clone(), format!("a Work that is {status}"));
        work.acceptance_criteria = AcceptanceCriteria::from_texts(vec!["it is there".to_string()]);
        work.status = *status;
        work.attempt_count = u32::from(*status != WorkStatus::Pending);
        store.works().create(work.clone()).await.unwrap();
        works.push(work);
    }
    let plan_id = plan.id.clone();
    store.plans().create(plan).await.unwrap();
    store.close().await.unwrap();
    (dir, plan_id, works)
}

/// `spent_usd` is what the process has cost before the Plan is resumed.
async fn serve(
    (dir, plan_id, works): (TempDir, PlanId, Vec<Work>),
    model: &Model,
    spent_usd: u64,
    customize: impl FnOnce(&mut Config),
) -> Daemon {
    let target = dir.path().to_path_buf();
    let mut config = Config::default();
    config.audit.enabled = false;
    config.tools.sandbox = SandboxMode::Off;
    config.agents.director.poll_interval_secs = 0;
    config.agents.director.idle_interval_secs = 0;
    config.agents.director.max_restarts = 1;
    config.agents.director.needs_operator_grace_iters = u32::MAX;
    config.integrator.require_validation = false;
    customize(&mut config);
    let mut snapshot = ProcessSnapshot::new("test-stub-model");
    snapshot.llm_cost_micros = spent_usd * 1_000_000;
    let ctx = build_context(
        target.clone(),
        SessionId::parse("20260422-000000").unwrap(),
        "-test-one-runner".to_string(),
        ProcessId::parse("pc-runs01").unwrap(),
        0,
        model.clone(),
        config,
        false,
        Arc::new(Mutex::new(snapshot)),
        test_trace(&target),
    )
    .await
    .unwrap();
    let handle = DaemonHandle::from_context(&ctx);
    let serving = Arc::clone(&ctx);
    let served = tokio::spawn(async move { drop(serve_core(serving).await.unwrap()) });
    wait_until("the socket is there", async || handle.socket_path().exists()).await;
    Daemon {
        dir,
        ctx,
        handle,
        served,
        plan_id,
        works,
    }
}

async fn serve_active(model: &Model, statuses: &[WorkStatus]) -> Daemon {
    serve(target_with(active(), statuses).await, model, 0, |_| {}).await
}

fn active() -> Plan {
    Plan::new(GOAL.to_string())
}

fn stalled() -> Plan {
    let mut plan = active();
    plan.stall("it stalled earlier".to_string(), Role::Director).unwrap();
    plan
}

async fn wait_until(what: &str, done: impl AsyncFn() -> bool) {
    let start = Instant::now();
    while !done().await {
        assert!(start.elapsed() < LONG_ENOUGH, "timed out waiting until {what}");
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
}

async fn request(socket: PathBuf, method: MethodName, params: serde_json::Value) -> DaemonResponse {
    let mut client = IpcClient::connect(&socket, ClientTimeouts::default()).await.unwrap();
    client.handshake(None).await.unwrap();
    client.request(method, params).await.unwrap().0
}

impl Daemon {
    async fn ask(&self, method: MethodName, params: serde_json::Value) -> DaemonResponse {
        request(self.handle.socket_path().to_path_buf(), method, params).await
    }

    async fn override_plan(&self, target: &str) {
        let resp = self.ask(MethodName::PlanOverride, self.plan_to(target)).await;
        assert!(resp.error.is_none(), "{:?}", resp.error);
    }

    async fn override_work(&self, index: usize, target: &str) {
        let params = json!({"work_id": self.works[index].id.to_string(), "target_status": target});
        let resp = self.ask(MethodName::WorkOverride, params).await;
        assert!(resp.error.is_none(), "{:?}", resp.error);
    }

    async fn is_completed(&self) {
        wait_until("the Plan is complete", async || {
            self.plan().await.status == PlanStatus::Complete
        })
        .await;
    }

    async fn no_implementer_is_left(&self) {
        wait_until("no Implementer is left", async || {
            let mut tasks = self.ctx.implementer_tasks.lock().await;
            while tasks.try_join_next().is_some() {}
            tasks.is_empty()
        })
        .await;
    }

    /// Let the Director make a few more passes.
    async fn passes(&self, count: u32) {
        let iteration = || {
            let statuses = self.ctx.director_statuses.read().unwrap();
            statuses.get(&self.plan_id).map_or(0, |s| s.iteration)
        };
        let before = iteration();
        wait_until("the Director has passed", async || iteration() >= before + count).await;
    }

    fn plan_to(&self, target: &str) -> serde_json::Value {
        json!({"plan_id": self.plan_id.to_string(), "target_status": target})
    }

    async fn plan(&self) -> Plan {
        self.ctx.store.plans().get(&self.plan_id).await.unwrap()
    }

    /// Why it stalled, once it has.
    async fn stalled_reason(&self) -> String {
        wait_until("the Plan is stalled", async || {
            self.plan().await.status == PlanStatus::Stalled
        })
        .await;
        self.plan().await.stalled_reason.unwrap()
    }

    async fn work_status(&self, index: usize) -> WorkStatus {
        self.ctx.store.works().get(&self.works[index].id).await.unwrap().status
    }

    async fn directors(&self) -> usize {
        self.ctx.director_tasks.lock().await.len()
    }

    /// Every write of a Plan fails until [`repair_plan_writes`](Self::repair_plan_writes).
    fn break_plan_writes(&self) {
        let file = plans_file(self.dir.path());
        std::fs::rename(&file, file.with_extension("kept")).unwrap();
        std::fs::create_dir(&file).unwrap();
    }

    fn repair_plan_writes(&self) {
        let file = plans_file(self.dir.path());
        std::fs::remove_dir(&file).unwrap();
        std::fs::rename(file.with_extension("kept"), &file).unwrap();
    }

    /// Every read of the Works fails from now on.
    fn break_work_reads(&self) {
        let db = self.dir.path().join(".loopr/taskstore/taskstore.db");
        let changed = rusqlite::Connection::open(db)
            .unwrap()
            .execute("UPDATE records SET data_json = '{}' WHERE collection = 'works'", [])
            .unwrap();
        assert!(changed > 0, "no Works in the store");
    }

    async fn stop(self) {
        self.handle.shutdown();
        tokio::time::timeout(LONG_ENOUGH, self.served)
            .await
            .expect("the daemon ends")
            .unwrap();
    }
}

fn plans_file(target: &Path) -> PathBuf {
    target.join(".loopr/taskstore/plans.jsonl")
}

// ---------- Two runners, or none, after a revival ----------

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_stall_and_a_revival_during_a_model_call_leave_one_director() {
    let model = Model::default();
    let daemon = serve_active(&model, &[WorkStatus::Blocked]).await;
    wait_until("the Director asks", async || model.director.begun() == 1).await;

    daemon.override_plan("stalled").await;
    daemon.override_plan("active").await;
    assert_eq!(daemon.directors().await, 1);

    model.director.answer(0, DONE);
    wait_until("the Director goes on", async || model.director.begun() == 2).await;
    assert_eq!(daemon.directors().await, 1);
    model.director.answer(1, DONE);
    model.director.0.lock().unwrap().otherwise = Some(DONE);
    daemon.stop().await;
}

/// The Director has stalled the Plan and is about to end. The revival waits for
/// the registry before it does, so it comes in between.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_revival_between_the_directors_stall_and_its_end_is_not_lost() {
    let model = Model::default();
    let daemon = serve_active(&model, &[WorkStatus::Blocked]).await;
    wait_until("the Director asks", async || model.director.begun() == 1).await;

    let registry = daemon.ctx.runners.lock().await;
    let socket = daemon.handle.socket_path().to_path_buf();
    let revival = tokio::spawn(request(socket, MethodName::PlanOverride, daemon.plan_to("active")));
    tokio::time::sleep(Duration::from_millis(100)).await;
    model.director.answer(0, NEED_HELP);
    let reason = daemon.stalled_reason().await;
    assert!(reason.starts_with("the Director stopped: stuck\n"), "{reason}");
    assert!(reason.contains("    loopr plan override "), "{reason}");
    drop(registry);

    let revived = revival.await.unwrap();
    assert!(revived.error.is_none(), "{:?}", revived.error);
    wait_until("the next Director asks", async || model.director.begun() == 2).await;
    assert_eq!(daemon.plan().await.status, PlanStatus::Active);
    let running = daemon.directors().await;
    assert_eq!(running, 1, "the old task goes on as the new Director");
    model.director.answer(1, NEED_HELP);
    daemon.stop().await;
}

/// Without the registry, the revival starts a second decomposition beside the first, and
/// each reply saves its own Works. With it, the first one ends, its result is thrown away,
/// and another one follows. Then the order of the replies does not matter.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_revival_during_a_decomposition_leaves_one_set_of_works() {
    for order in [[0, 1], [1, 0]] {
        let model = Model {
            director: Answers::always(DONE),
            ..Model::default()
        };
        let daemon = serve_active(&model, &[]).await;
        wait_until("the decomposition asks", async || model.decomposer.begun() == 1).await;

        daemon.override_plan("stalled").await;
        daemon.override_plan("active").await;
        let decompositions = daemon.ctx.plan_create_tasks.lock().await.len();
        for number in order {
            model.decomposer.answer(number, Reply::Text(""));
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        wait_until("the decomposition has ended", async || {
            // Between two of them, the pool is not empty.
            let mut tasks = daemon.ctx.plan_create_tasks.lock().await;
            while tasks.try_join_next().is_some() {}
            tasks.is_empty()
        })
        .await;

        let works = daemon.ctx.store.works().list().await.unwrap();
        assert_eq!(works.len(), 1, "replies in the order {order:?}");
        assert_eq!((decompositions, model.decomposer.begun()), (1, 2));
        assert_eq!(daemon.directors().await, 1);
        daemon.stop().await;
    }
}

/// "Not readable" passed for "no Works": the background was erased and the Plan
/// decomposed again.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_revival_whose_works_cannot_be_read_is_refused() {
    let model = Model::default();
    let mut plan = stalled();
    plan.background = Some(Vec::new());
    let daemon = serve(target_with(plan, &[WorkStatus::Blocked]).await, &model, 0, |_| {}).await;
    daemon.break_work_reads();

    let resp = daemon.ask(MethodName::PlanOverride, daemon.plan_to("active")).await;

    let error = resp.error.expect("refused").to_string();
    assert!(error.contains("its Works could not be read"), "{error}");
    let plan = daemon.plan().await;
    assert_eq!(plan.status, PlanStatus::Stalled);
    assert_eq!(plan.background, Some(Vec::new()));
    assert!(daemon.ctx.plan_create_tasks.lock().await.is_empty());
    assert_eq!(daemon.directors().await, 0);
    daemon.stop().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_revival_of_a_plan_whose_works_are_done_completes_it() {
    let model = Model::default();
    let daemon = serve(target_with(stalled(), &[WorkStatus::Done]).await, &model, 0, |_| {}).await;
    daemon.override_plan("active").await;
    daemon.is_completed().await;
    assert_eq!(model.director.begun(), 0);
    daemon.stop().await;
}

// ---------- The ways to leave an active Plan without a runner ----------

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_stall_that_cannot_be_saved_is_saved_later() {
    let model = Model::default();
    let daemon = serve_active(&model, &[WorkStatus::Blocked]).await;
    wait_until("the Director asks", async || model.director.begun() == 1).await;
    daemon.break_plan_writes();
    model.director.answer(0, NEED_HELP);
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert_eq!(daemon.plan().await.status, PlanStatus::Active);

    daemon.repair_plan_writes();

    let reason = daemon.stalled_reason().await;
    assert!(reason.starts_with("the Director stopped: stuck\n"), "{reason}");
    assert!(reason.contains("    loopr plan override "), "{reason}");
    assert_eq!(model.director.begun(), 1, "no second Director for a stall");
    daemon.stop().await;
}

/// A Plan whose last open Work is given up while no Plan can be saved. The
/// Director finds everything finished on its next pass and ends.
async fn finish_without_plan_writes(max_restarts: u32) -> (Daemon, Model) {
    let model = Model::default();
    let target = target_with(active(), &[WorkStatus::Done, WorkStatus::Blocked]).await;
    let daemon = serve(target, &model, 0, |config| {
        config.agents.director.max_restarts = max_restarts;
    })
    .await;
    wait_until("the Director asks", async || model.director.begun() == 1).await;
    daemon.break_plan_writes();
    daemon.override_work(1, "abandoned").await;
    model.director.answer(0, DONE);
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert_eq!(daemon.plan().await.status, PlanStatus::Active);
    daemon.repair_plan_writes();
    (daemon, model)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_complete_that_cannot_be_saved_is_tried_again() {
    let (daemon, model) = finish_without_plan_writes(3).await;
    daemon.is_completed().await;
    assert_eq!(model.director.begun(), 1);
    daemon.stop().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_complete_that_fails_too_often_stalls_the_plan() {
    let (daemon, _model) = finish_without_plan_writes(0).await;
    let reason = daemon.stalled_reason().await;
    assert!(
        reason.starts_with(
            "given up after 0 restarts: every Work is finished, but the audit of the Plan could not go on: "
        ),
        "{reason}"
    );
    daemon.stop().await;
}

/// The Plan waits for the budget, so no Director is there to notice.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_complete_that_fails_without_a_director_is_tried_again() {
    let model = Model::default();
    let target = target_with(active(), &[WorkStatus::Integrated]).await;
    let daemon = serve(target, &model, 2, |config| config.budgets.per_run_cost_usd = Some(1.0)).await;
    daemon.break_plan_writes();
    daemon.override_work(0, "done").await;
    assert_eq!(daemon.plan().await.status, PlanStatus::Active);
    daemon.repair_plan_writes();
    daemon.is_completed().await;
    daemon.stop().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_director_without_restarts_left_stalls_the_plan() {
    let model = Model {
        director: Answers::always(Reply::Fail),
        ..Model::default()
    };
    let daemon = serve_active(&model, &[WorkStatus::Blocked]).await;
    let reason = daemon.stalled_reason().await;
    assert!(
        reason.starts_with("the Director failed after 1 restarts: ") && reason.contains("the test says no"),
        "{reason}"
    );
    assert_eq!(model.director.begun(), 2);
    daemon.stop().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_director_that_panicked_starts_again() {
    let model = Model::default();
    model.director.answer(0, Reply::Panic);
    let daemon = serve_active(&model, &[WorkStatus::Blocked]).await;
    wait_until("the next Director asks", async || model.director.begun() == 2).await;
    assert_eq!(daemon.plan().await.status, PlanStatus::Active);
    assert_eq!(daemon.directors().await, 1);

    // It panics again: the limit of one restart is used up.
    model.director.answer(1, Reply::Panic);
    let reason = daemon.stalled_reason().await;
    assert_eq!(
        reason,
        "given up after 1 restarts: the Director panicked: the test says panic"
    );
    daemon.stop().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_plan_whose_works_cannot_be_read_after_a_panic_stalls() {
    let model = Model::default();
    let daemon = serve_active(&model, &[WorkStatus::Blocked]).await;
    wait_until("the Director asks", async || model.director.begun() == 1).await;
    daemon.break_work_reads();
    model.director.answer(0, Reply::Panic);
    let reason = daemon.stalled_reason().await;
    assert!(
        reason.starts_with("the Works of the Plan could not be read: "),
        "{reason}"
    );
    assert_eq!(model.decomposer.begun(), 0);
    daemon.stop().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_plan_over_the_budget_waits_for_the_reset() {
    let model = Model::default();
    let target = target_with(active(), &[WorkStatus::Blocked, WorkStatus::Ready]).await;
    let daemon = serve(target, &model, 2, |config| config.budgets.per_run_cost_usd = Some(1.0)).await;
    assert_eq!(daemon.directors().await, 0);
    assert_eq!(daemon.plan().await.status, PlanStatus::Active);

    // Still over it: the Plan goes on waiting.
    let resp = daemon.ask(MethodName::BudgetReset, json!(null)).await;
    assert!(resp.error.is_none(), "{:?}", resp.error);
    assert_eq!(daemon.directors().await, 0);

    daemon.ctx.snapshot.lock().unwrap().llm_cost_micros = 0;
    let resp = daemon.ask(MethodName::BudgetReset, json!(null)).await;
    assert!(resp.error.is_none(), "{:?}", resp.error);
    wait_until("the Director asks", async || model.director.begun() == 1).await;
    wait_until("the Ready Work begins", async || model.implementer.begun() == 1).await;
    model.director.answer(0, NEED_HELP);
    daemon.stop().await;
}

/// A decomposition is a model call too.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_plan_without_works_over_the_budget_is_not_decomposed() {
    let model = Model {
        decomposer: Answers::always(Reply::Fail),
        ..Model::default()
    };
    let target = target_with(active(), &[]).await;
    let daemon = serve(target, &model, 2, |config| config.budgets.per_run_cost_usd = Some(1.0)).await;
    let decompositions = daemon.ctx.plan_create_tasks.lock().await.len();
    assert_eq!((decompositions, model.decomposer.begun()), (0, 0));
    assert_eq!(daemon.plan().await.status, PlanStatus::Active);

    daemon.ctx.snapshot.lock().unwrap().llm_cost_micros = 0;
    let resp = daemon.ask(MethodName::BudgetReset, json!(null)).await;
    assert!(resp.error.is_none(), "{:?}", resp.error);
    let reason = daemon.stalled_reason().await;
    assert!(reason.contains("the test says no"), "{reason}");
    daemon.stop().await;
}

// ---------- Implementers ----------

/// A revival and the Director can both order the same Work. The store lets one
/// order begin, and the other one ends at once. The sweep then has to see that
/// the first one still runs.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_losing_order_does_not_make_the_running_attempt_look_dead() {
    let model = Model {
        director: Answers::always(DONE),
        implementer: Answers::default(),
        ..Model::default()
    };
    let target = target_with(active(), &[WorkStatus::Ready]).await;
    let daemon = serve(target, &model, 0, |config| {
        config.agents.director.reconcile_grace_secs = 0
    })
    .await;
    wait_until("the attempt begins", async || model.implementer.begun() == 1).await;

    let order = daemon.works[0].clone();
    daemon.ctx.spawn_implementer_registered(order).await;
    wait_until("the second order has ended", async || {
        let mut tasks = daemon.ctx.implementer_tasks.lock().await;
        while tasks.try_join_next().is_some() {}
        tasks.len() == 1
    })
    .await;
    daemon.passes(3).await;

    let work = daemon.ctx.store.works().get(&daemon.works[0].id).await.unwrap();
    assert_eq!((work.status, work.attempt_count), (WorkStatus::InProgress, 1));
    assert_eq!(model.implementer.begun(), 1);
    model.implementer.answer(0, Reply::Fail);
    daemon.stop().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_work_marked_ready_on_a_stalled_plan_starts_with_the_revival() {
    let model = Model::default();
    let daemon = serve(target_with(stalled(), &[WorkStatus::Blocked]).await, &model, 0, |_| {}).await;
    daemon.override_work(0, "ready").await;
    daemon.no_implementer_is_left().await;
    assert_eq!(model.implementer.begun(), 0);
    assert_eq!(daemon.work_status(0).await, WorkStatus::Ready);

    daemon.override_plan("active").await;

    wait_until("the attempt begins", async || model.implementer.begun() == 1).await;
    model.director.answer(0, NEED_HELP);
    daemon.stop().await;
}

/// Two Works, one place. The second order waits in the queue while the Plan
/// stalls.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_queued_order_does_not_start_a_work_of_a_stalled_plan() {
    let model = Model {
        director: Answers::always(DONE),
        implementer: Answers::default(),
        ..Model::default()
    };
    let target = target_with(active(), &[WorkStatus::Pending, WorkStatus::Pending]).await;
    let daemon = serve(target, &model, 0, |config| {
        config.budgets.max_concurrent_implementers = 1
    })
    .await;
    wait_until("the first attempt begins", async || model.implementer.begun() == 1).await;

    daemon.override_plan("stalled").await;
    model.implementer.answer(0, Reply::Fail);
    daemon.no_implementer_is_left().await;

    assert_eq!(model.implementer.begun(), 1);
    let mut statuses = [daemon.work_status(0).await, daemon.work_status(1).await].map(|s| s.to_string());
    statuses.sort();
    assert_eq!(statuses, ["blocked", "pending"]);
    daemon.stop().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_start_of_the_daemon_starts_the_ready_works() {
    let model = Model::default();
    let daemon = serve_active(&model, &[WorkStatus::Ready]).await;
    // The Director never gets an answer, so nobody else can start it.
    wait_until("the attempt begins", async || model.implementer.begun() == 1).await;
    model.director.answer(0, NEED_HELP);
    daemon.stop().await;
}

// ---------- Shutdown ----------

/// Its wait after the call would last an hour.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_shutdown_during_a_model_call_ends_the_director_after_that_call() {
    let model = Model::default();
    let target = target_with(active(), &[WorkStatus::Blocked]).await;
    let daemon = serve(target, &model, 0, |config| {
        config.agents.director.idle_interval_secs = 3600;
    })
    .await;
    wait_until("the Director asks", async || model.director.begun() == 1).await;
    daemon.handle.shutdown();
    model.director.answer(0, DONE);
    daemon.stop().await;
    assert_eq!(model.director.begun(), 1);
}
