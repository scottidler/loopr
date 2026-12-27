//! Which passes of the Director go without a model call. The real context
//! builder renders the state, because the rule compares what it renders.

use super::*;
use crate::director::DirectorMode;
use context::InlineContextBuilder;

type Deps = DirectorDeps<FakeLlm, FakeStore, InlineContextBuilder, Arc<RecordingSpawner>>;

fn deps_with(llm: FakeLlm, store: FakeStore, config: DirectorConfig) -> Deps {
    DirectorDeps {
        llm,
        store,
        context: InlineContextBuilder::new(),
        spawner: Arc::new(RecordingSpawner::default()),
        config,
        target: std::path::PathBuf::from("/no/target"),
        shutdown: Shutdown::default(),
        operator_notify: Arc::new(Notify::new()),
        director_statuses: Default::default(),
    }
}

fn done() -> String {
    json!([{ "action": "done", "summary": "waiting" }]).to_string()
}

struct Passes {
    plan_id: PlanId,
    session: DirectorSession,
    deps: Deps,
}

impl Passes {
    fn new(llm: FakeLlm, works: &[WorkStatus], config: DirectorConfig) -> Self {
        let plan_id = PlanId::new();
        let works = works.iter().map(|s| make_work(plan_id.clone(), "w", *s)).collect();
        Self {
            session: DirectorSession::new(plan_id.clone(), &config),
            deps: deps_with(llm, FakeStore::with(works, vec![]), config),
            plan_id,
        }
    }

    fn done_on(works: &[WorkStatus]) -> Self {
        Self::new(FakeLlm::repeating(done()), works, fast_config())
    }

    fn add_bundle(&self, status: BundleStatus) {
        let work_id = self.deps.store.works.lock().unwrap()[0].id.clone();
        self.deps
            .store
            .bundles
            .lock()
            .unwrap()
            .push(make_bundle(work_id, status));
    }

    /// Run `passes` passes and return how many of them called the model.
    async fn calls_in(&mut self, passes: u32) -> u32 {
        let before = self.deps.llm.calls();
        for _ in 0..passes {
            self.session.run_once(&self.deps).await.expect("pass");
        }
        self.deps.llm.calls() - before
    }
}

#[tokio::test]
async fn a_hundred_passes_on_one_running_work_make_six_calls() {
    let mut passes = Passes::done_on(&[WorkStatus::InProgress]);
    let mut called_on = Vec::new();
    for pass in 1..=100 {
        if passes.calls_in(1).await == 1 {
            called_on.push(pass);
        }
    }
    assert_eq!(called_on, [1, 20, 39, 58, 77, 96]);
    assert_eq!(passes.session.history.len(), 12, "a skipped call leaves no turn");

    let statuses = passes.deps.director_statuses.read().unwrap();
    let status = &statuses[&passes.plan_id];
    assert_eq!(status.iteration, 100);
    assert_eq!(status.last_action_kind.as_deref(), Some("done"));
}

#[tokio::test]
async fn skipped_calls_count_for_the_limit_on_passes() {
    let config = DirectorConfig {
        max_iterations: 10,
        ..fast_config()
    };
    let Passes { plan_id, deps, .. } = Passes::new(FakeLlm::repeating(done()), &[WorkStatus::InProgress], config);
    let err = run_director(&plan_id, &deps).await.unwrap_err();
    assert!(
        matches!(&err, DirectorError::NeedHelp(reason) if reason.contains("max_iterations reached (10 iterations)")),
        "{err}"
    );
    assert_eq!(deps.llm.calls(), 1);
}

#[tokio::test]
async fn calls_are_skipped_only_while_something_runs() {
    use WorkStatus::*;
    for (works, calls) in [
        (vec![InProgress], 1),
        (vec![InReview], 1),
        (vec![InProgress, Pending, Done], 1),
        (vec![Pending], 5),
        (vec![Pending, Done], 5),
        (vec![InProgress, Blocked], 5),
        (vec![InProgress, Ready], 5),
    ] {
        assert_eq!(Passes::done_on(&works).calls_in(5).await, calls, "{works:?}");
    }
}

#[tokio::test]
async fn a_bundle_on_its_way_is_waited_for_and_a_reviewed_one_is_not() {
    use BundleStatus::*;
    for (bundles, calls) in [
        (vec![Proposed], 1),
        (vec![Triaged], 1),
        (vec![Accepted], 1),
        (vec![Integrating], 1),
        (vec![Rejected], 5),
        (vec![Reviewed], 5),
        (vec![Integrating, Reviewed], 5),
    ] {
        // `Pending` alone asks on every pass, so only the Bundles decide.
        let mut passes = Passes::done_on(&[WorkStatus::Pending]);
        for bundle in &bundles {
            passes.add_bundle(*bundle);
        }
        assert_eq!(passes.calls_in(5).await, calls, "{bundles:?}");
    }
}

/// `compute_state_hash` sees neither of the two.
#[tokio::test]
async fn a_new_attempt_or_a_new_mode_is_shown_to_the_model() {
    let mut passes = Passes::done_on(&[WorkStatus::InProgress]);
    assert_eq!(passes.calls_in(3).await, 1);

    passes.deps.store.works.lock().unwrap()[0].attempt_count += 1;
    assert_eq!(passes.calls_in(3).await, 1);

    passes.session.current_mode = DirectorMode::Conservative;
    assert_eq!(passes.calls_in(3).await, 1);
    let asked = passes.deps.llm.last_user_messages();
    assert!(asked[2].contains("**Director mode:** Conservative"), "{}", asked[2]);
}

#[tokio::test]
async fn an_operator_note_is_shown_on_the_next_pass() {
    let mut passes = Passes::done_on(&[WorkStatus::InProgress]);
    assert_eq!(passes.calls_in(3).await, 1);

    let note = OperatorNote::new(
        passes.plan_id.clone(),
        "op".to_string(),
        "look at the tests".to_string(),
    );
    passes.deps.store.notes.lock().unwrap().push(note);
    assert_eq!(passes.calls_in(1).await, 1);
    let asked = passes.deps.llm.last_user_messages();
    assert!(asked[1].contains("look at the tests"), "{}", asked[1]);
}

/// A note that could not be marked as read renders the same text again.
#[test]
fn a_note_that_stays_unread_keeps_the_calls_coming() {
    let assembled = AssembledContext {
        system_prompt: String::new(),
        messages: vec![Message::user("state")],
        token_estimate: 0,
    };
    let mut state = CtxDirectorState {
        works: vec![context::WorkLine {
            id: "wk-1".to_string(),
            title: "w".to_string(),
            status: "InProgress".to_string(),
            attempt_count: 1,
        }],
        ..Default::default()
    };
    let answer = parse_director_actions(&done()).unwrap();
    let mut skip = crate::director::skip::CallSkip::default();
    skip.answered(&assembled, &answer);
    assert!(skip.decide(&state, &assembled));
    state.operator_notes = vec!["look".to_string()];
    assert!(!skip.decide(&state, &assembled));
}

/// Only exactly one `done` lets the next call be skipped.
#[tokio::test]
async fn any_other_answer_is_followed_by_a_call() {
    let assign = json!([{ "action": "assign_work", "work_id": "wk-none" }]).to_string();
    let two = json!([{ "action": "done", "summary": "a" }, { "action": "done", "summary": "b" }]).to_string();
    let with_a_dropped_order = format!("{}\nand\n{assign}", done());
    for answer in [
        assign,
        two,
        with_a_dropped_order,
        "[]".to_string(),
        "not json".to_string(),
    ] {
        let llm = FakeLlm::repeating(answer.clone());
        let mut passes = Passes::new(llm, &[WorkStatus::InProgress], fast_config());
        assert_eq!(passes.calls_in(2).await, 2, "{answer}");
    }
}

/// A call without a usable answer must not leave the `done` before it behind:
/// the state can be back to what that `done` answered.
#[tokio::test]
async fn an_unusable_answer_forgets_the_done_before_it() {
    let llm = FakeLlm::new(vec![done(), "not json".to_string(), done()]);
    let mut passes = Passes::new(llm, &[WorkStatus::InProgress], fast_config());
    let set_attempt = |passes: &Passes, n| passes.deps.store.works.lock().unwrap()[0].attempt_count = n;
    set_attempt(&passes, 1);
    assert_eq!(passes.calls_in(1).await, 1);
    set_attempt(&passes, 2);
    assert_eq!(passes.calls_in(1).await, 1);
    set_attempt(&passes, 1);
    assert_eq!(passes.calls_in(1).await, 1);
}

/// The pattern tracker has to see an order repeated that changes nothing, also
/// while another agent runs.
#[tokio::test]
async fn an_order_without_effect_still_ends_in_conservative_mode() {
    let mut passes = Passes::done_on(&[WorkStatus::InProgress]);
    let work_id = passes.deps.store.works.lock().unwrap()[0].id.to_string();
    let order = json!([{
        "action": "assign_work", "work_id": work_id
    }]);
    passes.deps.llm = FakeLlm::repeating(order.to_string());

    assert_eq!(passes.calls_in(3).await, 3);
    assert_eq!(passes.session.current_mode, DirectorMode::Conservative);
    assert_eq!(passes.deps.spawner.assign_work_calls.lock().unwrap().len(), 3);
}

#[tokio::test]
async fn a_blocked_work_answered_with_done_still_stalls_the_plan() {
    let mut plan = Plan::new("blocked".into());
    plan.status = PlanStatus::Active;
    let plan_id = plan.id.clone();
    let works = [WorkStatus::Blocked, WorkStatus::InProgress];
    let works = works.map(|s| make_work(plan_id.clone(), "w", s)).to_vec();
    let store = FakeStore::with_plan(works, vec![], plan);
    let config = DirectorConfig {
        max_iterations: 50,
        ..fast_config()
    };
    let deps = deps_with(FakeLlm::repeating(done()), store, config);

    let err = run_director(&plan_id, &deps).await.unwrap_err();
    assert!(
        matches!(&err, DirectorError::NeedHelp(reason) if reason.contains("NeedsOperator timeout")),
        "{err}"
    );
    assert_eq!(deps.store.plan_status(), Some(PlanStatus::Stalled));
    let passes = deps.director_statuses.read().unwrap()[&plan_id].iteration + 1;
    assert_eq!(deps.llm.calls(), passes, "a Blocked Work is shown on every pass");
}
