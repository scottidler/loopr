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

fn call(input: Value) -> String {
    describe(&tool("read", input), Path::new("/wt")).call
}

#[test]
fn one_file_has_one_name_however_the_agent_wrote_it() {
    let dir = tempfile::tempdir().unwrap();
    let link = dir.path().join("link");
    std::fs::create_dir(dir.path().join("wt")).unwrap();
    std::os::unix::fs::symlink(dir.path().join("wt"), &link).unwrap();
    let resolved = dir.path().join("wt").canonicalize().unwrap().join("src/a.rs");
    let full = link.join("src/a.rs");
    for path in [
        "src/a.rs",
        "./src/a.rs",
        "src/x/../a.rs",
        full.to_str().unwrap(),
        resolved.to_str().unwrap(),
    ] {
        assert_eq!(relative_path(path, &link), "src/a.rs", "{path}");
    }
    assert_eq!(relative_path("/etc/hosts", &link), "/etc/hosts");
}

#[test]
fn a_read_call_is_its_path_and_lines_with_the_defaults_filled_in() {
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
    let label = |action: &AgentAction| describe(action, Path::new("/wt")).label;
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

#[test]
fn only_a_successful_read_or_change_names_its_file() {
    let scope = [];
    let mut log = TurnLog::new(Path::new("/wt"), &scope, LIMITS);
    log.begin(1);
    let write = tool("write", serde_json::json!({"path": "a.rs", "content": "x"}));
    log.succeeded(&read("a.rs"), "body".into(), false);
    log.failed(&read("a.rs"), "gone".into(), false);
    log.succeeded(&write, "ok".into(), false);
    log.failed(&write, "denied".into(), false);
    let files: Vec<(Option<&str>, usize)> = log.turns()[0]
        .results
        .iter()
        .map(|r| (r.read.as_deref(), r.changed.len()))
        .collect();
    assert_eq!(files, vec![(Some("a.rs"), 0), (None, 0), (None, 1), (None, 0)]);
}

#[test]
fn a_command_that_changed_the_scope_changes_every_read_inside_it() {
    let scope = ["src/".to_string()];
    let mut log = TurnLog::new(Path::new("/wt"), &scope, LIMITS);
    log.begin(1);
    for path in ["src/a.rs", "./src/a.rs", "src/b.rs", "Cargo.toml"] {
        log.succeeded(&read(path), "body".into(), false);
    }
    log.begin(2);
    let bash = tool("bash", serde_json::json!({"command": "cargo fmt"}));
    log.succeeded(&bash, "".into(), true);
    log.succeeded(&bash, "".into(), false);
    let results = &log.turns()[1].results;
    assert_eq!(results[0].changed, vec!["src/a.rs", "src/b.rs"]);
    assert!(results[1].changed.is_empty());
}

#[test]
fn a_first_try_leaves_a_result_only_when_it_changed_files() {
    let scope = ["src/".to_string()];
    let mut log = TurnLog::new(Path::new("/wt"), &scope, LIMITS);
    log.begin(1);
    log.succeeded(&read("src/a.rs"), "body".into(), false);
    let bash = tool("bash", serde_json::json!({"command": "x"}));
    log.failed_first_try(&bash, "broken", false);
    assert_eq!(log.turns()[0].results.len(), 1);
    log.failed_first_try(&bash, "broken", true);
    assert_eq!(log.turns()[0].results[1].changed, vec!["src/a.rs"]);
}

#[test]
fn outcomes_hold_the_current_turn_uncut_and_in_order() {
    let scope = [];
    let mut log = TurnLog::new(Path::new("/wt"), &scope, LIMITS);
    log.begin(1);
    log.note("from turn 1".into());
    log.begin(2);
    let long = "x".repeat(50);
    log.succeeded(&read("a.rs"), long.clone(), false);
    log.note("committed abc".into());
    log.failed(&read("b.rs"), "gone".into(), false);
    assert_eq!(log.outcomes(), [long, "committed abc".to_string(), "gone".to_string()]);
    assert_eq!(log.turns()[1].results[0].output.len(), 10);
    assert_eq!(log.turns()[0].notes, vec!["from turn 1"]);
}
