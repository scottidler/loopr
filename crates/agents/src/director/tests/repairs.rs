//! When the running Director gives up the repair of an audit instead of ordering another
//! attempt or stalling the Plan.

use super::*;
use domain::FailureCause;

type Deps = DirectorDeps<FakeLlm, FakeStore, StubContextBuilder, Arc<RecordingSpawner>>;

/// The repair of an audit, Blocked after `attempts` with this cause.
fn repair(attempts: u32, cause: FailureCause) -> Work {
    let mut work = make_work(PlanId::new(), "repair it", WorkStatus::Blocked);
    work.fixes_audit = Some(domain::AuditId::new());
    work.attempt_count = attempts;
    work.blocked_cause = Some(cause);
    work
}

/// One pass over `works` and one that is done, with this answer of the model.
async fn one_pass(
    works: Vec<Work>,
    order: serde_json::Value,
    gives_up: Result<bool, String>,
) -> (Deps, Result<DirectorIterOutcome, DirectorError>) {
    let mut all = vec![make_work(PlanId::new(), "of the plan", WorkStatus::Done)];
    all.extend(works);
    let spawner = Arc::new(RecordingSpawner::default());
    *spawner.gives_up.lock().unwrap() = Some(gives_up);
    let deps = make_deps(
        FakeLlm::new(vec![json!([order]).to_string()]),
        FakeStore::with_plan(all, vec![], Plan::new("goal".to_string())),
        spawner,
        fast_config(),
        Shutdown::default(),
    );
    let outcome = DirectorSession::new(PlanId::new(), &deps.config).run_once(&deps).await;
    (deps, outcome)
}

fn given_up(deps: &Deps) -> Vec<(WorkId, GivenUp)> {
    deps.spawner.given_up.lock().unwrap().clone()
}

fn waits() -> serde_json::Value {
    json!({ "action": "done", "summary": "waiting" })
}

fn asks_for_help() -> serde_json::Value {
    json!({ "action": "need_help", "reason": "I do not know the findings" })
}

#[tokio::test]
async fn each_pass_begins_with_the_repairs_that_are_over() {
    let over = repair(3, FailureCause::ChangesRequested);
    let id = over.id.clone();
    let (deps, outcome) = one_pass(vec![over], waits(), Ok(true)).await;
    assert!(outcome.is_ok(), "{outcome:?}");
    assert_eq!(given_up(&deps), [(id, GivenUp::AttemptsUsedUp(3))]);

    for left_alone in [
        repair(2, FailureCause::ChangesRequested),
        repair(3, FailureCause::environment("make")),
    ] {
        let (deps, _) = one_pass(vec![left_alone], waits(), Ok(true)).await;
        assert_eq!(given_up(&deps), []);
    }
}

/// It is paid for nothing, and could order what may not be ordered.
#[tokio::test]
async fn a_repair_that_could_not_be_given_up_ends_the_pass_before_the_model_is_asked() {
    let over = repair(3, FailureCause::ChangesRequested);
    let (deps, outcome) = one_pass(vec![over], waits(), Err("the disk is full".to_string())).await;
    let error = outcome.unwrap_err().to_string();
    assert!(error.contains("could not be given up: the disk is full"), "{error}");
    assert_eq!(
        (deps.llm.calls(), deps.store.plan_status()),
        (0, Some(PlanStatus::Active))
    );
}

#[tokio::test]
async fn a_call_for_help_gives_up_the_repair_when_nothing_else_is_open() {
    let blocked = repair(1, FailureCause::ChangesRequested);
    let id = blocked.id.clone();
    let (deps, outcome) = one_pass(vec![blocked], asks_for_help(), Ok(true)).await;
    assert_eq!(outcome.unwrap(), DirectorIterOutcome::GoalDone);
    let why = GivenUp::DirectorAskedForHelp("I do not know the findings".to_string());
    assert_eq!(given_up(&deps), [(id, why)]);
    assert_eq!(deps.store.plan_status(), Some(PlanStatus::Active), "no stall");
}

/// The Plan stalls with the words of the Director, as for every other Work.
#[tokio::test]
async fn a_call_for_help_stalls_the_plan_in_every_other_case() {
    let mut running = repair(1, FailureCause::ChangesRequested);
    running.status = WorkStatus::InProgress;
    let other = make_work(PlanId::new(), "another", WorkStatus::InReview);
    let blocked = || repair(1, FailureCause::ChangesRequested);
    for (works, moved_on) in [
        (vec![running], false),
        (vec![blocked(), other], false),
        (vec![repair(1, FailureCause::LlmError)], false),
        (vec![blocked()], true),
    ] {
        let (deps, outcome) = one_pass(works, asks_for_help(), Ok(!moved_on)).await;
        assert!(matches!(outcome, Err(DirectorError::NeedHelp(_))), "{outcome:?}");
        assert_eq!(given_up(&deps).len(), usize::from(moved_on));
        let reason = deps.store.stalled_reason().unwrap();
        assert!(reason.contains("I do not know the findings"), "{reason}");
    }
}

/// Its attempt ended after the pass had looked for such Works, so the model saw it Blocked
/// and orders what it may not order.
#[tokio::test]
async fn a_retry_of_a_repair_that_is_over_gives_it_up() {
    let mut running = repair(1, FailureCause::AskedForHelp);
    let order = json!({
        "action": "retry_work", "work_id": running.id.to_string(), "failed_attempt": 1, "start": "clean", "guidance": ""
    });
    let ended = running.clone();
    // The pass begins with a list from before the end of the attempt.
    running.blocked_cause = Some(FailureCause::ChangesRequested);
    let store = FakeStore::with_plan(vec![running], vec![], Plan::new("goal".to_string()));
    store.found_by_id.lock().unwrap().push(ended.clone());
    let deps = make_deps(
        FakeLlm::new(vec![json!([order]).to_string()]),
        store,
        Arc::new(RecordingSpawner::default()),
        fast_config(),
        Shutdown::default(),
    );
    let outcome = DirectorSession::new(PlanId::new(), &deps.config).run_once(&deps).await;
    assert_eq!(outcome.unwrap(), DirectorIterOutcome::Continue { took_action: true });
    assert_eq!(given_up(&deps), [(ended.id, GivenUp::ImplementerAskedForHelp)]);
    assert!(deps.spawner.retry_work_calls.lock().unwrap().is_empty());
    assert_eq!(deps.store.plan_status(), Some(PlanStatus::Active));
}
