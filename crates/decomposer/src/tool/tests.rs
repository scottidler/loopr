use serde_json::json;

use crate::frame::submit_phases_schema;
use crate::goals::submit_owners_schema;

use super::{DecomposeResponse, read_reply, submit_decomposition_schema};

#[test]
fn schema_asks_for_the_owner_of_every_plan_item() {
    let schema = submit_decomposition_schema().input_schema;
    let work = &schema["properties"]["children"]["items"]["properties"];
    let requirement = &work["plan_requirements"]["items"];
    let background = &schema["properties"]["background"]["items"];
    for items in [
        &work["plan_criteria"],
        &requirement["properties"]["items"],
        &background["properties"]["items"],
    ] {
        assert_eq!(items["type"], "array", "{items}");
        assert_eq!(items["items"]["type"], "string", "{items}");
    }
    assert_eq!(requirement["required"], json!(["items", "part"]));
    assert_eq!(requirement["properties"]["part"]["type"], "string");
    assert_eq!(background["required"], json!(["items", "reason"]));
}

#[test]
fn reply_without_the_plan_items_still_parses() {
    let reply: DecomposeResponse = serde_json::from_value(json!({"children": [{"title": "A"}]})).expect("parses");
    assert!(reply.background.is_empty());
    assert!(reply.children[0].plan_requirements.is_empty() && reply.children[0].plan_criteria.is_empty());
}

/// The end of the only reply that came like this, from a paid run: the string
/// goes on behind the array, and `background` is inside.
const REST_OF_THE_CALL: &str = concat!(
    r####"[{"title":"Phase 1: Walker rewrite","content":"## Overview\n\nAdd `ignore = \"0.4\"`."},"####,
    r####"{"title":"Phase 2: Tests","plan_requirements":[{"items":["61"],"part":"all of it"}],"####,
    r####""plan_criteria":["62","63"]}],"background":[{"items":["1"],"reason":"Author/date/status metadata"},"####,
    r####"{"items":["117"],"reason":"Open questions section — empty, nothing to build"}]}"####,
);

#[test]
fn reply_with_children_as_a_string_is_read_to_its_end() {
    let reply = read_reply(&json!({"children": REST_OF_THE_CALL})).expect("reads");
    assert_eq!(reply.children.len(), 2);
    assert_eq!(reply.children[0].content, "## Overview\n\nAdd `ignore = \"0.4\"`.");
    assert_eq!(reply.children[1].plan_criteria, ["62", "63"]);
    assert_eq!(reply.background[1].items, ["117"]);
}

#[test]
fn reply_with_only_the_array_as_a_string_keeps_the_background_beside_it() {
    let background = json!([{"items": ["1"], "reason": "history"}]);
    let reply = read_reply(&json!({"children": r#"[{"title":"A"}]"#, "background": background})).expect("reads");
    assert_eq!(reply.children[0].title, "A");
    assert_eq!(reply.background[0].items, ["1"]);
}

#[test]
fn reply_with_a_string_that_is_not_whole_is_an_error() {
    let cut = &REST_OF_THE_CALL[..REST_OF_THE_CALL.len() - 1];
    let twice = format!("{},\"background\":[]}}", REST_OF_THE_CALL.trim_end_matches('}'));
    for text in [cut, &twice, "two Works", "", r#"{"title":"A"}"#, r#"[{"title":"A"}]}]"#] {
        let error = read_reply(&json!({"children": text})).expect_err(text);
        assert!(error.starts_with("`children` has to be an array."), "{error}");
    }
    // Two lists, and no way to tell which one is meant.
    let both = json!({"children": REST_OF_THE_CALL, "background": [{"items": ["2"], "reason": "history"}]});
    assert!(read_reply(&both).is_err());
}

/// The last of the two would win without a word.
#[test]
fn reply_with_a_field_twice_is_an_error() {
    for text in [
        r#"[{"title":"A","files":["src/a.rs"],"files":["src/"]}]"#,
        r#"[{"title":"A","plan_criteria":["1"],"plan_criteria":["2"]}]"#,
        r#"[{"title":"A","plan_requirements":[{"items":["1"],"items":["2"]}]}]"#,
    ] {
        for reply in [json!({"children": text}), json!({"children": text, "background": []})] {
            let error = read_reply(&reply).expect_err(text);
            assert!(error.contains("duplicate field"), "{error}");
        }
    }
}

#[test]
fn each_schema_is_strict_and_one_that_the_api_takes() {
    for tool in [
        submit_decomposition_schema(),
        submit_phases_schema(&["Phase 1"]),
        submit_owners_schema(&["Phase 1"]),
    ] {
        assert!(tool.strict, "{}", tool.name);
        assert_eq!(llm::strict_faults(std::slice::from_ref(&tool)), Vec::<String>::new());
        // In the paid check of 2026-12-27, no reply had the optional `background`.
        let has_optional = |schema: &serde_json::Value| {
            let count = |list: &serde_json::Value| list.as_array().map(Vec::len).unwrap_or_default();
            let fields = schema["properties"].as_object();
            fields.is_some_and(|fields| fields.len() != count(&schema["required"]))
        };
        let mut schemas = vec![&tool.input_schema];
        while let Some(schema) = schemas.pop() {
            assert!(!has_optional(schema), "{}: {schema}", tool.name);
            schemas.extend(
                schema["properties"]
                    .as_object()
                    .into_iter()
                    .flatten()
                    .map(|(_, field)| field),
            );
            schemas.extend(schema.get("items"));
        }
    }
}
