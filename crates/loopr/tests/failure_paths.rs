//! Controlled failure-path integration tests (gate-hardening Phase E).
//!
//! These drive the real daemon in-process (`spawn_test_daemon`) with a
//! scripted LLM and poll the on-disk JSONL store for terminal state, the
//! same idiom as `stage_8_plan_to_tick.rs` — but they exercise the
//! recovery and multi-Work paths the single passing e2e never did:
//!
//! - Scenario 2: reject -> recover -> success (one Work, FIFO).
//! - Scenario 1: multi-Work DAG with dependency unblock (keyed stub).
//! - Scenario 3: mid-DAG failure + recovery + downstream unblock (keyed).
//! - Scenario 4: what a retry starts from, per outcome of the prior Bundle.
//!
//! The Director is wrapped in `FailureDirectorAwareLlm`, which inspects
//! its state-summary prompt and emits `accept_bundle` for a Reviewed
//! Bundle or `override_work {Ready}` for a Blocked Work — the recovery
//! action the daemon needs to re-drive a rejected Work. Implementer /
//! Reviewer calls (model = None) forward to the inner `ScriptedLlm`.

mod common;

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use serde_json::json;
use tokio::time::sleep;

use domain::{Bundle, BundleStatus, PlanId, Review, Tick, Work, WorkStatus};
use ipc::{MethodName, PROTOCOL_VERSION, PlanCreateResult};
use llm::{
    LlmClient, LlmError, Message, MessageContent, MessageRole, ScriptedLlm, ToolCall, ToolSchema, Turn, Usage, asks,
};
use loopr::transport::IpcClient;

use common::harness::{spawn_test_daemon, spawn_test_daemon_with_config};

// ---------------------------------------------------------------------------
// Scenario 2: reject -> recover -> success.
// ---------------------------------------------------------------------------

/// Decomposer: one Work, no deps.
fn one_work_decomposition() -> ToolCall {
    ToolCall {
        tool_name: "submit_decomposition".to_string(),
        input: json!({
            "children": [
                {
                    "title": "Add VERSION.md",
                    "content": "Create a top-level VERSION.md file.",
                    "dependencies": [],
                    "acceptance_criteria": ["VERSION.md exists at repo root"],
                    "files": ["VERSION.md"],
                }
            ]
        }),
    }
}

fn write_bundle(content: &str) -> Reply {
    Reply::Ask(asks([
        ("write", json!({ "path": "VERSION.md", "content": content })),
        ("bash", json!({ "command": "test -f VERSION.md" })),
        ("propose_bundle", json!({ "claims": ["added VERSION.md"] })),
    ]))
}

fn write_version_bundle() -> Reply {
    write_bundle(
        "v1
",
    )
}

/// What a role answers: the implementer with tool requests, the reviewer with
/// text.
enum Reply {
    Ask(Turn),
    Say(&'static str),
}

fn queue(stub: &ScriptedLlm, reply: Reply) {
    match reply {
        Reply::Ask(turn) => stub.queue_turn(Ok(turn)),
        Reply::Say(text) => stub.queue_free(Ok(text.to_string())),
    }
}

const REVIEWER_REJECT: &str = r#"{"kind":"reject","reason":"first attempt rejected on purpose"}"#;
const REVIEWER_ACCEPT: &str =
    r#"{"kind":"accept","summary":"VERSION.md present","evidence":[{"criterion":1,"sources":[{"run":1}]}]}"#;
const REVIEWER_ACCEPT_UNCITED: &str = r#"{"kind":"accept","summary":"VERSION.md present"}"#;

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn reject_then_recover_reaches_tick() {
    let stub = ScriptedLlm::new();
    // FIFO order matches the causal flow: decompose, impl#1, reject,
    // impl#2 (retry), accept. One Work means dispatch is unambiguous.
    stub.queue_tool(Ok(one_work_decomposition()));
    queue(&stub, write_version_bundle()); // attempt 1
    stub.queue_free(Ok(REVIEWER_REJECT.to_string())); // reviewer rejects
    queue(&stub, write_version_bundle()); // attempt 2 (after override)
    stub.queue_free(Ok(REVIEWER_ACCEPT.to_string())); // reviewer accepts

    let llm = FailureDirectorAwareLlm::new(stub.clone());
    let mut daemon = spawn_test_daemon(llm).await.expect("spawn_test_daemon");
    let target = daemon.target().to_path_buf();

    let plan_id = create_plan(&daemon, "Add a VERSION.md file to the repo root").await;

    // Recovery scenario: Blocked is transient (the Director re-drives), so
    // wait WITHOUT fast-failing on Blocked.
    let deadline = Duration::from_secs(30);
    tokio::select! {
        r = wait_for_tick(&target, &plan_id, deadline) => r.expect("pipeline reached Tick before deadline"),
        join = daemon.task_mut() => {
            let msg = match join {
                Ok(Ok(_)) => "daemon returned Ok before the test asserted".to_string(),
                Ok(Err(e)) => format!("daemon returned LooprError: {e}"),
                Err(join_err) => format!("daemon task join error (panic?): {join_err}"),
            };
            panic!("daemon task completed early: {msg}");
        }
    }

    let works = load_works(&target, &plan_id);
    assert_eq!(works.len(), 1, "expected exactly one Work");
    assert_eq!(works[0].status, WorkStatus::Done, "Work should recover to Done");
    assert!(
        works[0].attempt_count >= 2,
        "Work should have been re-driven at least once (attempt_count >= 2), got {}",
        works[0].attempt_count
    );

    let bundles = load_bundles(&target, works[0].id.as_ref());
    assert_eq!(bundles.len(), 2, "expected two Bundles (rejected + merged)");
    assert!(
        bundles.iter().any(|b| b.status == BundleStatus::Rejected),
        "first Bundle should be Rejected"
    );
    assert!(
        bundles.iter().any(|b| b.status == BundleStatus::Merged),
        "recovery Bundle should be Merged"
    );

    assert_eq!(load_ticks(&target, &plan_id).len(), 1, "expected one Tick");

    // Link 3 audit-trail pin: the scoped `git clean -fd` (excluding `.loopr/`)
    // must leave BOTH review rounds on disk — the reject round and the
    // accept round — not just whatever the final Bundle status implies.
    let reviews = load_reviews(&target, works[0].id.as_ref());
    assert_eq!(
        reviews.len(),
        2,
        "expected two persisted Review rounds (reject + accept)"
    );
    assert!(
        reviews
            .iter()
            .any(|r| matches!(r.verdict, domain::Verdict::Reject { .. })),
        "first Review round should be a Reject"
    );
    assert!(
        reviews
            .iter()
            .any(|r| matches!(r.verdict, domain::Verdict::Accept { .. })),
        "recovery Review round should be an Accept"
    );

    daemon.shutdown().await.expect("shutdown");
}

// ---------------------------------------------------------------------------
// Scenario 1: multi-Work DAG with dependency unblock (keyed stub).
// ---------------------------------------------------------------------------

/// Decomposer: Work A (no deps) and Work B (depends on A by title).
fn two_work_decomposition() -> ToolCall {
    ToolCall {
        tool_name: "submit_decomposition".to_string(),
        input: json!({
            "children": [
                {
                    "title": "Add A.md",
                    "content": "Create A.md at repo root.",
                    "dependencies": [],
                    "acceptance_criteria": ["A.md exists at repo root"],
                    "files": ["A.md"],
                },
                {
                    "title": "Add B.md",
                    "content": "Create B.md at repo root.",
                    "dependencies": ["Add A.md"],
                    "acceptance_criteria": ["B.md exists at repo root"],
                    "files": ["B.md"],
                }
            ]
        }),
    }
}

/// Implementer response writing `<name>` and proposing a bundle. The claim
/// embeds the filename so the Reviewer prompt — which echoes the claims —
/// keys to the right Work too.
fn write_named_bundle(name: &str) -> Turn {
    asks([
        (
            "write",
            json!({ "path": name, "content": "x
" }),
        ),
        ("bash", json!({ "command": format!("test -f {name}") })),
        ("propose_bundle", json!({ "claims": [format!("added {name}")] })),
    ])
}

fn accept_for(name: &str) -> String {
    format!(
        r#"{{"kind":"accept","summary":"{name} present at repo root","evidence":[{{"criterion":1,"sources":[{{"run":1}}]}}]}}"#
    )
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn multi_work_dag_unblocks_and_completes() {
    let stub = ScriptedLlm::new();
    stub.queue_tool(Ok(two_work_decomposition()));
    // Keyed by filename so each response binds to the right Work
    // regardless of dispatch order. Implementer is queued before Reviewer
    // for the same key, and first-match-wins by insertion order, so the
    // (causally-earlier) Implementer call consumes the Implementer entry.
    stub.queue_turn_keyed("A.md", Ok(write_named_bundle("A.md")));
    stub.queue_free_keyed("A.md", Ok(accept_for("A.md")));
    stub.queue_turn_keyed("B.md", Ok(write_named_bundle("B.md")));
    stub.queue_free_keyed("B.md", Ok(accept_for("B.md")));

    let llm = FailureDirectorAwareLlm::new(stub.clone());
    let mut daemon = spawn_test_daemon(llm).await.expect("spawn_test_daemon");
    let target = daemon.target().to_path_buf();

    let plan_id = create_plan(&daemon, "Add A.md then B.md (B depends on A)").await;

    let deadline = Duration::from_secs(30);
    tokio::select! {
        r = wait_for_tick(&target, &plan_id, deadline) => r.expect("both Works reached Done + Tick"),
        join = daemon.task_mut() => {
            let msg = match join {
                Ok(Ok(_)) => "daemon returned Ok before the test asserted".to_string(),
                Ok(Err(e)) => format!("daemon returned LooprError: {e}"),
                Err(join_err) => format!("daemon task join error (panic?): {join_err}"),
            };
            panic!("daemon task completed early: {msg}");
        }
    }

    let works = load_works(&target, &plan_id);
    assert_eq!(works.len(), 2, "expected two Works");
    assert!(
        works.iter().all(|w| w.status == WorkStatus::Done),
        "both Works should be Done"
    );

    // The dependent Work (B) must depend on A and both must be Merged.
    for w in &works {
        let bundles = load_bundles(&target, w.id.as_ref());
        assert_eq!(bundles.len(), 1, "each Work should have exactly one Bundle");
        assert_eq!(bundles[0].status, BundleStatus::Merged, "Bundle should be Merged");
    }
    assert!(!load_ticks(&target, &plan_id).is_empty(), "expected at least one Tick");

    daemon.shutdown().await.expect("shutdown");
}

// ---------------------------------------------------------------------------
// Scenario 3: mid-DAG failure + recovery + downstream unblock (keyed).
// ---------------------------------------------------------------------------

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn mid_dag_failure_recovers_then_unblocks_downstream() {
    let stub = ScriptedLlm::new();
    stub.queue_tool(Ok(two_work_decomposition()));
    // Work A: first attempt rejected, second accepted. Work B: accepted.
    // All keyed by filename; within a key, insertion order is the causal
    // order (impl#1, reject, impl#2, accept for A; impl, accept for B).
    stub.queue_turn_keyed("A.md", Ok(write_named_bundle("A.md"))); // A attempt 1
    stub.queue_free_keyed("A.md", Ok(REVIEWER_REJECT.to_string())); // reject A#1
    stub.queue_turn_keyed("A.md", Ok(write_named_bundle("A.md"))); // A attempt 2 (after override)
    stub.queue_free_keyed("A.md", Ok(accept_for("A.md"))); // accept A#2
    stub.queue_turn_keyed("B.md", Ok(write_named_bundle("B.md"))); // B
    stub.queue_free_keyed("B.md", Ok(accept_for("B.md"))); // accept B

    let llm = FailureDirectorAwareLlm::new(stub.clone());
    let mut daemon = spawn_test_daemon(llm).await.expect("spawn_test_daemon");
    let target = daemon.target().to_path_buf();

    let plan_id = create_plan(&daemon, "Add A.md (will retry) then B.md").await;

    let deadline = Duration::from_secs(40);
    tokio::select! {
        r = wait_for_tick(&target, &plan_id, deadline) => r.expect("both Works reached Done + Tick after recovery"),
        join = daemon.task_mut() => {
            let msg = match join {
                Ok(Ok(_)) => "daemon returned Ok before the test asserted".to_string(),
                Ok(Err(e)) => format!("daemon returned LooprError: {e}"),
                Err(join_err) => format!("daemon task join error (panic?): {join_err}"),
            };
            panic!("daemon task completed early: {msg}");
        }
    }

    let works = load_works(&target, &plan_id);
    assert_eq!(works.len(), 2, "expected two Works");
    assert!(
        works.iter().all(|w| w.status == WorkStatus::Done),
        "both Works should be Done"
    );

    // The Work that was rejected (A) carries two Bundles (Rejected + Merged)
    // and attempt_count >= 2; the downstream Work (B) carries one Merged.
    let mut saw_recovered = false;
    let mut saw_clean = false;
    for w in &works {
        let bundles = load_bundles(&target, w.id.as_ref());
        if bundles.len() == 2 {
            saw_recovered = true;
            assert!(bundles.iter().any(|b| b.status == BundleStatus::Rejected));
            assert!(bundles.iter().any(|b| b.status == BundleStatus::Merged));
            assert!(w.attempt_count >= 2, "recovered Work attempt_count >= 2");
        } else {
            saw_clean = true;
            assert_eq!(bundles.len(), 1);
            assert_eq!(bundles[0].status, BundleStatus::Merged);
        }
    }
    assert!(saw_recovered, "one Work should have recovered from a rejection");
    assert!(saw_clean, "the downstream Work should have a single clean Bundle");
    assert!(!load_ticks(&target, &plan_id).is_empty(), "expected at least one Tick");

    daemon.shutdown().await.expect("shutdown");
}

// ---------------------------------------------------------------------------
// Scenario 4: what a retry starts from, per outcome of the prior Bundle.
// ---------------------------------------------------------------------------

const REVIEWER_CHANGES: &str = r#"{"kind":"change_requested","summary":"evidence is missing","reasons":[
  {"severity":"error","file":"VERSION.md","message":"no run covers criterion 1"}]}"#;
/// Edits nothing. The run log is new for each attempt, so it runs its evidence.
fn propose_only() -> Reply {
    Reply::Ask(asks([
        ("bash", json!({ "command": "test -f VERSION.md" })),
        ("propose_bundle", json!({ "claims": ["VERSION.md is right as it is"] })),
    ]))
}

/// The user prompt of an attempt's first call and the worktree at that moment.
#[derive(Clone, Debug)]
struct AttemptStart {
    worktree: PathBuf,
    prompt: String,
    git_status: String,
    base: String,
}

/// Records the first implementer call of each attempt before it is answered. With `advance_base` it
/// commits `sibling.txt` to the Plan's branch during attempt 1, so attempt 2 gets an
/// advanced base.
#[derive(Clone)]
struct RetryProbeLlm {
    inner: FailureDirectorAwareLlm,
    attempts: Arc<Mutex<Vec<AttemptStart>>>,
    advance_base: bool,
}

impl RetryProbeLlm {
    fn new(stub: ScriptedLlm, advance_base: bool) -> Self {
        Self {
            inner: FailureDirectorAwareLlm::new(stub),
            attempts: Arc::default(),
            advance_base,
        }
    }

    fn attempt(&self, n: usize) -> AttemptStart {
        self.attempts.lock().unwrap()[n - 1].clone()
    }
}

impl LlmClient for RetryProbeLlm {
    async fn complete_with_tool(
        &self,
        system: &str,
        user: &str,
        tool: ToolSchema,
        model: Option<&str>,
    ) -> Result<(ToolCall, Usage), LlmError> {
        self.inner.complete_with_tool(system, user, tool, model).await
    }

    async fn complete_free(
        &self,
        system: &str,
        messages: &[Message],
        model: Option<&str>,
    ) -> Result<(String, Usage), LlmError> {
        self.inner.complete_free(system, messages, model).await
    }

    async fn converse(
        &self,
        system: &str,
        messages: &[Message],
        tools: &[ToolSchema],
        model: Option<&str>,
    ) -> Result<(Turn, Usage), LlmError> {
        if let Some(MessageContent::Text { text }) = messages.first().and_then(|m| m.content.first())
            && let Some(path) = text.lines().find_map(|l| l.strip_prefix("Worktree: "))
        {
            let path = Path::new(path);
            // `git` can panic, so it runs before the lock is taken.
            let start = AttemptStart {
                worktree: path.to_path_buf(),
                prompt: text.clone(),
                git_status: git(path, &["status", "--porcelain", "--untracked-files=all"]),
                base: git(path, &["rev-parse", "HEAD"]),
            };
            let first_attempt = {
                let mut attempts = self.attempts.lock().unwrap();
                let known = attempts.iter().any(|a| a.worktree == start.worktree);
                if !known {
                    attempts.push(start);
                }
                !known && attempts.len() == 1
            };
            if self.advance_base && first_attempt {
                // `<target>/.loopr/worktrees/<attempt>`
                let target = path.ancestors().nth(3).expect("target of a worktree");
                let plan_branch = git(
                    target,
                    &["branch", "--list", "--format=%(refname:short)", "loopr/plan-*"],
                );
                git(target, &["checkout", "-q", &plan_branch]);
                std::fs::write(target.join("sibling.txt"), "sibling\n").unwrap();
                git(target, &["add", "sibling.txt"]);
                git(target, &["commit", "-q", "-m", "sibling"]);
                git(target, &["checkout", "-q", "main"]);
            }
        }
        self.inner.converse(system, messages, tools, model).await
    }
}

fn git(repo: &Path, args: &[&str]) -> String {
    let out = std::process::Command::new("git")
        .arg("-C")
        .arg(repo)
        .args(args)
        .output()
        .expect("git");
    assert!(
        out.status.success(),
        "git {args:?}: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8_lossy(&out.stdout).trim_end().to_string()
}

/// Run a one-Work Plan over the scripted implementer and reviewer replies
/// until its Tick. Returns the probe, the daemon, and the Bundles by attempt.
async fn run_retry_scenario(
    replies: Vec<Reply>,
    advance_base: bool,
    customize: impl FnOnce(&mut loopr::config::Config),
) -> (RetryProbeLlm, common::harness::TestDaemon<RetryProbeLlm>, Vec<Bundle>) {
    let stub = ScriptedLlm::new();
    stub.queue_tool(Ok(one_work_decomposition()));
    for reply in replies {
        queue(&stub, reply);
    }
    let probe = RetryProbeLlm::new(stub, advance_base);
    let daemon = spawn_test_daemon_with_config(probe.clone(), customize)
        .await
        .expect("spawn_test_daemon");
    let target = daemon.target().to_path_buf();
    let plan_id = create_plan(&daemon, "Add a VERSION.md file to the repo root").await;
    wait_for_tick(&target, &plan_id, Duration::from_secs(30))
        .await
        .expect("the retry reached a Tick");
    let work = load_works(&target, &plan_id).remove(0);
    let mut bundles = load_bundles(&target, work.id.as_ref());
    bundles.sort_by_key(|b| worktree::parse_branch(&b.branch_name).expect("bundle branch").1);
    (probe, daemon, bundles)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn change_requested_retry_carries_the_rejected_work() {
    // Attempt 2 proposes and edits nothing.
    let replies = vec![
        write_version_bundle(),
        Reply::Say(REVIEWER_CHANGES),
        propose_only(),
        Reply::Say(REVIEWER_ACCEPT),
    ];
    let (probe, daemon, bundles) = run_retry_scenario(replies, true, |_| {}).await;
    let target = daemon.target().to_path_buf();

    let first = probe.attempt(1);
    assert_eq!(first.git_status, "");
    assert!(!first.prompt.contains("Prior Attempt's Work") && !first.prompt.contains("Why The Last Attempt"));

    let second = probe.attempt(2);
    assert_ne!(second.base, first.base, "attempt 2 starts from the advanced base");
    assert_eq!(
        second.git_status, "?? VERSION.md",
        "attempt 1's file is there, uncommitted"
    );
    assert!(second.prompt.contains("evidence is missing") && second.prompt.contains("no run covers criterion 1"));
    let carried = format!(
        "The changes of Bundle {} are in this worktree, not committed yet:\n- VERSION.md\n",
        bundles[0].id
    );
    assert!(second.prompt.contains(&carried), "{}", second.prompt);

    assert_eq!(bundles.len(), 2);
    assert_eq!(bundles[1].status, BundleStatus::Merged);
    assert_eq!(bundles[1].base_commit.as_deref(), Some(second.base.as_str()));
    let head = bundles[1].head_commit.clone().expect("head_commit");
    assert_eq!(
        git(&target, &["diff", "--name-status", &second.base, &head]),
        "A\tVERSION.md",
        "the full diff against the current base, and nothing of the sibling"
    );
    assert_eq!(git(&target, &["show", &format!("{head}:VERSION.md")]), "v1");

    daemon.shutdown().await.expect("shutdown");
}

/// An accept that cites nothing reaches the retry as a change request that
/// names the criterion, and the work is carried.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn uncited_accept_sends_the_work_back_with_the_missing_evidence() {
    let replies = vec![
        write_version_bundle(),
        Reply::Say(REVIEWER_ACCEPT_UNCITED),
        propose_only(),
        Reply::Say(REVIEWER_ACCEPT),
    ];
    let (probe, daemon, bundles) = run_retry_scenario(replies, false, |config| {
        config.agents.reviewer.max_requeries = 0;
    })
    .await;
    let target = daemon.target().to_path_buf();

    assert_eq!(bundles[0].status, BundleStatus::Rejected);
    let second = probe.attempt(2);
    assert_eq!(second.git_status, "?? VERSION.md");
    let named = "no executed evidence was named for acceptance criterion 1 (\"VERSION.md exists at repo root\")";
    assert!(second.prompt.contains(named), "{}", second.prompt);

    assert_eq!(bundles[1].status, BundleStatus::Merged);
    let reviews = load_reviews(&target, bundles[1].work_id.as_ref());
    let last = reviews.iter().find(|r| r.bundle_id == bundles[1].id).expect("review");
    assert_eq!(last.criteria[0].evidence.as_deref(), Some("run 1: test -f VERSION.md"));

    daemon.shutdown().await.expect("shutdown");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn reject_retry_starts_from_the_base() {
    let replies = vec![
        write_version_bundle(),
        Reply::Say(REVIEWER_REJECT),
        write_version_bundle(),
        Reply::Say(REVIEWER_ACCEPT),
    ];
    let (probe, daemon, bundles) = run_retry_scenario(replies, true, |_| {}).await;

    let second = probe.attempt(2);
    assert_eq!(
        second.git_status, "",
        "attempt 2's worktree equals its base: {}",
        second.prompt
    );
    assert!(
        second.prompt.contains("first attempt rejected on purpose"),
        "{}",
        second.prompt
    );
    let not_carried = format!("The changes of Bundle {} are NOT in this worktree.", bundles[0].id);
    assert!(second.prompt.contains(&not_carried), "{}", second.prompt);

    daemon.shutdown().await.expect("shutdown");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn integration_failure_retry_reads_the_failed_validation_not_the_older_review() {
    let replies = vec![
        write_version_bundle(),
        Reply::Say(REVIEWER_CHANGES),
        propose_only(),
        Reply::Say(REVIEWER_ACCEPT),
        write_bundle("v2\n"),
        Reply::Say(REVIEWER_ACCEPT),
    ];
    let validation = "echo validation-marker; grep -q v2 VERSION.md";
    let (probe, daemon, bundles) = run_retry_scenario(replies, false, |config| {
        config.integrator.validation_commands = vec![validation.to_string()];
    })
    .await;

    assert_eq!(bundles[0].status, BundleStatus::Rejected);
    assert_eq!(bundles[1].status, BundleStatus::IntegrationFailed);
    match &bundles[1].failure_reason {
        Some(domain::FailureReason::Other(reason)) => assert!(reason.contains(validation), "{reason}"),
        other => panic!("the integration error must be recorded, got {other:?}"),
    }

    let third = probe.attempt(3);
    assert_eq!(third.git_status, "", "a Bundle that failed integration is not carried");
    assert!(third.prompt.contains("They failed at integration"), "{}", third.prompt);
    let fact = format!("the validation command `{validation}` exited 1");
    assert!(third.prompt.contains(&fact), "{}", third.prompt);
    assert!(third.prompt.contains("validation-marker\n"), "{}", third.prompt);
    assert!(!third.prompt.contains("evidence is missing"), "{}", third.prompt);

    daemon.shutdown().await.expect("shutdown");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn unjudged_work_is_carried_and_the_retry_is_told() {
    // With no re-prompt left, an unreadable verdict makes the reviewer
    // escalate, and it writes no Review.
    let replies = vec![
        write_version_bundle(),
        Reply::Say("not a verdict"),
        propose_only(),
        Reply::Say(REVIEWER_ACCEPT),
    ];
    let (probe, daemon, bundles) = run_retry_scenario(replies, false, |config| {
        config.agents.reviewer.max_requeries = 0;
    })
    .await;
    let target = daemon.target().to_path_buf();
    assert!(
        load_reviews(&target, bundles[0].work_id.as_ref())
            .iter()
            .all(|r| r.bundle_id != bundles[0].id),
        "the first Bundle has no Review"
    );

    let second = probe.attempt(2);
    assert_eq!(second.git_status, "?? VERSION.md");
    assert!(
        second.prompt.contains("This work was never judged"),
        "{}",
        second.prompt
    );
    assert_eq!(bundles[1].status, BundleStatus::Merged);

    daemon.shutdown().await.expect("shutdown");
}

// ---------------------------------------------------------------------------
// Shared client + Director-aware LLM wrapper.
// ---------------------------------------------------------------------------

/// Connect, handshake, drive `plan.create`, return the new Plan id.
async fn create_plan<L: LlmClient + Send + Sync + 'static>(
    daemon: &common::harness::TestDaemon<L>,
    goal: &str,
) -> PlanId {
    let mut client = IpcClient::connect(
        daemon.handle().socket_path(),
        loopr::transport::ClientTimeouts::default(),
    )
    .await
    .expect("connect");
    let hs = client.handshake(None).await.expect("handshake");
    assert_eq!(hs.protocol_version, PROTOCOL_VERSION);
    let (resp, _events) = client
        .request(MethodName::PlanCreate, json!({ "goal": goal }))
        .await
        .expect("plan.create request");
    assert!(resp.error.is_none(), "plan.create errored: {:?}", resp.error);
    let result: PlanCreateResult = serde_json::from_value(resp.result.expect("result")).expect("decode");
    result.plan.id
}

/// Wraps a `ScriptedLlm` so Director calls (model =
/// `Some("claude-opus-4-7")`) emit a recovery-aware action: `accept_bundle`
/// for a Reviewed Bundle, else `override_work {Ready}` for a Blocked Work,
/// else `done`. Implementer / Reviewer / decomposer calls forward to the
/// inner stub (which applies prompt-content keying then model-FIFO).
#[derive(Clone)]
struct FailureDirectorAwareLlm {
    inner: ScriptedLlm,
}

impl FailureDirectorAwareLlm {
    fn new(inner: ScriptedLlm) -> Self {
        Self { inner }
    }
}

/// First token starting with `prefix` on any line that contains `status`.
fn extract_id_on_status_line(text: &str, status: &str, prefix: &str) -> Option<String> {
    for line in text.lines() {
        if !line.contains(status) {
            continue;
        }
        for token in line.split(|c: char| !c.is_alphanumeric() && c != '-') {
            if token.starts_with(prefix) && token.len() > prefix.len() {
                return Some(token.to_string());
            }
        }
    }
    None
}

impl LlmClient for FailureDirectorAwareLlm {
    async fn complete_with_tool(
        &self,
        system: &str,
        user: &str,
        tool: ToolSchema,
        model: Option<&str>,
    ) -> Result<(ToolCall, Usage), LlmError> {
        self.inner.complete_with_tool(system, user, tool, model).await
    }

    async fn complete_free(
        &self,
        system: &str,
        messages: &[Message],
        model: Option<&str>,
    ) -> Result<(String, Usage), LlmError> {
        if model == Some("claude-opus-4-7") {
            let last_user = messages.iter().rev().find(|m| matches!(m.role, MessageRole::User));
            let user_text = last_user
                .and_then(|m| {
                    m.content.iter().find_map(|c| match c {
                        MessageContent::Text { text } => Some(text.clone()),
                        _ => None,
                    })
                })
                .unwrap_or_default();
            // Make progress on a Reviewed Bundle first; otherwise re-drive
            // a Blocked Work; otherwise idle.
            let body = if let Some(bid) = extract_id_on_status_line(&user_text, "Reviewed", "bd-") {
                format!(r#"[{{"action":"accept_bundle","bundle_id":"{bid}"}}]"#)
            } else if let Some(wid) = extract_id_on_status_line(&user_text, "Blocked", "wk-") {
                format!(
                    r#"[{{"action":"override_work","work_id":"{wid}","target_status":"Ready","reason":"retry after rejection"}}]"#
                )
            } else {
                r#"[{"action":"done","summary":"nothing actionable"}]"#.to_string()
            };
            return Ok((body, Usage::default()));
        }
        self.inner.complete_free(system, messages, model).await
    }

    async fn converse(
        &self,
        system: &str,
        messages: &[Message],
        tools: &[ToolSchema],
        model: Option<&str>,
    ) -> Result<(Turn, Usage), LlmError> {
        self.inner.converse(system, messages, tools, model).await
    }
}

// ---------------------------------------------------------------------------
// On-disk JSONL polling helpers (self-contained; mirror stage_8's readers).
// ---------------------------------------------------------------------------

/// Poll until Work.status == Done AND >= 1 Tick exists, or deadline.
/// Does NOT fast-fail on Blocked — recovery scenarios pass through it.
async fn wait_for_tick(target: &Path, plan_id: &PlanId, deadline: Duration) -> Result<(), String> {
    let start = Instant::now();
    while Instant::now().duration_since(start) < deadline {
        let works = load_works(target, plan_id);
        let all_done = !works.is_empty() && works.iter().all(|w| w.status == WorkStatus::Done);
        if all_done && !load_ticks(target, plan_id).is_empty() {
            return Ok(());
        }
        sleep(Duration::from_millis(100)).await;
    }
    // Deadline diagnostics: dump the on-disk state so a stall names the
    // wedged record instead of a bare timeout.
    let works = load_works(target, plan_id);
    let mut state = String::new();
    for w in &works {
        state.push_str(&format!(
            "\n  work {} status={:?} attempts={}",
            w.id.as_ref(),
            w.status,
            w.attempt_count
        ));
        for b in load_bundles(target, w.id.as_ref()) {
            state.push_str(&format!("\n    bundle {} status={:?}", b.id.as_ref(), b.status));
        }
    }
    state.push_str(&format!("\n  ticks={}", load_ticks(target, plan_id).len()));
    Err(format!(
        "deadline exceeded before all Works reached Done + a Tick was written; state:{state}"
    ))
}

fn load_works(target: &Path, plan_id: &PlanId) -> Vec<Work> {
    read_jsonl::<Work>(&target.join(".loopr").join("taskstore").join("works.jsonl"))
        .into_iter()
        .filter(|w| &w.parent_id == plan_id)
        .collect()
}

fn load_bundles(target: &Path, work_id: &str) -> Vec<Bundle> {
    read_jsonl::<Bundle>(&target.join(".loopr").join("taskstore").join("bundles.jsonl"))
        .into_iter()
        .filter(|b| b.work_id.as_ref() == work_id)
        .collect()
}

fn load_ticks(target: &Path, plan_id: &PlanId) -> Vec<Tick> {
    read_jsonl::<Tick>(&target.join(".loopr").join("taskstore").join("ticks.jsonl"))
        .into_iter()
        .filter(|t| &t.plan_id == plan_id)
        .collect()
}

fn load_reviews(target: &Path, work_id: &str) -> Vec<Review> {
    let bundle_ids: Vec<String> = load_bundles(target, work_id)
        .into_iter()
        .map(|b| b.id.as_ref().to_string())
        .collect();
    read_jsonl::<Review>(&target.join(".loopr").join("taskstore").join("reviews.jsonl"))
        .into_iter()
        .filter(|r| bundle_ids.contains(&r.bundle_id.as_ref().to_string()))
        .collect()
}

fn read_jsonl<T: serde::de::DeserializeOwned + HasId>(path: &Path) -> Vec<T> {
    let bytes = match std::fs::read(path) {
        Ok(b) => b,
        Err(_) => return Vec::new(),
    };
    let text = String::from_utf8_lossy(&bytes);
    let mut latest: std::collections::HashMap<String, T> = std::collections::HashMap::new();
    for line in text.lines() {
        if line.trim().is_empty() {
            continue;
        }
        if let Ok(record) = serde_json::from_str::<T>(line) {
            latest.insert(record.record_id(), record);
        }
    }
    latest.into_values().collect()
}

trait HasId {
    fn record_id(&self) -> String;
}
impl HasId for Work {
    fn record_id(&self) -> String {
        self.id.as_ref().to_string()
    }
}
impl HasId for Bundle {
    fn record_id(&self) -> String {
        self.id.as_ref().to_string()
    }
}
impl HasId for Tick {
    fn record_id(&self) -> String {
        self.id.as_ref().to_string()
    }
}
impl HasId for Review {
    fn record_id(&self) -> String {
        self.id.as_ref().to_string()
    }
}
