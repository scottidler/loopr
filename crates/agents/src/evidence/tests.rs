#![allow(clippy::unwrap_used)]

use serde_json::json;

use super::*;

fn tool(name: &str, input: serde_json::Value) -> AgentAction {
    AgentAction::RunTool {
        tool: name.to_string(),
        input,
    }
}

fn bash(log: &mut RunLog, command: &str, output: &str, exit_code: i32, timed_out: bool) {
    let result = json!({"combined_output": output, "exit_code": exit_code, "timed_out": timed_out, "stderr": ""});
    log.observe(
        &tool("bash", json!({"command": command})),
        &ActionResult::ToolOutput(result.to_string()),
        false,
    );
}

#[test]
fn failing_and_timed_out_runs_are_recorded_as_such() {
    let mut log = RunLog::default();
    bash(&mut log, "pytest", "1 failed", 1, false);
    bash(&mut log, "sleep 999", "", -1, true);
    let rec = log.into_recorded();
    assert_eq!((rec.runs[0].exit_code, rec.runs[0].timed_out), (1, false));
    assert_eq!((rec.runs[1].exit_code, rec.runs[1].timed_out), (-1, true));
}

#[test]
fn edit_clears_runs_and_dropped_count() {
    let mut log = RunLog::default();
    for i in 0..12 {
        bash(&mut log, &format!("echo {i}"), "", 0, false);
    }
    log.observe(
        &tool("edit", json!({})),
        &ActionResult::ToolOutput("{}".to_string()),
        false,
    );
    assert_eq!(log.into_recorded(), RecordedRuns::default());
}

#[test]
fn failed_write_and_read_tools_keep_runs() {
    let mut log = RunLog::default();
    bash(&mut log, "pytest", "ok", 0, false);
    log.observe(
        &tool("write", json!({})),
        &ActionResult::Error("denied".to_string()),
        false,
    );
    log.observe(
        &tool("read", json!({})),
        &ActionResult::ToolOutput("{}".to_string()),
        false,
    );
    assert_eq!(log.into_recorded().runs.len(), 1);
}

#[test]
fn failed_or_unreadable_bash_is_not_recorded() {
    let mut log = RunLog::default();
    let action = tool("bash", json!({"command": "sudo ls"}));
    log.observe(&action, &ActionResult::Error("denied".to_string()), false);
    log.observe(&action, &ActionResult::ToolOutput("not json".to_string()), false);
    assert_eq!(log.into_recorded(), RecordedRuns::default());
}

#[test]
fn long_output_keeps_the_tail() {
    let mut log = RunLog::default();
    bash(
        &mut log,
        "pytest",
        &format!("HEAD{}12 passed", "x".repeat(10_000)),
        0,
        false,
    );
    let tail = &log.into_recorded().runs[0].output_tail;
    assert!(tail.ends_with("12 passed"));
    assert!(tail.contains("earlier bytes omitted") && !tail.contains("HEAD"));
    assert!(tail.len() < RUN_OUTPUT_TAIL_BYTES + 64);
}

#[test]
fn a_bash_call_that_changed_files_clears_even_when_it_failed() {
    let mut log = RunLog::default();
    bash(&mut log, "pytest", "ok", 0, false);
    let action = tool("bash", json!({"command": "sed -i s/a/b/ main.py"}));
    log.observe(&action, &ActionResult::Error("tool failed".to_string()), true);
    assert_eq!(log.into_recorded(), RecordedRuns::default());
}
