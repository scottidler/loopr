use serde_json::json;

use super::{DecomposeResponse, submit_decomposition_schema};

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
    assert_eq!(requirement["required"], json!(["items"]), "a sole owner needs no part");
    assert_eq!(requirement["properties"]["part"]["type"], "string");
    assert_eq!(background["required"], json!(["items", "reason"]));
}

#[test]
fn reply_without_the_plan_items_still_parses() {
    let reply: DecomposeResponse = serde_json::from_value(json!({"children": [{"title": "A"}]})).expect("parses");
    assert!(reply.background.is_empty());
    assert!(reply.children[0].plan_requirements.is_empty() && reply.children[0].plan_criteria.is_empty());
}
