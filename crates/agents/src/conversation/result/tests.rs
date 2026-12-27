#![allow(clippy::unwrap_used)]

use std::path::Path;
use std::process::Command;
use std::sync::Arc;

use serde_json::json;

use super::*;

const NO_LIMIT: usize = usize::MAX;

fn text(tool: &str, input: Value, output: Value) -> ResultText {
    ResultText::of_tool(tool, &input, &output.to_string())
}

fn shown(tool: &str, input: Value, output: Value) -> String {
    text(tool, input, output).shown(NO_LIMIT)
}

fn read(offset: u64, lines_shown: usize, lines_total: usize, truncated: bool) -> String {
    let content = "x\n".repeat(lines_shown);
    let output = json!({
        "content": content, "lines_shown": lines_shown, "lines_total": lines_total, "truncated": truncated
    });
    let shown = shown("read", json!({"path": "a", "offset": offset}), output);
    shown.strip_prefix(&content).unwrap().to_string()
}

fn bash(output: &str, exit_code: i32, timed_out: bool, saved: Option<&str>) -> ResultText {
    let output = json!({
        "stdout": output, "stderr": "", "combined_output": output, "exit_code": exit_code, "duration_ms": 9_900,
        "timed_out": timed_out, "truncated": saved.is_some(), "persisted_output_path": saved,
    });
    text("bash", json!({"command": "x"}), output)
}

fn grep(matches: &[&str], stderr: &str, exit_code: i32) -> ResultText {
    let output = json!({
        "matches": matches, "stderr": stderr, "combined_output": "", "exit_code": exit_code,
        "truncated": false, "persisted_output_path": null,
    });
    text("grep", json!({"pattern": "x"}), output)
}

async fn run(dir: &Path, tool: &str, input: Value) -> ResultText {
    let ctx = tools::ToolContext {
        working_dir: dir.to_path_buf(),
        router: Arc::new(tools::LaneRouter::new(tools::SandboxMode::Off).unwrap()),
        sandbox: tools::SandboxMode::Off,
        path_deny_patterns: Vec::new(),
        bash_denylist: Arc::new(tools::BashDenylist::with_base()),
        persist_base: Some(dir.join("saved")),
        invocation_id: None,
    };
    let output = tools::dispatch(tool, input.clone(), &ctx).await.unwrap();
    ResultText::of_tool(tool, &input, &output.to_string())
}

/// The fields come from the real tools, so a renamed one fails here.
#[tokio::test]
async fn conversation_shows_each_real_tool_as_plain_text() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path().canonicalize().unwrap();
    assert!(
        tools::env::scrubbed(Command::new("git"))
            .args(["init", "-q"])
            .current_dir(&dir)
            .status()
            .unwrap()
            .success()
    );
    let at = dir.display();
    let cases = [
        (
            "write",
            json!({"path": "src/a.rs", "content": "one\ntwo\n"}),
            format!("wrote 8 bytes to {at}/src/a.rs"),
        ),
        (
            "edit",
            json!({"path": "src/a.rs", "old_string": "two", "new_string": "three"}),
            format!("replaced the text in {at}/src/a.rs, which now has 10 bytes"),
        ),
        (
            "read",
            json!({"path": "src/a.rs"}),
            "     1\tone\n     2\tthree\n".to_string(),
        ),
        (
            "read",
            json!({"path": "src/a.rs", "limit": 1}),
            "     1\tone\nlines 1-1 of 2, go on with offset 1".to_string(),
        ),
        ("grep", json!({"pattern": "three"}), format!("{at}/src/a.rs:2:three")),
        ("grep", json!({"pattern": "four"}), "no matches".to_string()),
        ("glob", json!({"pattern": "src/*.rs"}), "src/a.rs".to_string()),
        ("find", json!({"pattern": "a.*"}), "src/a.rs".to_string()),
        ("list", json!({}), "src/".to_string()),
        ("tree", json!({}), "src/\n  a.rs".to_string()),
        (
            "bash",
            json!({"command": "echo out; echo err >&2; exit 3"}),
            "out\nerr\nexit code 3".to_string(),
        ),
    ];
    for (tool, input, expected) in cases {
        let result = run(&dir, tool, input.clone()).await;
        assert!(!result.is_error(), "{tool} {input}");
        assert_eq!(result.shown(NO_LIMIT), expected, "{tool} {input}");
    }
}

#[tokio::test]
async fn conversation_shows_both_ends_of_a_long_command_and_where_the_rest_is() {
    let temp = tempfile::tempdir().unwrap();
    let command = "echo FIRST; yes 123456789 | head -n 10000; echo LAST";
    let result = run(temp.path(), "bash", json!({ "command": command })).await;
    // The second cut takes out the marker of the lane.
    let shown = result.shown(1_000);
    assert!(!shown.contains(tools::CUT_MARKER), "{shown}");
    assert!(shown.starts_with("FIRST\n") && shown.contains("\nLAST\n"), "{shown}");
    let (_, path) = shown.split_once("a command can read all of it from ").unwrap();
    let (path, ended) = path.split_once('\n').unwrap();
    assert_eq!(ended, "exit code 0");
    assert_eq!(std::fs::read_to_string(path).unwrap().lines().count(), 10_002);
}

#[test]
fn conversation_read_says_which_lines_it_shows() {
    assert_eq!(read(0, 700, 700, false), "");
    assert_eq!(read(0, 500, 700, true), "lines 1-500 of 700, go on with offset 500");
    assert_eq!(read(500, 200, 700, false), "lines 501-700 of 700");
    assert_eq!(read(900, 0, 700, false), "no lines at offset 900, the file has 700");
    assert_eq!(read(0, 0, 0, false), "the file is empty");
    // All lines that `read` could open, but not the whole file.
    let note = read(0, 700, 700, true);
    assert!(note.starts_with("lines 1-700, but the file is larger"), "{note}");
}

#[test]
fn conversation_red_command_is_no_failure_and_a_stopped_one_is() {
    let red = bash("1 failed", 101, false, None);
    assert_eq!(
        (red.shown(NO_LIMIT).as_str(), red.is_error()),
        ("1 failed\nexit code 101", false)
    );
    let stopped = bash("half", -1, true, None);
    assert!(stopped.is_error());
    assert_eq!(
        stopped.shown(NO_LIMIT),
        "half\nstopped at its time limit after 9 seconds, not finished"
    );
}

#[test]
fn conversation_grep_error_is_not_an_empty_search() {
    let broken = grep(&[], "grep: Unmatched [", 2);
    assert!(broken.is_error());
    assert_eq!(
        broken.shown(NO_LIMIT),
        "grep: Unmatched [\ngrep did not search everything, exit code 2"
    );
    assert!(grep(&["a:1:x"], "", -1).is_error());
    let partly = grep(&["a:1:x"], "grep: b: Permission denied", 2);
    assert!(!partly.is_error());
    assert!(
        partly
            .shown(NO_LIMIT)
            .starts_with("a:1:x\ngrep: b: Permission denied\n")
    );
}

#[test]
fn conversation_lists_say_how_much_is_left_out() {
    for (tool, field) in [("list", "entries"), ("tree", "entries"), ("find", "paths")] {
        let output = |names: Value, omitted: usize| json!({field: names, "omitted": omitted, "truncated": omitted > 0});
        assert_eq!(
            shown(tool, json!({}), output(json!(["a", "b"]), 7)),
            "a\nb\n7 more are not shown"
        );
        assert_ne!(shown(tool, json!({}), output(json!([]), 0)), NO_OUTPUT);
    }
}

#[test]
fn conversation_lists_say_what_git_could_not_read() {
    for (tool, field) in [("list", "entries"), ("tree", "entries"), ("find", "paths")] {
        let output = json!({field: ["a"], "omitted": 1, "truncated": true, "note": "git said: no"});
        assert_eq!(shown(tool, json!({}), output), "a\n1 more are not shown\ngit said: no");
    }
}

#[test]
fn conversation_cut_keeps_the_notes_and_says_how_to_see_the_rest() {
    let content = "l\n".repeat(500);
    let output = json!({"content": content, "lines_shown": 500, "lines_total": 700, "truncated": true});
    let result = text("read", json!({"path": "a"}), output);
    assert_eq!(result.chars(), 1_000, "the note counts against the limit");
    let shown = result.shown(100);
    assert!(shown.contains("900 of 1000 characters are missing"), "{shown}");
    assert!(shown.contains("`offset`"), "{shown}");
    assert!(
        shown.ends_with("l\nlines 1-500 of 700, go on with offset 500"),
        "{shown}"
    );
    assert!(bash(&content, 0, false, None).shown(100).contains(PRINT_LESS));
}

#[test]
fn conversation_unknown_output_is_shown_as_it_is() {
    for (tool, output) in [("bash", "no JSON"), ("read", r#"{"other": 1}"#), ("later", "{}")] {
        assert_eq!(ResultText::of_tool(tool, &json!({}), output).shown(NO_LIMIT), output);
    }
    assert_eq!(ResultText::plain("").shown(NO_LIMIT), NO_OUTPUT);
}

#[test]
fn conversation_a_note_about_the_syntax_stands_behind_a_write_and_an_edit() {
    for (tool, first) in [
        ("write", "wrote 3 bytes to a.json"),
        ("edit", "replaced the text in a.json, which now has 3 bytes"),
    ] {
        let mut output = json!({"path": "a.json", "bytes_written": 3});
        assert_eq!(shown(tool, json!({}), output.clone()), first);
        output["note"] = "this file does not parse".into();
        assert_eq!(
            shown(tool, json!({}), output),
            format!("{first}\nthis file does not parse. Until it is repaired, no later result says so again.")
        );
    }
}
