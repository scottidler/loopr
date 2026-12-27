//! Replies of the Director that were cut off at the output limit.

use super::*;
use crate::reply::script::Script;

/// `max_restarts` is 0, so an error that asks for a restart ends the session.
#[tokio::test]
async fn cut_off_reply_makes_the_director_ask_again_without_a_restart() {
    let plan_id = PlanId::new();
    let store = FakeStore::with(vec![make_work(plan_id.clone(), "w", WorkStatus::Ready)], vec![]);
    let whole = json!([{ "action": "need_help", "reason": "whole" }]).to_string();
    // Complete, so that only the cut-off speaks against it.
    let cut = json!([{ "action": "need_help", "reason": "cut" }]).to_string();
    let config = DirectorConfig {
        max_requeries: 2,
        ..fast_config()
    };
    let spawner = Arc::new(RecordingSpawner::default());
    let llm = Script::default().cut(&cut).whole(&whole);
    let deps = make_deps(llm, store, spawner, config, Shutdown::default());

    let err = run_director(&plan_id, &deps).await.unwrap_err();
    assert!(
        matches!(&err, DirectorError::NeedHelp(reason) if reason.starts_with("whole\n")),
        "{err}"
    );
    let asked = deps.llm.asked(2);
    assert_eq!(asked.len(), 1);
    let request = asked[0].1.strip_prefix(&deps.llm.last_asked(1)).unwrap();
    assert!(
        request.contains("cut off at the limit of 20000 output tokens"),
        "{request}"
    );
}

/// The next iteration starts from the state alone.
#[tokio::test]
async fn cut_off_reply_stays_out_of_the_history_of_the_director() {
    let plan_id = PlanId::new();
    let store = FakeStore::with(vec![make_work(plan_id.clone(), "w", WorkStatus::Ready)], vec![]);
    let whole = json!([{ "action": "need_help", "reason": "stop" }]).to_string();
    let config = DirectorConfig {
        max_requeries: 1,
        ..fast_config()
    };
    let spawner = Arc::new(RecordingSpawner::default());
    let llm = Script::default().cut("[{").whole(&whole);
    let deps = make_deps(llm, store, spawner, config, Shutdown::default());

    let err = run_director(&plan_id, &deps).await.unwrap_err();
    assert!(
        matches!(&err, DirectorError::NeedHelp(reason) if reason.starts_with("stop\n")),
        "{err}"
    );
    assert_eq!(deps.llm.asked(2), deps.llm.asked(1));
}
