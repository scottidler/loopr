//! An order counts only for what its pass has shown.

use super::*;

struct Passed {
    spawner: Arc<RecordingSpawner>,
    plan: Option<PlanStatus>,
    took_action: bool,
    /// The last message before each reply.
    sent: Vec<String>,
}

/// One pass, which needs all of these replies.
async fn pass(store: FakeStore, replies: &[serde_json::Value]) -> Passed {
    let spawner = Arc::new(RecordingSpawner::default());
    let llm = FakeLlm::new(replies.iter().map(ToString::to_string).collect());
    let config = DirectorConfig {
        max_requeries: 3,
        ..fast_config()
    };
    let deps = make_deps(llm, store, spawner.clone(), config, Shutdown::default());
    let outcome = DirectorSession::new(PlanId::new(), &deps.config).run_once(&deps).await;
    let took_action = matches!(outcome, Ok(DirectorIterOutcome::Continue { took_action: true }));
    assert!(outcome.is_ok(), "{outcome:?}");
    let sent = deps.llm.last_user_messages();
    assert_eq!(sent.len(), replies.len());
    Passed {
        spawner,
        plan: deps.store.plan_status(),
        took_action,
        sent,
    }
}

fn done() -> serde_json::Value {
    json!([{ "action": "done", "summary": "waiting" }])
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
        let passed = pass(store, &[json!([retry(&other)]), done()]).await;
        assert!(passed.spawner.retry_work_calls.lock().unwrap().is_empty(), "{attempt}");
        assert_eq!(
            (passed.plan, passed.took_action),
            (Some(PlanStatus::Active), false),
            "{attempt}"
        );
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
        let passed = pass(store, &[json!([retry(&now)]), done()]).await;
        assert!(passed.spawner.retry_work_calls.lock().unwrap().is_empty());
        assert_eq!((passed.plan, passed.took_action), (Some(PlanStatus::Active), false));
    }
}

/// The order names the attempt that was shown, and the Work is past it. Read as an
/// order for the last attempt, it would stall the Plan. It did fit what the model
/// was shown, so there is nothing to ask again.
#[tokio::test]
async fn a_retry_of_a_work_that_moved_on_during_the_call_is_not_carried_out() {
    let mut shown = make_work(PlanId::new(), "mine", WorkStatus::Blocked);
    shown.attempt_count = 2;
    for status in [WorkStatus::Blocked, WorkStatus::InProgress] {
        let mut now = shown.clone();
        (now.status, now.attempt_count) = (status, 3);
        let store = store_with(vec![shown.clone()]);
        store.found_by_id.lock().unwrap().push(now);
        let passed = pass(store, &[json!([retry(&shown)])]).await;
        assert!(passed.spawner.retry_work_calls.lock().unwrap().is_empty(), "{status}");
        assert_eq!(
            (passed.plan, passed.took_action),
            (Some(PlanStatus::Active), false),
            "{status}"
        );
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
    let passed = pass(store, &[json!([accept]), done()]).await;
    assert!(passed.spawner.accept_bundle_calls.lock().unwrap().is_empty() && !passed.took_action);

    let store = store_with(vec![make_work(PlanId::new(), "mine", WorkStatus::Pending)]);
    let assign = json!({ "action": "assign_work", "work_id": WorkId::new().to_string() });
    let passed = pass(store, &[json!([assign]), done()]).await;
    assert!(passed.spawner.assign_work_calls.lock().unwrap().is_empty() && !passed.took_action);
}

fn blocked_after(attempt: u32) -> Work {
    let mut work = make_work(PlanId::new(), "mine", WorkStatus::Blocked);
    work.attempt_count = attempt;
    work
}

/// What the paid run found: the model reads the field as the number of the
/// attempt that it orders.
#[tokio::test]
async fn a_retry_that_names_the_next_attempt_is_asked_for_again() {
    let work = blocked_after(1);
    let mut next = retry(&work);
    next["failed_attempt"] = json!(2);
    let passed = pass(store_with(vec![work.clone()]), &[json!([next]), json!([retry(&work)])]).await;
    let told = format!(
        "- `retry_work`: `failed_attempt` is 2, and the state shows {} as Blocked after attempt 1.\n",
        work.id
    );
    assert!(passed.sent[1].contains(&told), "{}", passed.sent[1]);
    let calls = passed.spawner.retry_work_calls.lock().unwrap();
    let calls: Vec<_> = calls.iter().map(|(id, attempt, _)| (id, *attempt)).collect();
    assert_eq!(calls, [(&work.id, 1)]);
}

#[tokio::test]
async fn every_order_that_does_not_fit_is_named() {
    let work = make_work(PlanId::new(), "mine", WorkStatus::InProgress);
    let orders = json!([
        { "action": "accept_bundle", "bundle_id": "bd-none" },
        { "action": "assign_work", "work_id": "wk-none\n- FORGED" },
        { "action": "retry_work", "work_id": "wk-none", "failed_attempt": 1, "start": "clean", "guidance": "" },
        retry(&work),
    ]);
    let passed = pass(store_with(vec![work.clone()]), &[orders, done()]).await;
    let told = format!(
        "does not fit the state above:\n\
         - `accept_bundle`: the state shows no Bundle `bd-none`.\n\
         - `assign_work`: the state shows no Work `wk-none\\n- FORGED`.\n\
         - `retry_work`: the state shows no Work `wk-none`.\n\
         - `retry_work`: the state shows {} as InProgress, and only a Blocked Work can be retried.\n",
        work.id
    );
    assert!(passed.sent[1].contains(&told), "{}", passed.sent[1]);
}

/// The next reply holds the good orders again, so one that was carried out would
/// be ordered twice. A stop waits too.
#[tokio::test]
async fn nothing_of_a_reply_that_does_not_fit_is_carried_out() {
    let work = blocked_after(1);
    let bundle = make_bundle(work.id.clone(), BundleStatus::Reviewed);
    let accept = json!({ "action": "accept_bundle", "bundle_id": bundle.id.to_string() });
    let stop = json!({ "action": "need_help", "reason": "stuck" });
    let mut wrong = retry(&work);
    wrong["failed_attempt"] = json!(2);
    let store = FakeStore::with_plan(vec![work.clone()], vec![bundle.clone()], Plan::new("mine".to_string()));
    let replies = [json!([accept, stop, wrong]), json!([accept, retry(&work)])];
    let passed = pass(store, &replies).await;
    assert_eq!(*passed.spawner.accept_bundle_calls.lock().unwrap(), [bundle.id]);
    assert_eq!(passed.spawner.retry_work_calls.lock().unwrap().len(), 1);
    assert_eq!(passed.plan, Some(PlanStatus::Active));
}

/// Like replies that cannot be read: three per pass, and three passes in a row.
#[tokio::test]
async fn orders_that_never_fit_end_the_director() {
    let work = blocked_after(1);
    let mut wrong = retry(&work);
    wrong["failed_attempt"] = json!(2);
    let llm = FakeLlm::new(vec![json!([wrong]).to_string(); 9]);
    let config = DirectorConfig {
        max_requeries: 3,
        ..fast_config()
    };
    let spawner = Arc::new(RecordingSpawner::default());
    let deps = make_deps(
        llm,
        store_with(vec![work]),
        spawner.clone(),
        config,
        Shutdown::default(),
    );
    let ended = run_director(&PlanId::new(), &deps).await;
    let Err(DirectorError::Lifeguard(reason)) = ended else {
        panic!("{ended:?}");
    };
    assert!(
        reason.contains("no usable reply") && reason.contains("`failed_attempt` is 2"),
        "{reason}"
    );
    assert_eq!(deps.llm.calls(), 9);
    assert!(spawner.retry_work_calls.lock().unwrap().is_empty());
}
