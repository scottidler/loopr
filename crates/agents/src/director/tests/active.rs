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
        "action": "retry_work",
        "work_id": work.id.to_string(),
        "failed_attempt": work.attempt_count,
        "start": "continue",
        "guidance": "",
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
    assert!(spawner.retry_work_calls.lock().unwrap().is_empty());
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

/// Every call fails with an error that is worth another try.
struct RateLimited {
    calls: Mutex<u32>,
    retry_after: u64,
    shutdown: Shutdown,
    /// The shutdown comes in the first call, or in the wait after it.
    in_the_call: bool,
}

impl LlmClient for RateLimited {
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
        *self.calls.lock().unwrap() += 1;
        if self.in_the_call {
            self.shutdown.request();
        } else {
            let shutdown = self.shutdown.clone();
            tokio::spawn(async move {
                tokio::time::sleep(std::time::Duration::from_millis(50)).await;
                shutdown.request();
            });
        }
        let retry_after = Some(self.retry_after);
        Err(LlmError::Retryable {
            reason: llm::RetryableReason::RateLimited { retry_after },
        })
    }
}

/// The policy would allow four more calls, and here a wait of a minute.
#[tokio::test]
async fn a_shutdown_ends_the_retries_of_a_failed_call() {
    for (in_the_call, retry_after) in [(true, 0), (false, 60)] {
        let plan_id = PlanId::new();
        let works = vec![make_work(plan_id.clone(), "wk-1", WorkStatus::Pending)];
        let shutdown = Shutdown::default();
        let llm = RateLimited {
            calls: Mutex::new(0),
            retry_after,
            shutdown: shutdown.clone(),
            in_the_call,
        };
        let spawner = Arc::new(RecordingSpawner::default());
        let deps = make_deps(llm, FakeStore::with(works, vec![]), spawner, fast_config(), shutdown);

        let run = tokio::time::timeout(std::time::Duration::from_secs(5), run_director(&plan_id, &deps));
        run.await.expect("the Director hears the shutdown").expect("it ends Ok");

        assert_eq!(*deps.llm.calls.lock().unwrap(), 1, "in the call: {in_the_call}");
    }
}
