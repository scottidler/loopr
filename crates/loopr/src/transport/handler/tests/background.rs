//! What a decomposition saves, and in which order; and the reason that
//! each daemon-side stall leaves.

use std::path::PathBuf;

use domain::{BackgroundItem, Plan, PlanStatus, Role};

use super::*;
use crate::transport::handler::decomposition::{save_and_start_works, save_background};

const GOAL: &str = "- build it\n- it was slow";

/// A decomposition of [`GOAL`]: one Work, and item 2 is background.
fn decomposer_llm() -> DirectorNoopLlm {
    let llm = llm::ScriptedLlm::new();
    llm.queue_tool(Ok(llm::ToolCall {
        tool_name: "submit_decomposition".to_string(),
        input: serde_json::json!({
            "children": [{
                "title": "Build it",
                "content": "Build it.",
                "acceptance_criteria": ["it is there"],
                "files": ["it.txt"],
                "plan_requirements": [{"items": ["1"]}],
            }],
            "background": [{"items": ["2"], "reason": "history"}],
        }),
    }));
    DirectorNoopLlm { inner: llm }
}

fn slow_item() -> BackgroundItem {
    BackgroundItem {
        number: 2,
        text: "it was slow".to_string(),
        headings: Vec::new(),
        context: Vec::new(),
        reason: "history".to_string(),
        checked_by_no_work: false,
    }
}

/// No Implementer can start: only what is saved matters here.
async fn ctx_with_plan() -> (TempDir, Arc<DaemonContext<DirectorNoopLlm>>, Plan) {
    let (td, ctx) = stub_ctx_scripted(decomposer_llm(), 0).await;
    let plan = Plan::new(GOAL.to_string());
    ctx.store.plans().create(plan.clone()).await.unwrap();
    (td, ctx, plan)
}

/// Every later write to the collection fails. Reads come from SQLite.
fn break_writes(td: &TempDir, collection: &str) -> PathBuf {
    let file = td.path().join(".loopr/taskstore").join(format!("{collection}.jsonl"));
    if file.exists() {
        std::fs::remove_file(&file).unwrap();
    }
    std::fs::create_dir(&file).unwrap();
    file
}

/// As `plan.create` does it, until the decomposition has ended.
async fn run_decomposition<L: LlmClient + Send + Sync + 'static>(ctx: &Arc<DaemonContext<L>>, plan: &Plan) {
    runner::start(ctx, &plan.id).await;
    while ctx.plan_create_tasks.lock().await.join_next().await.is_some() {}
}

async fn directors<L: LlmClient + Send + Sync + 'static>(ctx: &DaemonContext<L>) -> usize {
    ctx.director_tasks.lock().await.len()
}

async fn override_plan<L: LlmClient + Send + Sync + 'static>(
    ctx: &Arc<DaemonContext<L>>,
    plan: &Plan,
    target: &str,
) -> Plan {
    let req = DaemonRequest {
        id: 90,
        method: "plan.override".into(),
        params: serde_json::json!({"plan_id": plan.id.to_string(), "target_status": target}),
    };
    let resp = dispatch(&req, &mut HandshakeState::Complete, ctx).await;
    assert!(resp.error.is_none(), "{:?}", resp.error);
    ctx.store.plans().get(&plan.id).await.unwrap()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_background_is_saved_with_the_works() {
    let (_td, ctx, plan) = ctx_with_plan().await;
    run_decomposition(&ctx, &plan).await;
    let saved = ctx.store.plans().get(&plan.id).await.unwrap();
    assert_eq!(saved.status, PlanStatus::Active);
    assert_eq!(saved.background, Some(vec![slow_item()]));
    assert_eq!(ctx.store.works().list().await.unwrap().len(), 1);
    assert_eq!(directors(&ctx).await, 1);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_plan_abandoned_during_the_decomposition_gets_nothing() {
    let (_td, ctx, plan) = ctx_with_plan().await;
    // The decomposition still holds the Plan as it was.
    override_plan(&ctx, &plan, "abandoned").await;
    decompose_and_dispatch(&ctx, plan.clone()).await;
    assert!(ctx.llm.inner.is_empty(), "the model was asked");
    let saved = ctx.store.plans().get(&plan.id).await.unwrap();
    assert_eq!(saved.status, PlanStatus::Abandoned);
    assert_eq!(saved.background, None);
    assert!(ctx.store.works().list().await.unwrap().is_empty());
    assert!(ctx.implementer_tasks.lock().await.is_empty());
    assert_eq!(directors(&ctx).await, 0);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_plan_whose_background_cannot_be_saved_gets_no_works_and_stalls() {
    let (td, ctx, plan) = ctx_with_plan().await;
    let file = break_writes(&td, "plans");
    run_decomposition(&ctx, &plan).await;
    let saved = ctx.store.plans().get(&plan.id).await.unwrap();
    assert_eq!(saved.background, None, "not recorded");
    let trace = std::fs::read_to_string(td.path().join(".loopr/daemon.trace.jsonl")).unwrap();
    let mut lines = trace
        .lines()
        .map(|l| serde_json::from_str::<serde_json::Value>(l).unwrap());
    let end = lines.find(|l| l["data"]["stage"] == "decompose" && l["data"]["event"] == "output");
    assert_eq!(end.unwrap()["data"]["output"]["background"][0]["reason"], "history");
    assert!(ctx.store.works().list().await.unwrap().is_empty());
    assert!(ctx.implementer_tasks.lock().await.is_empty());

    // The stall is a write of the Plan too, and is tried until it is saved.
    std::fs::remove_dir(file).unwrap();
    while ctx.director_tasks.lock().await.join_next().await.is_some() {}
    let saved = ctx.store.plans().get(&plan.id).await.unwrap();
    assert_eq!(saved.status, PlanStatus::Stalled);
    let reason = saved.stalled_reason.unwrap();
    assert!(reason.starts_with("the background could not be saved: "), "{reason}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn works_that_are_saved_halfway_keep_their_background_and_are_not_made_again() {
    let (td, ctx, plan) = ctx_with_plan().await;
    let index = rusqlite::Connection::open(td.path().join(".loopr/taskstore/taskstore.db")).unwrap();
    index
        .execute_batch(
            "CREATE TRIGGER no_works BEFORE INSERT ON records WHEN NEW.collection = 'works' \
             BEGIN SELECT RAISE(ABORT, 'no'); END",
        )
        .unwrap();
    run_decomposition(&ctx, &plan).await;
    let saved = ctx.store.plans().get(&plan.id).await.unwrap();
    assert_eq!(saved.status, PlanStatus::Stalled);
    let reason = saved.stalled_reason.unwrap();
    assert!(reason.starts_with("the Works could not be saved: "), "{reason}");
    assert_eq!(
        saved.background,
        Some(vec![slow_item()]),
        "the background is saved before the Works"
    );
    assert_eq!(directors(&ctx).await, 0);

    // The file has the Work, and a restart would read it beside those of another try.
    index.execute_batch("DROP TRIGGER no_works").unwrap();
    assert!(ctx.store.works().list().await.unwrap().is_empty());
    let again = override_plan(&ctx, &plan, "active").await;
    assert_eq!(again.status, PlanStatus::Stalled);
    let reason = again.stalled_reason.unwrap();
    assert!(
        reason.starts_with("1 Works of the Plan were saved only halfway") && reason.contains("loopr daemon stop"),
        "{reason}"
    );
    assert_eq!(again.background, Some(vec![slow_item()]), "it belongs to those Works");
    assert_eq!(directors(&ctx).await, 0);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_stall_by_the_operator_has_a_reason_until_the_plan_is_active_again() {
    let (_td, ctx) = stub_ctx().await;
    let mut plan = Plan::new("goal".to_string());
    plan.background = Some(vec![slow_item()]);
    ctx.store.plans().create(plan.clone()).await.unwrap();
    // With a Work, the revival does not decompose again.
    let mut work = domain::Work::new(plan.id.clone(), "w".to_string());
    work.acceptance_criteria = domain::AcceptanceCriteria::from_texts(vec!["x".to_string()]);
    ctx.store.works().create(work).await.unwrap();

    override_plan(&ctx, &plan, "stalled").await;
    let stalled = ctx.store.plans().get(&plan.id).await.unwrap();
    assert_eq!(stalled.status, PlanStatus::Stalled);
    assert_eq!(
        stalled.stalled_reason.as_deref(),
        Some("the operator stalled it with `loopr plan override`")
    );

    override_plan(&ctx, &plan, "active").await;
    let active = ctx.store.plans().get(&plan.id).await.unwrap();
    assert_eq!(active.status, PlanStatus::Active);
    assert_eq!(active.stalled_reason, None);
    assert_eq!(active.background, Some(vec![slow_item()]), "its Works are the same");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_operator_stall_does_not_replace_the_reason_of_an_earlier_one() {
    let (_td, ctx) = stub_ctx().await;
    let mut plan = Plan::new("goal".to_string());
    plan.stall("no reply".to_string(), Role::Reactor).unwrap();
    ctx.store.plans().create(plan.clone()).await.unwrap();
    let answer = override_plan(&ctx, &plan, "stalled").await;
    assert_eq!(answer.stalled_reason.as_deref(), Some("no reply"));
}

fn one_work(plan: &Plan) -> Vec<domain::Work> {
    let mut work = domain::Work::new(plan.id.clone(), "Build it".to_string());
    work.acceptance_criteria = domain::AcceptanceCriteria::from_texts(vec!["it is there".to_string()]);
    vec![work]
}

async fn nothing_runs<L: LlmClient + Send + Sync + 'static>(ctx: &DaemonContext<L>) -> bool {
    ctx.implementer_tasks.lock().await.is_empty() && directors(ctx).await == 0
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_plan_abandoned_after_its_background_is_saved_gets_no_works() {
    let (_td, ctx, mut plan) = ctx_with_plan().await;
    let mut stage = llm::StageRun::new(ctx.decomposer_call(&plan.id), "decompose");
    save_background(&ctx, &mut plan, vec![slow_item()], &mut stage)
        .await
        .unwrap();
    override_plan(&ctx, &plan, "abandoned").await;
    save_and_start_works(&ctx, plan.clone(), one_work(&plan), stage).await;

    let saved = ctx.store.plans().get(&plan.id).await.unwrap();
    assert_eq!(saved.background, Some(vec![slow_item()]), "abandoned after this write");
    assert!(ctx.store.works().list().await.unwrap().is_empty());
    assert!(nothing_runs(&ctx).await);
}

/// The revival finds no Works, so it begins a new decomposition, and that one can call
/// other items background. It holds the registry while it writes the Plan.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_plan_revived_after_its_background_is_saved_gets_no_works_of_the_old_decomposition() {
    let (_td, ctx, mut plan) = ctx_with_plan().await;
    let mut stage = llm::StageRun::new(ctx.decomposer_call(&plan.id), "decompose");
    save_background(&ctx, &mut plan, vec![slow_item()], &mut stage)
        .await
        .unwrap();

    let registry = ctx.runners.lock().await;
    let old = tokio::spawn({
        let (ctx, plan) = (Arc::clone(&ctx), plan.clone());
        let works = one_work(&plan);
        async move { save_and_start_works(&ctx, plan, works, stage).await }
    });
    tokio::time::sleep(std::time::Duration::from_millis(100)).await;
    assert!(ctx.store.works().list().await.unwrap().is_empty(), "it waits");
    let mut revived = plan.clone();
    for (status, role) in [
        (PlanStatus::Stalled, Role::Director),
        (PlanStatus::Active, Role::Director),
    ] {
        let version = revived.updated_at;
        revived.override_status(status, role).unwrap();
        let kind = domain::TargetKind::Override;
        revived.updated_at = ctx
            .store
            .plans()
            .update(revived.clone(), version, role, kind)
            .await
            .unwrap();
    }
    drop(registry);

    let ended = old.await.unwrap();
    let thrown_away = "the Plan was revived during its decomposition, so the result is thrown away";
    assert_eq!(ended, runner::Ended::Broke(thrown_away.to_string()));
    assert!(ctx.store.works().list().await.unwrap().is_empty());
    assert!(nothing_runs(&ctx).await);
}

/// The Works count themselves in the snapshot between their write and their
/// start, so whoever holds its lock holds them there.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_plan_abandoned_after_its_works_are_saved_starts_none() {
    let (_td, ctx, plan) = ctx_with_plan().await;
    let (release, released) = std::sync::mpsc::channel::<()>();
    let (hold, held) = std::sync::mpsc::channel::<()>();
    let snapshot = Arc::clone(&ctx.snapshot);
    let holder = std::thread::spawn(move || {
        let _guard = snapshot.lock().unwrap();
        hold.send(()).unwrap();
        // An error is a failed test, which has to end as well.
        let _ = released.recv();
    });
    held.recv().unwrap();

    let decomposition = tokio::spawn({
        let (ctx, plan) = (Arc::clone(&ctx), plan.clone());
        async move { decompose_and_dispatch(&ctx, plan).await }
    });
    let start = std::time::Instant::now();
    while ctx.store.works().list().await.unwrap().is_empty() {
        assert!(start.elapsed() < std::time::Duration::from_secs(10), "no Works");
        tokio::time::sleep(std::time::Duration::from_millis(5)).await;
    }
    override_plan(&ctx, &plan, "abandoned").await;
    release.send(()).unwrap();
    decomposition.await.unwrap();
    holder.join().unwrap();

    assert_eq!(ctx.store.works().list().await.unwrap().len(), 1);
    assert!(nothing_runs(&ctx).await);
}
