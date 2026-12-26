#![allow(clippy::unwrap_used)]

use std::sync::Arc;

use llm::CallContext;
use telemetry::Trace;
use tempfile::TempDir;
use tools::{LaneRouter, SandboxMode, ToolsConfig};

use super::{CheckRunner, ProductionCheckRunner};

fn runner() -> ProductionCheckRunner {
    let router = Arc::new(LaneRouter::new(SandboxMode::Off).unwrap());
    ProductionCheckRunner::new(router, None)
}

#[tokio::test]
async fn true_command_is_green() {
    let dir = TempDir::new().unwrap();
    let r = runner();
    let out = r.run(dir.path(), &["true".to_string()]).await;
    assert_eq!(out.len(), 1);
    assert!(out[0].environment_error.is_none(), "true should spawn cleanly");
    assert_eq!(out[0].exit_code, 0);
    assert!(!out[0].is_red());
}

#[tokio::test]
async fn false_command_is_red_not_spawn_error() {
    let dir = TempDir::new().unwrap();
    let r = runner();
    let out = r.run(dir.path(), &["false".to_string()]).await;
    assert_eq!(out.len(), 1);
    // A clean spawn with a nonzero exit is a CODE signal, not an env error.
    assert!(
        out[0].environment_error.is_none(),
        "false spawns cleanly; nonzero exit is code, not env"
    );
    assert_ne!(out[0].exit_code, 0);
    assert!(out[0].is_red());
}

#[tokio::test]
async fn missing_program_is_spawn_error_not_red() {
    let dir = TempDir::new().unwrap();
    let r = runner();
    let out = r
        .run(dir.path(), &["loopr-definitely-not-a-real-binary-xyzzy".to_string()])
        .await;
    assert_eq!(out.len(), 1);
    // The spawn boundary failed: env problem, NOT a code signal.
    assert!(
        out[0].environment_error.is_some(),
        "missing program must surface as a spawn error"
    );
    assert!(!out[0].is_red(), "a spawn error is not a red code signal");
}

#[tokio::test]
async fn empty_command_is_spawn_error() {
    let dir = TempDir::new().unwrap();
    let r = runner();
    let out = r.run(dir.path(), &["   ".to_string()]).await;
    assert_eq!(out.len(), 1);
    assert!(out[0].environment_error.is_some());
}

#[tokio::test]
async fn multiple_commands_run_in_order() {
    let dir = TempDir::new().unwrap();
    let r = runner();
    let out = r.run(dir.path(), &["true".to_string(), "false".to_string()]).await;
    assert_eq!(out.len(), 2);
    assert_eq!(out[0].exit_code, 0);
    assert!(out[1].is_red());
}

/// A check killed at the wall-clock limit never reached a verdict, so it must
/// not count as red code.
#[tokio::test]
async fn timed_out_command_is_environment_error_not_red() {
    let dir = TempDir::new().unwrap();
    let mut config = ToolsConfig::default();
    config.lane_overrides.heavy.default_timeout_secs = Some(1);
    let router = Arc::new(LaneRouter::with_config(SandboxMode::Off, &config).unwrap());
    let r = ProductionCheckRunner::new(router, None);
    let out = r.run(dir.path(), &["sleep 30".to_string()]).await;
    assert_eq!(out.len(), 1);
    assert!(!out[0].is_red(), "a timeout is not a red code signal: {:?}", out[0]);
    let detail = out[0]
        .environment_error
        .as_deref()
        .expect("timeout must surface as an environment error");
    assert!(detail.contains("timed out"), "detail must name the timeout: {detail}");
}

#[tokio::test]
async fn only_a_traced_run_writes_check_lines() {
    let dir = TempDir::new().unwrap();
    let path = dir.path().join("trace.jsonl");
    let context = CallContext {
        trace: Some(Arc::new(Trace::new(&path))),
        ..CallContext::default()
    };
    let r = runner();
    let commands = ["true".to_string(), "false".to_string()];
    CallContext::scope(context.clone(), async {
        let out = r.run_untraced(dir.path(), &commands).await;
        assert_eq!(out.iter().map(|o| o.exit_code).collect::<Vec<_>>(), [0, 1]);
    })
    .await;
    assert!(!path.exists(), "no line for a run on broken code");
    CallContext::scope(context, r.run(dir.path(), &commands)).await;
    let lines = std::fs::read_to_string(&path).unwrap();
    assert_eq!(lines.matches(r#""kind":"check""#).count(), 2, "{lines}");
}
