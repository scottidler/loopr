#![allow(clippy::unwrap_used)]

use std::path::Path;
use std::sync::Arc;

use telemetry::Trace;
use tempfile::TempDir;

use super::*;

fn context(dir: &TempDir) -> CallContext {
    CallContext {
        role: Some("implementer".to_string()),
        trace: Some(Arc::new(Trace::new(dir.path().join("trace.jsonl")))),
        ..CallContext::default()
    }
}

fn lines(dir: &Path) -> Vec<Value> {
    std::fs::read_to_string(dir.join("trace.jsonl"))
        .unwrap_or_default()
        .lines()
        .map(|l| serde_json::from_str::<Value>(l).unwrap()["data"].take())
        .collect()
}

#[test]
fn stage_that_ends_well_leaves_its_input_and_its_output() {
    let dir = TempDir::new().unwrap();
    let mut run = StageRun::new(context(&dir), "integrate").with_try(2);
    run.input("bundle", "bd-1");
    assert_eq!(lines(dir.path()), Vec::<Value>::new());
    run.start();
    assert_eq!(
        lines(dir.path()),
        [json!({ "stage": "integrate", "event": "input", "try": 2, "input": { "bundle": "bd-1" } })],
        "the input is on disk before the stage runs"
    );
    run.finish("tick", &Ok(Ok::<_, String>("tk-1")));
    drop(run);
    let written = lines(dir.path());
    assert_eq!(written.len(), 2);
    assert_eq!(
        written[1],
        json!({ "stage": "integrate", "event": "output", "try": 2,
                "outcome": "ok", "output": { "tick": "tk-1" }, "error": null })
    );
}

/// A stage that fails before its input is complete: what is known is written.
#[test]
fn stage_that_fails_before_it_starts_leaves_both_lines() {
    let dir = TempDir::new().unwrap();
    let mut run = StageRun::new(context(&dir), "implement");
    run.input("base_commit", "abc");
    run.output("partial", &1);
    run.fail("no worktree");
    drop(run);
    let written = lines(dir.path());
    assert_eq!(written.len(), 2);
    assert_eq!(written[0]["input"], json!({ "base_commit": "abc" }));
    assert_eq!(written[1]["outcome"], "error");
    assert_eq!(written[1]["error"], "no worktree");
    assert_eq!(written[1]["output"], json!({ "partial": 1 }));
}

#[test]
fn stage_that_is_dropped_says_that_it_was_stopped() {
    let dir = TempDir::new().unwrap();
    drop(StageRun::new(context(&dir), "implement"));
    let written = lines(dir.path());
    assert_eq!(written.len(), 2);
    assert_eq!(written[0]["event"], "input");
    assert_eq!(written[1]["outcome"], "stopped");
}

#[tokio::test]
async fn stage_that_panics_keeps_the_message_and_goes_on_panicking() {
    let dir = TempDir::new().unwrap();
    let kept = context(&dir);
    let outer = catch_panic(async {
        let mut run = StageRun::new(kept, "decompose");
        run.start();
        let caught = catch_panic(async {
            tokio::task::yield_now().await;
            panic!("model gone")
        })
        .await;
        run.or_panic::<()>(caught)
    })
    .await;
    assert_eq!(panic_message(&*outer.unwrap_err()), "model gone");
    let written = lines(dir.path());
    assert_eq!(written.len(), 2);
    assert_eq!(written[1]["outcome"], "panic");
    assert_eq!(written[1]["error"], "model gone");
}

/// A panic that no one catches inside the run.
#[tokio::test]
async fn stage_that_is_dropped_by_a_panic_says_so() {
    let dir = TempDir::new().unwrap();
    let kept = context(&dir);
    let result = catch_panic(async {
        let _run = StageRun::new(kept, "review");
        panic!("boom")
    })
    .await;
    assert!(result.is_err());
    let written = lines(dir.path());
    assert_eq!(written.len(), 2);
    assert_eq!(written[1]["outcome"], "panic");
}
