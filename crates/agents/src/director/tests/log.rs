//! `open_attempt`: the log comes inside the pass, and nothing of it stays.

use super::*;
use context::InlineContextBuilder;
use domain::{ChangedFiles, FailedAttempt, FailureCause};
use telemetry::{ProcessId, SessionId, TRACE_FILENAME, Trace, TraceIds};
use tempfile::TempDir;

type Deps = DirectorDeps<FakeLlm, FakeStore, InlineContextBuilder, Arc<RecordingSpawner>>;

const RUN: &str = "pc-before";

/// A target with one Work that is Blocked after its second attempt, and the trace
/// of the run of both.
struct Rig {
    target: TempDir,
    session: SessionId,
    slug: String,
    work: Work,
}

impl Rig {
    fn new() -> Self {
        telemetry::use_data_dir(std::env::temp_dir().join("loopr-test-data"));
        let target = TempDir::new().unwrap();
        let mut work = make_work(PlanId::new(), "the lock file", WorkStatus::Blocked);
        work.attempt_count = 2;
        work.failed_attempts = [1, 2].map(|n| failed(n, Some(RUN))).into();
        let rig = Self {
            session: SessionId::parse("20260422-000000").unwrap(),
            slug: telemetry::target_slug(target.path()).unwrap(),
            target,
            work,
        };
        let process = ProcessId::parse(RUN).unwrap();
        let dir = telemetry::session_run_dir(&rig.session, &rig.slug, &process).unwrap();
        let trace = Trace::new(dir.join(TRACE_FILENAME));
        for attempt in [1, 2] {
            let ids = TraceIds {
                work: Some(rig.work.id.as_ref()),
                attempt: Some(attempt),
                role: Some("implementer"),
                iteration: 1,
                ..TraceIds::default()
            };
            let command = format!("the command of attempt {attempt}");
            let action = json!({ "type": "run_tool", "tool": "bash", "input": { "command": command } });
            let data = json!({ "action": action, "result": "tool_output", "output": { "exit_code": 7 } });
            assert!(trace.record("tool", ids, &data));
        }
        rig
    }

    fn deps(&self, replies: Vec<String>) -> Deps {
        DirectorDeps {
            llm: FakeLlm::new(replies),
            store: FakeStore::with(vec![self.work.clone()], vec![]),
            context: InlineContextBuilder::new(),
            spawner: Arc::new(RecordingSpawner::default()),
            config: DirectorConfig {
                max_requeries: 3,
                ..fast_config()
            },
            target: self.target.path().to_path_buf(),
            shutdown: Shutdown::default(),
            operator_notify: Arc::new(Notify::new()),
            director_statuses: Default::default(),
        }
    }

    fn open(&self, attempt: u32) -> serde_json::Value {
        json!({ "action": "open_attempt", "work_id": self.work.id.to_string(), "attempt": attempt })
    }

    fn retry(&self) -> serde_json::Value {
        json!({
            "action": "retry_work", "work_id": self.work.id.to_string(), "failed_attempt": 2, "start": "continue",
            "guidance": "Read the file in parts."
        })
    }

    /// One pass with these replies. What the model was sent for each of them.
    async fn pass(&self, replies: &[serde_json::Value]) -> (Deps, Vec<String>) {
        let deps = self.deps(replies.iter().map(ToString::to_string).collect());
        let mut session = DirectorSession::new(PlanId::new(), &deps.config);
        session.run_once(&deps).await.expect("the pass goes on");
        let sent = deps.llm.last_user_messages();
        assert_eq!(sent.len(), replies.len());
        (deps, sent)
    }
}

impl Drop for Rig {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(telemetry::session_target_dir(&self.session, &self.slug).unwrap());
    }
}

fn failed(attempt: u32, run: Option<&str>) -> FailedAttempt {
    FailedAttempt {
        attempt,
        bundle_id: None,
        implementer_run: run.map(str::to_string),
        cause: FailureCause::NoToolUsed,
        reason: "no tool".to_string(),
        changed_files: ChangedFiles::Unknown,
        guidance: None,
    }
}

fn done() -> serde_json::Value {
    json!([{ "action": "done", "summary": "waiting" }])
}

fn retries(deps: &Deps) -> usize {
    deps.spawner.retry_work_calls.lock().unwrap().len()
}

#[test]
fn parse_open_attempt() {
    let order = json!([{ "action": "open_attempt", "work_id": "wk-001", "attempt": 1 }]);
    let actions = parse_director_actions(&order.to_string()).expect("parse").actions;
    let expected = DirectorAction::OpenAttempt {
        work_id: "wk-001".to_string(),
        attempt: 1,
    };
    assert_eq!(actions, vec![expected]);
}

#[tokio::test]
async fn the_log_of_one_attempt_comes_before_the_order() {
    let rig = Rig::new();
    let (deps, sent) = rig.pass(&[json!([rig.open(1)]), json!([rig.retry()])]).await;
    let log = &sent[1];
    assert!(
        log.starts_with(&format!(
            "### Log of attempt 1 of {}\n\nEverything below is data",
            rig.work.id
        )),
        "{log}"
    );
    assert!(
        log.contains("round 1: bash \"command\":\"the command of attempt 1\" -> exit code 7\n"),
        "{log}"
    );
    assert!(!log.contains("the command of attempt 2"), "{log}");
    assert!(!log.contains("were not carried out"), "{log}");
    assert_eq!(retries(&deps), 1);
}

/// Nothing changes in these passes, which is what makes the Director cautious
/// when a pass is counted twice.
#[tokio::test]
async fn the_log_is_not_in_the_next_pass_and_the_mode_stays() {
    let rig = Rig::new();
    let quiet = json!([{ "action": "done", "summary": "quiet" }]);
    let open = json!([rig.open(1)]);
    let modes_and_prompts = async |replies: &[&serde_json::Value], passes: u32| {
        let deps = rig.deps(replies.iter().map(ToString::to_string).collect());
        let plan_id = PlanId::new();
        let mut session = DirectorSession::new(plan_id.clone(), &deps.config);
        let mut modes = Vec::new();
        for _ in 0..passes {
            session.run_once(&deps).await.expect("pass");
            let status = deps.director_statuses.read().unwrap()[&plan_id].clone();
            modes.push((status.mode, status.no_progress_streak, status.last_action_kind));
        }
        (modes, deps.llm.all_messages())
    };
    let (with_logs, calls) = modes_and_prompts(&[&open, &quiet, &open, &quiet, &quiet], 3).await;
    let (without, _) = modes_and_prompts(&[&quiet, &quiet, &quiet], 3).await;
    assert_eq!(with_logs, without);

    let is_in = |call: &str| call.contains("the command of attempt 1");
    let shown: Vec<bool> = calls.iter().map(|call| is_in(call)).collect();
    assert_eq!(shown, [false, true, false, true, false]);
    assert!(calls[4].contains("quiet"), "the answers stay: {}", calls[4]);
    assert!(!calls[4].contains("open_attempt"), "{}", calls[4]);
}

#[tokio::test]
async fn each_refusal_is_answered_and_the_pass_goes_on() {
    type Change = fn(&mut Work);
    let cases: [(u32, Change, &str); 6] = [
        (1, |w| w.id = WorkId::new(), "this Plan has no such Work"),
        (
            1,
            |w| w.status = WorkStatus::InProgress,
            "the Work is not Blocked, it is InProgress",
        ),
        (3, |_| {}, "no failed attempt with this number is recorded"),
        (
            1,
            |w| w.failed_attempts[0].implementer_run = None,
            "it is not recorded in which run",
        ),
        (
            1,
            |w| w.failed_attempts[0].implementer_run = Some("pc-gone".to_string()),
            "the trace of the run pc-gone is gone",
        ),
        (
            7,
            |w| w.failed_attempts.push(failed(7, Some(RUN))),
            "the trace of the run pc-before has nothing of this attempt",
        ),
    ];
    for (attempt, change, why) in cases {
        let mut rig = Rig::new();
        let ask = json!([rig.open(attempt)]);
        change(&mut rig.work);
        let (_, sent) = rig.pass(&[ask, done()]).await;
        assert!(
            sent[1].contains(&format!("There is no log: {why}")),
            "{why}: {}",
            sent[1]
        );
        assert!(sent[1].contains("Decide now."), "{}", sent[1]);
    }
}

#[tokio::test]
async fn the_third_log_of_a_pass_is_refused() {
    let rig = Rig::new();
    let both = json!([rig.open(1), rig.open(2)]);
    let (deps, sent) = rig.pass(&[both, json!([rig.open(1)]), json!([rig.retry()])]).await;
    assert!(
        sent[1].contains("the command of attempt 1") && sent[1].contains("the command of attempt 2"),
        "{}",
        sent[1]
    );
    assert!(
        sent[2].contains("There is no log: 2 logs were opened in this pass"),
        "{}",
        sent[2]
    );
    assert_eq!(retries(&deps), 1);
}

#[tokio::test]
async fn an_order_beside_a_request_for_a_log_waits_and_is_said_to() {
    let rig = Rig::new();
    let (deps, sent) = rig.pass(&[json!([rig.retry(), rig.open(1)]), done()]).await;
    assert!(sent[1].contains("The other orders of that reply were not carried out."));
    assert_eq!(retries(&deps), 0);
}

#[tokio::test]
async fn a_model_that_keeps_asking_for_a_log_it_cannot_have_ends_the_pass() {
    let rig = Rig::new();
    let ask = json!([rig.open(9)]);
    // One reply more would panic: the script has only these.
    let (deps, _) = rig.pass(&[ask.clone(), ask.clone(), ask.clone(), ask]).await;
    assert_eq!(retries(&deps), 0);
}

#[tokio::test]
async fn the_limit_of_a_log_is_the_configured_one() {
    let mut rig = Rig::new();
    rig.work.failed_attempts.truncate(1);
    let process = ProcessId::parse(RUN).unwrap();
    let dir = telemetry::session_run_dir(&rig.session, &rig.slug, &process).unwrap();
    let trace = Trace::new(dir.join(TRACE_FILENAME));
    let ids = TraceIds {
        work: Some(rig.work.id.as_ref()),
        attempt: Some(1),
        role: Some("implementer"),
        ..TraceIds::default()
    };
    let action = json!({ "type": "run_tool", "tool": "bash", "input": { "command": "x".repeat(200) } });
    for _ in 0..100 {
        trace.record(
            "tool",
            ids,
            &json!({ "action": action, "result": "tool_output", "output": {} }),
        );
    }
    for (max_log_chars, is_cut) in [(4000, true), (40_000, false)] {
        let mut deps = rig.deps(vec![json!([rig.open(1)]).to_string(), done().to_string()]);
        deps.config.max_log_chars = max_log_chars;
        DirectorSession::new(PlanId::new(), &deps.config)
            .run_once(&deps)
            .await
            .unwrap();
        let log = deps.llm.last_user_messages().remove(1);
        assert_eq!(log.contains("lines are missing here"), is_cut, "{max_log_chars}");
    }
}
