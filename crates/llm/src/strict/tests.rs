use serde_json::json;

use super::*;

fn tool(input_schema: Value) -> ToolSchema {
    ToolSchema {
        name: "submit".to_string(),
        description: String::new(),
        input_schema,
        strict: true,
    }
}

fn object(properties: Value, required: &[&str]) -> Value {
    json!({"type": "object", "properties": properties, "required": required, "additionalProperties": false})
}

#[test]
fn a_schema_that_the_api_takes_has_no_faults() {
    let inner = object(json!({"use": {"type": "string", "enum": ["a", "b"]}}), &["use"]);
    let list = json!({"type": "array", "minItems": 1, "items": inner, "description": "all"});
    let schema = object(
        json!({"list": list, "either": {"anyOf": [{"type": "null"}, {"type": "string"}]}}),
        &["list"],
    );
    assert_eq!(strict_faults(&[tool(schema)]), Vec::<String>::new());
}

#[test]
fn each_thing_that_the_api_refuses_is_named_with_its_place() {
    let open = json!({"type": "object", "properties": {}});
    for (field, expected) in [
        (open.clone(), "submit.x: `additionalProperties` has to be false"),
        (
            json!({"type": "array", "items": open}),
            "submit.x[]: `additionalProperties` has to be false",
        ),
        (
            json!({"type": "array", "maxItems": 3}),
            "submit.x: `maxItems` is not possible",
        ),
        (
            json!({"type": "integer", "minimum": 1}),
            "submit.x: `minimum` is not possible",
        ),
        (json!({"oneOf": []}), "submit.x: `oneOf` is not possible"),
        (json!({"$ref": "#"}), "submit.x: `$ref` is not possible"),
        (
            json!({"anyOf": [{"maxLength": 3}]}),
            "submit.x: `maxLength` is not possible",
        ),
        (
            json!({"type": "array", "minItems": 2}),
            "submit.x: `minItems` can only be 0 or 1",
        ),
        (object(json!({}), &["y"]), "submit.x: `y` is required and not described"),
        (json!(true), "submit.x: the schema is no object"),
    ] {
        let schema = object(json!({"x": field}), &["x"]);
        assert_eq!(strict_faults(&[tool(schema.clone())]), [expected]);
        let mut loose = tool(schema);
        loose.strict = false;
        assert_eq!(strict_faults(&[loose]), Vec::<String>::new());
    }
}

#[test]
fn the_limits_are_those_of_a_whole_request() {
    let with = |count: usize, field: Value, required: bool| {
        let names: Vec<String> = (0..count).map(|n| format!("f{n}")).collect();
        let fields: serde_json::Map<String, Value> = names.iter().map(|n| (n.clone(), field.clone())).collect();
        let names: Vec<&str> = names.iter().filter(|_| required).map(String::as_str).collect();
        tool(object(fields.into(), &names))
    };
    let text = json!({"type": "string"});
    let either = json!({"type": ["string", "null"]});
    let twice = |tool: ToolSchema| strict_faults(&[tool.clone(), tool]);
    assert_eq!(twice(with(12, text.clone(), false)), Vec::<String>::new());
    assert_eq!(
        twice(with(13, text.clone(), false)),
        ["26 optional fields, and at most 24 are possible"]
    );
    assert_eq!(twice(with(8, either.clone(), true)), Vec::<String>::new());
    assert_eq!(
        twice(with(9, either, true)),
        ["18 fields with several types, and at most 16 are possible"]
    );
    let many = vec![with(1, text, true); 21];
    assert_eq!(strict_faults(&many[..20]), Vec::<String>::new());
    assert_eq!(strict_faults(&many), ["21 strict tools, and at most 20 are possible"]);
}
