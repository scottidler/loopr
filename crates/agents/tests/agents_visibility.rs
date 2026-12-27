//! Phase 4 contract test from
//! `docs/design/2026-05-09-comprehensive-telemetry.md`.
//!
//! Drives the brakes of `lifeguard.rs` and one attempt of the implementer
//! under the production telemetry subscriber and asserts events.log carries each documented span with its
//! required fields.
//!
//! `dispatch_action` and `propose_bundle` aren't covered here — they
//! require a real Worktree + ToolExecutor; their visibility is
//! exercised end-to-end by `bin/e2e python-api`.

#![allow(clippy::unwrap_used)]

use std::collections::BTreeSet;
use std::fs;
use std::path::Path;
use std::process::Command;

use serde_json::{Value, json};
use tempfile::TempDir;

use agents::{
    AgentAction, AttemptFiles, Deps, ImplementerConfig, Lifeguard, ParseFailures, ToolExecutor, run_implementer,
};
use context::{InlineContextBuilder, StateSummary};
use domain::{Bundle, BundleId, PlanId, Work};
use llm::{CallContext, ScriptedLlm, StopReason, Turn, Usage, asks};
use worktree::Worktree;

// ---------- Harness ----------

fn read_events(run_dir: &Path) -> Vec<Value> {
    let body = fs::read_to_string(run_dir.join("events.log")).expect("read events.log");
    body.lines()
        .filter(|line| !line.is_empty())
        .map(|line| serde_json::from_str(line).unwrap_or_else(|e| panic!("parse JSONL line {line:?}: {e}")))
        .collect()
}

fn event_carries_span(event: &Value, name: &str) -> bool {
    if let Some(span) = event.get("span")
        && span.get("name").and_then(|v| v.as_str()) == Some(name)
    {
        return true;
    }
    if let Some(spans) = event.get("spans").and_then(|v| v.as_array())
        && spans
            .iter()
            .any(|s| s.get("name").and_then(|v| v.as_str()) == Some(name))
    {
        return true;
    }
    false
}

fn event_has_field(event: &Value, span_name: &str, field: &str) -> bool {
    if event.get("fields").and_then(|f| f.get(field)).is_some() {
        return true;
    }
    if let Some(span) = event.get("span")
        && span.get("name").and_then(|v| v.as_str()) == Some(span_name)
        && span.get(field).is_some()
    {
        return true;
    }
    if let Some(spans) = event.get("spans").and_then(|v| v.as_array()) {
        for s in spans {
            if s.get("name").and_then(|v| v.as_str()) == Some(span_name) && s.get(field).is_some() {
                return true;
            }
        }
    }
    false
}

fn observed_span_names(events: &[Value]) -> Vec<String> {
    let mut names = BTreeSet::new();
    for ev in events {
        if let Some(name) = ev.get("span").and_then(|s| s.get("name")).and_then(|n| n.as_str()) {
            names.insert(name.to_string());
        }
        if let Some(spans) = ev.get("spans").and_then(|v| v.as_array()) {
            for s in spans {
                if let Some(name) = s.get("name").and_then(|n| n.as_str()) {
                    names.insert(name.to_string());
                }
            }
        }
    }
    names.into_iter().collect()
}

fn assert_event(events: &[Value], name: &str, required_fields: &[&str]) {
    let matches: Vec<&Value> = events.iter().filter(|ev| event_carries_span(ev, name)).collect();
    assert!(
        !matches.is_empty(),
        "expected at least one event carrying span `{name}`, but found none. \
         Span names observed: {:?}",
        observed_span_names(events),
    );
    for field in required_fields {
        let any = matches.iter().any(|ev| event_has_field(ev, name, field));
        assert!(
            any,
            "events carrying span `{name}` do not surface required field `{field}`. \
             Sample event: {}",
            matches
                .first()
                .map(|v| v.to_string())
                .unwrap_or_else(|| "<none>".to_string()),
        );
    }
}

// ---------- Scenarios ----------

#[test]
fn lifeguard_check_action_visible() {
    let log_dir = TempDir::new().unwrap();
    {
        let _guard = telemetry::init_for_test(log_dir.path(), "debug").expect("init_for_test");
        let mut lg = Lifeguard::new(3);
        let action = AgentAction::Done {
            message: "all done".to_string(),
        };
        let _ = lg.check_action(&action);
    }
    let events = read_events(log_dir.path());
    // The check_action span name is the bare function name (decomposer-style
    // dotted reconciliation tracked in Phase 9).
    assert_event(
        &events,
        "check_action",
        &["action_kind", "action_hash", "action_count", "max_repeat"],
    );
}

#[test]
fn lifeguard_record_parse_failure_visible() {
    let log_dir = TempDir::new().unwrap();
    {
        let _guard = telemetry::init_for_test(log_dir.path(), "debug").expect("init_for_test");
        let mut failures = ParseFailures::new(3);
        let _ = failures.record();
    }
    let events = read_events(log_dir.path());
    assert_event(
        &events,
        "record_parse_failure",
        &["consecutive_parse_failures", "max_parse_failures"],
    );
}

struct NoTools;

impl ToolExecutor for NoTools {
    async fn execute(
        &self,
        _tool_name: &str,
        _input: &Value,
        _working_dir: &Path,
    ) -> Result<String, agents::DispatchError> {
        Ok(String::new())
    }
}

struct NullSink;

impl agents::AttemptStore for NullSink {
    async fn persist(&self, bundle: Bundle) -> Result<BundleId, agents::AttemptStoreError> {
        Ok(bundle.id)
    }

    async fn current_work(&self, _: &domain::WorkId) -> Result<Work, agents::AttemptStoreError> {
        unreachable!("no attempt here asks for a file")
    }

    async fn save_work(&self, _: Work, _: i64) -> Result<i64, store::WorkUpdateError> {
        unreachable!("no attempt here asks for a file")
    }
}

fn git(repo: &Path, args: &[&str]) -> String {
    let out = Command::new("git").arg("-C").arg(repo).args(args).output().unwrap();
    assert!(
        out.status.success(),
        "git {args:?} failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8_lossy(&out.stdout).trim().to_string()
}

/// What an attempt does to files is not looked at here.
async fn attempt_files(worktree: &Worktree) -> AttemptFiles {
    AttemptFiles::begin(CallContext::default(), worktree).await
}

/// The log of one attempt over `llm`, with `tools`.
async fn events_of<T: ToolExecutor>(llm: ScriptedLlm, tools: T) -> Vec<Value> {
    let dir = TempDir::new().unwrap();
    let repo = dir.path().join("repo");
    fs::create_dir(&repo).unwrap();
    git(&repo, &["init", "-q", "-b", "main"]);
    git(&repo, &["config", "user.email", "test@example.com"]);
    git(&repo, &["config", "user.name", "Test"]);
    git(&repo, &["config", "commit.gpgsign", "false"]);
    git(&repo, &["commit", "-q", "--allow-empty", "-m", "initial"]);
    let base = git(&repo, &["rev-parse", "HEAD"]);
    let mut work = Work::new(PlanId::new(), "ship a feature".to_string());
    let worktree = Worktree::create(&repo, &dir.path().join("wts"), work.id.clone(), 1, &base).unwrap();

    let deps = Deps {
        llm,
        tools,
        store: NullSink,
        context: InlineContextBuilder::new(),
        config: ImplementerConfig::default(),
        tool_schemas: vec![],
        state: StateSummary::default(),
        run_id: None,
        path_deny_patterns: Vec::new(),
        phase: None,
    };

    let log_dir = TempDir::new().unwrap();
    {
        let _guard = telemetry::init_for_test(log_dir.path(), "debug").expect("init_for_test");
        run_implementer(&mut work, &worktree, &deps, &mut attempt_files(&worktree).await)
            .await
            .expect("run ok");
    }

    read_events(log_dir.path())
}

#[tokio::test]
async fn failed_tool_and_cut_off_reply_warn_visible() {
    // The tool before the last one fails, and the last one is cut off.
    let llm = ScriptedLlm::new();
    llm.set_usage(Usage {
        output_tokens: 20_000,
        ..Usage::default()
    });
    llm.queue_turn(Ok(Turn {
        stop_reason: StopReason::MaxTokens,
        ..asks([("propose_bundle", json!({})), ("done", json!({ "message": "half" }))])
    }));
    llm.queue_turn(Ok(asks([("done", json!({ "message": "no change is needed" }))])));
    let events = events_of(llm, NoTools).await;
    let warning = |message: &str| {
        let found: Vec<&Value> = events.iter().filter(|ev| ev["fields"]["message"] == message).collect();
        assert_eq!(found.len(), 1, "{message}");
        assert_eq!(found[0]["level"], "WARN");
        assert!(event_has_field(found[0], "run_implementer", "work_id"));
        found[0]["fields"].clone()
    };
    let failed = warning("implementer: tool failed; the model is told");
    assert_eq!(failed["tool"], "propose_bundle");
    assert!(
        failed["error"].as_str().unwrap().contains("did not run, invalid input"),
        "{failed}"
    );
    let cut_off = warning("implementer: your reply was cut off at the limit of 20000 output tokens (`llm.max-tokens`)");
    assert_eq!(cut_off["dropped"], "done");
    assert_eq!((&cut_off["in_a_row"], &cut_off["ran"]), (&json!(1), &json!(1)));
}

/// Fails as the real tools do on an input that does not fit.
struct PickyTools;

impl ToolExecutor for PickyTools {
    async fn execute(&self, _: &str, input: &Value, _: &Path) -> Result<String, agents::DispatchError> {
        let quoted = tools::ToolError::InvalidInput(format!("invalid type: string {input}, expected u64"));
        Err(agents::DispatchError::Tool(quoted.to_string()))
    }
}

/// The trace holds it, and the model gets it back.
#[tokio::test]
async fn input_that_does_not_fit_is_not_in_the_log() {
    let llm = ScriptedLlm::new();
    llm.queue_turn(Ok(asks([
        ("write", json!("{\"content\": \"MARKER")),
        ("propose_bundle", json!({ "claims": "MARKER" })),
        ("read", json!({ "offset": "MARKER" })),
    ])));
    llm.queue_turn(Ok(asks([("done", json!({ "message": "no change is needed" }))])));
    let events = events_of(llm, PickyTools).await;
    let errors: Vec<&str> = events
        .iter()
        .filter(|ev| ev["fields"]["message"] == "implementer: tool failed; the model is told")
        .map(|ev| ev["fields"]["error"].as_str().unwrap())
        .collect();
    assert_eq!(
        errors,
        [
            "`write` did not run, invalid input",
            "`propose_bundle` did not run, invalid input",
            "tool read failed: tool execution failed: invalid input",
        ]
    );
    for event in &events {
        assert!(!event.to_string().contains("MARKER"), "{event}");
    }
}
