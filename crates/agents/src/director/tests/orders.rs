//! An order counts only for what its pass has shown.

use super::*;

async fn pass(store: FakeStore, order: serde_json::Value) -> (Arc<RecordingSpawner>, Option<PlanStatus>, bool) {
    let spawner = Arc::new(RecordingSpawner::default());
    let llm = FakeLlm::new(vec![json!([order]).to_string()]);
    let deps = make_deps(llm, store, spawner.clone(), fast_config(), Shutdown::default());
    let outcome = DirectorSession::new(PlanId::new(), &deps.config).run_once(&deps).await;
    let took_action = matches!(outcome, Ok(DirectorIterOutcome::Continue { took_action: true }));
    assert!(outcome.is_ok(), "{outcome:?}");
    (spawner, deps.store.plan_status(), took_action)
}

fn store_with(works: Vec<Work>) -> FakeStore {
    FakeStore::with_plan(works, vec![], Plan::new("mine".to_string()))
}

fn retry(work: &Work) -> serde_json::Value {
    json!({
        "action": "retry_work", "work_id": work.id.to_string(), "failed_attempt": work.attempt_count, "start": "clean",
        "guidance": "Start over."
    })
}

/// The refusal of an exhausted Work would stall the wrong Plan too.
#[tokio::test]
async fn a_retry_of_a_work_of_another_plan_is_not_carried_out() {
    let mine = make_work(PlanId::new(), "mine", WorkStatus::Blocked);
    for attempt in [1, 3] {
        let mut other = make_work(PlanId::new(), "other", WorkStatus::Blocked);
        other.attempt_count = attempt;
        let store = store_with(vec![mine.clone()]);
        store.found_by_id.lock().unwrap().push(other.clone());
        let (spawner, status, took_action) = pass(store, retry(&other)).await;
        assert!(spawner.retry_work_calls.lock().unwrap().is_empty(), "{attempt}");
        assert_eq!((status, took_action), (Some(PlanStatus::Active), false), "{attempt}");
    }
}

/// The model answers with the number of an attempt that it was not shown: the one
/// that has failed since.
#[tokio::test]
async fn a_retry_of_an_attempt_that_failed_during_the_call_is_not_carried_out() {
    let mut shown = make_work(PlanId::new(), "mine", WorkStatus::Blocked);
    shown.attempt_count = 1;
    let mut now = shown.clone();
    now.attempt_count = 2;
    for (status, attempt_count) in [(WorkStatus::Blocked, 1), (WorkStatus::InProgress, 2)] {
        (shown.status, shown.attempt_count) = (status, attempt_count);
        let store = store_with(vec![shown.clone()]);
        store.found_by_id.lock().unwrap().push(now.clone());
        let (spawner, status, took_action) = pass(store, retry(&now)).await;
        assert!(spawner.retry_work_calls.lock().unwrap().is_empty());
        assert_eq!((status, took_action), (Some(PlanStatus::Active), false));
    }
}

/// The order names the attempt that was shown, and the Work is past it. Read as an
/// order for the last attempt, it would stall the Plan.
#[tokio::test]
async fn a_retry_of_a_work_that_moved_on_during_the_call_is_not_carried_out() {
    let mut shown = make_work(PlanId::new(), "mine", WorkStatus::Blocked);
    shown.attempt_count = 2;
    for status in [WorkStatus::Blocked, WorkStatus::InProgress] {
        let mut now = shown.clone();
        (now.status, now.attempt_count) = (status, 3);
        let store = store_with(vec![shown.clone()]);
        store.found_by_id.lock().unwrap().push(now);
        let (spawner, plan, took_action) = pass(store, retry(&shown)).await;
        assert!(spawner.retry_work_calls.lock().unwrap().is_empty(), "{status}");
        assert_eq!((plan, took_action), (Some(PlanStatus::Active), false), "{status}");
    }
}

#[tokio::test]
async fn an_order_names_the_plan_that_it_comes_from() {
    let mut work = make_work(PlanId::new(), "mine", WorkStatus::Blocked);
    work.attempt_count = 1;
    let plan_id = PlanId::new();
    let spawner = Arc::new(RecordingSpawner::default());
    let llm = FakeLlm::new(vec![json!([retry(&work)]).to_string()]);
    let deps = make_deps(
        llm,
        store_with(vec![work.clone()]),
        spawner.clone(),
        fast_config(),
        Shutdown::default(),
    );
    let mut session = DirectorSession::new(plan_id.clone(), &deps.config);
    session.run_once(&deps).await.unwrap();
    let calls = spawner.retry_work_calls.lock().unwrap();
    assert_eq!((calls.len(), &calls[0].0), (1, &work.id));
    assert_eq!(*spawner.ordered_by.lock().unwrap(), [plan_id]);
}

#[tokio::test]
async fn a_bundle_or_a_work_of_another_plan_is_not_accepted_or_assigned() {
    let store = store_with(vec![make_work(PlanId::new(), "mine", WorkStatus::Pending)]);
    let accept = json!({ "action": "accept_bundle", "bundle_id": BundleId::new().to_string() });
    let (spawner, _, took_action) = pass(store, accept).await;
    assert!(spawner.accept_bundle_calls.lock().unwrap().is_empty() && !took_action);

    let store = store_with(vec![make_work(PlanId::new(), "mine", WorkStatus::Pending)]);
    let assign = json!({ "action": "assign_work", "work_id": WorkId::new().to_string() });
    let (spawner, _, took_action) = pass(store, assign).await;
    assert!(spawner.assign_work_calls.lock().unwrap().is_empty() && !took_action);
}
