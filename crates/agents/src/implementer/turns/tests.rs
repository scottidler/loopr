#![allow(clippy::unwrap_used)]

use super::*;

const LIMITS: HistoryLimits = HistoryLimits {
    latest_turn_chars: 10,
    older_turns_chars: 10,
};

fn tool(name: &str, input: Value) -> AgentAction {
    AgentAction::RunTool {
        tool: name.to_string(),
        input,
    }
}

fn read(path: &str) -> AgentAction {
    tool("read", serde_json::json!({ "path": path }))
}

/// A log over a fresh worktree that holds `a.rs` ("one"), and that worktree.
fn log_over_a_worktree() -> (tempfile::TempDir, PathBuf, TurnLog) {
    let dir = tempfile::tempdir().unwrap();
    let worktree = dir.path().canonicalize().unwrap();
    std::fs::write(worktree.join("a.rs"), "one").unwrap();
    let log = TurnLog::new(&worktree, LIMITS);
    (dir, worktree, log)
}

fn changed(turns: &[TurnRecord]) -> Vec<bool> {
    let results = turns.iter().flat_map(|turn| &turn.results);
    results.map(|r| r.read.as_ref().unwrap().changed).collect()
}

#[test]
fn a_file_is_named_by_where_it_is_on_disk() {
    let (_dir, real, _) = log_over_a_worktree();
    std::fs::create_dir_all(real.join("sub/dir")).unwrap();
    std::fs::write(real.join("sub/a.rs"), "other").unwrap();
    std::os::unix::fs::symlink(real.join("sub/dir"), real.join("link")).unwrap();
    std::os::unix::fs::symlink(real.join("a.rs"), real.join("alias.rs")).unwrap();
    let beside = tempfile::tempdir().unwrap();
    let worktree = beside.path().join("wt");
    std::os::unix::fs::symlink(&real, &worktree).unwrap();

    let log = TurnLog::new(&worktree, LIMITS);
    let name = |path: &str| log.resolve(path).0;
    for path in [
        "a.rs",
        "./a.rs",
        "sub/../a.rs",
        "alias.rs",
        worktree.join("a.rs").to_str().unwrap(),
        real.join("a.rs").to_str().unwrap(),
    ] {
        assert_eq!(name(path), "a.rs", "{path}");
    }
    assert_eq!(name("link/../a.rs"), "sub/a.rs");
    assert_eq!(name("./absent.rs"), "absent.rs");
    assert_eq!(name(worktree.join("absent.rs").to_str().unwrap()), "absent.rs");
    assert_eq!(name("/"), "/");
}

#[test]
fn a_read_call_is_its_path_and_lines_with_the_defaults_filled_in() {
    let log = TurnLog::new(Path::new("/wt"), LIMITS);
    let call = |input| log.describe(&tool("read", input)).call;
    let plain = call(serde_json::json!({"path": "a.rs"}));
    assert_eq!(
        plain,
        call(serde_json::json!({"path": "./a.rs", "offset": 0, "limit": 500}))
    );
    assert_ne!(plain, call(serde_json::json!({"path": "a.rs", "offset": 500})));
    assert_ne!(plain, call(serde_json::json!({"path": "a.rs", "limit": 10})));
    assert_ne!(plain, call(serde_json::json!({"path": "b.rs"})));
}

#[test]
fn labels_say_what_ran() {
    let log = TurnLog::new(Path::new("/wt"), LIMITS);
    let label = |action: &AgentAction| log.describe(action).label;
    let paged = serde_json::json!({"path": "/wt/a.rs", "offset": 500, "limit": 20});
    assert_eq!(label(&tool("read", paged)), "read a.rs offset 500 limit 20");
    assert_eq!(label(&read("./a.rs")), "read a.rs");
    assert_eq!(
        label(&tool("write", serde_json::json!({"path": "a.rs", "content": "x"}))),
        "write a.rs"
    );
    assert_eq!(
        label(&tool("bash", serde_json::json!({"command": "cargo test"}))),
        "bash cargo test"
    );
    assert_eq!(
        label(&tool("grep", serde_json::json!({"pattern": "fn"}))),
        r#"grep {"pattern":"fn"}"#
    );
    assert_eq!(label(&AgentAction::ProposeBundle { claims: vec![] }), "propose_bundle");
}

#[tokio::test]
async fn only_a_successful_read_names_its_file() {
    let (_dir, _, mut log) = log_over_a_worktree();
    log.begin(1);
    log.ran(&read("a.rs"), r#"{"content":"", "lines_shown": 7}"#.into())
        .await;
    log.failed(&read("a.rs"), "gone".into()).await;
    let write = tool("write", serde_json::json!({"path": "a.rs", "content": "x"}));
    log.ran(&write, "ok".into()).await;
    let results = &log.current_turns().await[0].results;
    let file = FileRead {
        path: "a.rs".to_string(),
        lines: 7,
        changed: false,
    };
    assert_eq!(results[0].read, Some(file));
    assert!(results[1].read.is_none() && results[2].read.is_none());
}

#[tokio::test]
async fn a_read_is_old_while_the_file_holds_something_else() {
    let (_dir, worktree, mut log) = log_over_a_worktree();
    let file = worktree.join("a.rs");
    log.begin(1);
    log.ran(&read("a.rs"), "one".into()).await;
    assert_eq!(changed(log.current_turns().await), [false]);

    std::fs::write(&file, "two").unwrap();
    log.ran(&read("a.rs"), "two".into()).await;
    assert_eq!(changed(log.current_turns().await), [true, false]);

    std::fs::write(&file, "one").unwrap();
    assert_eq!(changed(log.current_turns().await), [false, true]);

    std::fs::remove_file(&file).unwrap();
    assert_eq!(changed(log.current_turns().await), [true, true]);
}

#[tokio::test]
async fn a_read_that_could_not_be_hashed_is_old() {
    let (_dir, _, mut log) = log_over_a_worktree();
    log.begin(1);
    log.ran(&read("absent.rs"), "text".into()).await;
    assert_eq!(changed(log.current_turns().await), [true]);
}

#[tokio::test]
async fn outdated_in_prompt_names_only_text_that_the_prompt_shows() {
    let (_dir, worktree, mut log) = log_over_a_worktree();
    for name in ["big.rs", "same.rs", "later.rs"] {
        std::fs::write(worktree.join(name), "one").unwrap();
    }
    log.begin(1);
    log.ran(&read("a.rs"), "old text".into()).await;
    log.ran(&read("big.rs"), "more than ten".into()).await;
    std::fs::write(worktree.join("a.rs"), "two").unwrap();
    log.ran(&read("a.rs"), "new".into()).await;
    log.ran(&read("same.rs"), "one".into()).await;
    log.current_turns().await;
    log.begin(2);
    // Now the prompt of a third turn: `big.rs` has no room, and the first read
    // of `a.rs` is old already.
    log.current_turns().await;
    log.begin(3);
    log.ran(&read("later.rs"), "one".into()).await;
    assert!(log.outdated_in_prompt().await.is_empty());

    for name in ["a.rs", "big.rs", "later.rs"] {
        std::fs::write(worktree.join(name), "three").unwrap();
    }
    assert_eq!(log.outdated_in_prompt().await, ["a.rs"]);
}

#[tokio::test]
async fn a_command_that_timed_out_did_not_succeed() {
    let (_dir, _, mut log) = log_over_a_worktree();
    log.begin(1);
    let bash = tool("bash", serde_json::json!({"command": "x"}));
    log.ran(&bash, r#"{"exit_code": -1, "timed_out": true}"#.into()).await;
    log.ran(&bash, r#"{"exit_code": 1, "timed_out": false}"#.into()).await;
    let results = &log.current_turns().await[0].results;
    assert!(!results[0].succeeded && results[1].succeeded);
}

#[tokio::test]
async fn outcomes_hold_the_current_turn_uncut_and_in_order() {
    let (_dir, _, mut log) = log_over_a_worktree();
    log.begin(1);
    log.note("from turn 1".into());
    log.begin(2);
    let long = "x".repeat(50);
    log.ran(&read("a.rs"), long.clone()).await;
    log.note("committed abc".into());
    log.failed(&read("b.rs"), "gone".into()).await;
    assert_eq!(log.outcomes(), [long, "committed abc".to_string(), "gone".to_string()]);
    let turns = log.current_turns().await;
    assert_eq!(turns[1].results[0].output.len(), 10);
    assert_eq!(turns[0].notes, vec!["from turn 1"]);
}
