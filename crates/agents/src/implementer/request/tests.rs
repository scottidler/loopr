#![allow(clippy::unwrap_used)]

use super::*;

fn refusal(tool: &str, input: Value) -> String {
    let request = Request::new(tool, &input);
    // The trace shows what came.
    match request.action {
        AgentAction::RunTool {
            tool: name,
            input: kept,
        } => assert_eq!((name.as_str(), kept), (tool, input)),
        other => panic!("not as it came: {other:?}"),
    }
    request.refusal.expect("must not run")
}

#[test]
fn request_of_an_action_tool_is_that_action() {
    let action = |tool: &str, input: Value| {
        let request = Request::new(tool, &input);
        assert_eq!(request.refusal, None);
        serde_json::to_value(request.action).unwrap()
    };
    for (tool, input) in [
        ("commit_changes", json!({ "message": "m" })),
        ("propose_bundle", json!({ "claims": ["a", "b"] })),
        ("done", json!({ "message": "m" })),
        ("need_help", json!({ "reason": "r" })),
    ] {
        let mut expected = input.clone();
        expected["type"] = json!(tool);
        assert_eq!(action(tool, input), expected);
    }
    // Neither an own `type` nor the tag of another action changes the tool.
    let input = json!({ "type": "done", "message": "m" });
    assert_eq!(
        action("commit_changes", input),
        json!({ "type": "commit_changes", "message": "m" })
    );
    let nested = json!({ "tool": "bash", "input": {} });
    assert_eq!(
        action("run_tool", nested.clone()),
        json!({ "type": "run_tool", "tool": "run_tool", "input": nested })
    );
}

#[test]
fn request_whose_input_does_not_fit_says_what_is_wrong() {
    let why = refusal("propose_bundle", json!({ "claim": "x" }));
    assert!(
        why.contains("`propose_bundle` did not run") && why.contains("missing field `claims`"),
        "{why}"
    );
}

#[test]
fn request_whose_input_is_no_object_quotes_its_first_500_characters() {
    let quoted = |input: Value| {
        let why = refusal("write", input);
        let (start, quote) = why.split_once("The input started with: ").unwrap();
        assert!(start.starts_with("`write` did not run, invalid input: it is not a JSON object."));
        quote.to_string()
    };
    assert_eq!(quoted(json!("{\"path\": \"a")), "{\"path\": \"a");
    assert_eq!(quoted(json!([1, 2])), "[1,2]");
    let at_the_limit = "\u{e9}".repeat(500);
    assert_eq!(quoted(json!(at_the_limit)), at_the_limit);
    assert_eq!(quoted(json!(format!("{at_the_limit}x"))), at_the_limit);
}

#[test]
fn schema_of_every_action_tool_names_its_required_fields() {
    let schemas = schemas(&[], false);
    let required: Vec<(&str, &Value)> = schemas
        .iter()
        .map(|schema| (schema.name.as_str(), &schema.input_schema["required"]))
        .collect();
    assert_eq!(
        required,
        [
            ("commit_changes", &json!(["message"])),
            ("propose_bundle", &json!(["claims"])),
            ("done", &json!(["message"])),
            ("need_help", &json!(["reason"])),
        ]
    );
    for schema in &schemas {
        assert_eq!(schema.input_schema["type"], "object");
        assert!(!schema.description.is_empty());
    }
}
