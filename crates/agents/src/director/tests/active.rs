//! What a Director does on a Plan that somebody else stalled, and when the
//! daemon shuts down in the middle of a call.

use super::*;

/// Stalls the Plan of the store it shares, and then answers.
struct StalledDuringTheCall {
    plan: Arc<Mutex<Option<Plan>>>,
    reply: String,
}

impl LlmClient for StalledDuringTheCall {
    async fn complete_with_tool(
        &self,
        _system: &str,
        _user: &str,
        _tool: LlmToolSchema,
        _model: Option<&str>,
    ) -> Result<(ToolCall, Usage), LlmError> {
        panic!("the Director uses no tool")
    }

    async fn complete_free(
        &self,
        _system: &str,
        _messages: &[Message],
        _model: Option<&str>,
    ) -> Result<(String, Usage), LlmError> {
        *self.plan.lock().unwrap() = Some(stalled());
        Ok((self.reply.clone(), Usage::default()))
    }
}

fn stalled() -> Plan {
    let mut plan = Plan::new("goal".to_string());
    plan.stall("the operator stalled it".to_string(), domain::Role::Director)
        .unwrap();
    plan
}

fn retry(work: &Work) -> String {
    json!([{
        "action": "override_work",
        "work_id": work.id.to_string(),
        "target_status": "Ready",
        "reason": "retry",
    }])
    .to_string()
}

/// `Integrated` is what the sweep would give an order for.
#[tokio::test]
async fn a_pass_on_a_stalled_plan_does_nothing() {
    let plan_id = PlanId::new();
    let works = vec![make_work(plan_id.clone(), "wk-1", WorkStatus::Integrated)];
    let store = FakeStore::with_plan(works, vec![], stalled());
    let spawner = Arc::new(RecordingSpawner::default());
    let deps = make_deps(
        FakeLlm::never_called(),
        store,
        spawner.clone(),
        fast_config(),
        Shutdown::default(),
    );

    run_director(&plan_id, &deps).await.expect("the run ends");

    assert!(spawner.override_work_calls.lock().unwrap().is_empty());
}

#[tokio::test]
async fn a_reply_to_a_plan_stalled_during_the_call_is_not_carried_out() {
    let plan_id = PlanId::new();
    let work = make_work(plan_id.clone(), "wk-1", WorkStatus::Blocked);
    let llm = StalledDuringTheCall {
        plan: Arc::default(),
        reply: retry(&work),
    };
    let store = FakeStore {
        plan: Arc::clone(&llm.plan),
        ..FakeStore::with(vec![work], vec![])
    };
    let note = OperatorNote::new(plan_id.clone(), "me".to_string(), "wait".to_string());
    store.notes.lock().unwrap().push(note);
    let spawner = Arc::new(RecordingSpawner::default());
    let deps = make_deps(llm, store, spawner.clone(), fast_config(), Shutdown::default());

    let mut session = DirectorSession::new(plan_id, &deps.config);
    let outcome = session.run_once(&deps).await.expect("the pass ends");

    assert_eq!(outcome, DirectorIterOutcome::PlanInactive);
    assert!(spawner.override_work_calls.lock().unwrap().is_empty());
    assert!(
        deps.store.notes.lock().unwrap()[0].is_unread(),
        "nobody acted on the note"
    );
}

/// The first reply cannot be parsed, so the same pass would ask again.
#[tokio::test]
async fn a_shutdown_during_a_call_ends_the_director_after_that_call() {
    let done = json!([{"action": "done", "summary": "ok"}]).to_string();
    for reply in [done, "not json".to_string()] {
        let plan_id = PlanId::new();
        let works = vec![make_work(plan_id.clone(), "wk-1", WorkStatus::Pending)];
        let shutdown = Shutdown::default();
        let llm = FakeLlm::repeating(reply.clone()).with_shutdown_after(shutdown.clone(), 1);
        let mut config = fast_config();
        config.max_requeries = 3;
        config.idle_interval_secs = 3600;
        let spawner = Arc::new(RecordingSpawner::default());
        let deps = make_deps(llm, FakeStore::with(works, vec![]), spawner, config, shutdown);

        let run = tokio::time::timeout(std::time::Duration::from_secs(5), run_director(&plan_id, &deps));
        run.await.expect("the Director hears the shutdown").expect("it ends Ok");

        assert_eq!(deps.llm.calls(), 1, "after {reply:?}");
    }
}
