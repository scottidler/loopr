//! What the API takes as the schema of a strict tool, from its documentation as read on
//! 2026-12-27. It answers any other one with a 400, so the crate that writes a strict schema
//! checks it in a test.

use std::collections::BTreeSet;

use serde_json::Value;

use crate::tool::ToolSchema;

const MAX_TOOLS: usize = 20;
const MAX_OPTIONAL: usize = 24;
const MAX_UNIONS: usize = 16;

/// `$ref` is legal when nothing is recursive. No tool of loopr needs it.
const KEYWORDS: &[&str] = &[
    "additionalProperties",
    "allOf",
    "anyOf",
    "const",
    "default",
    "description",
    "enum",
    "format",
    "items",
    "minItems",
    "pattern",
    "properties",
    "required",
    "title",
    "type",
];

#[derive(Default)]
struct Found {
    faults: Vec<String>,
    optional: usize,
    unions: usize,
}

/// Why the API would refuse `tools` in one request. Only the strict ones count.
pub fn strict_faults(tools: &[ToolSchema]) -> Vec<String> {
    let mut found = Found::default();
    let strict = || tools.iter().filter(|tool| tool.strict);
    for tool in strict() {
        found.read(&tool.input_schema, &tool.name);
    }
    let limits = [
        ("strict tools", strict().count(), MAX_TOOLS),
        ("optional fields", found.optional, MAX_OPTIONAL),
        ("fields with several types", found.unions, MAX_UNIONS),
    ];
    let above = limits.into_iter().filter(|(_, count, most)| count > most);
    let above = above.map(|(what, count, most)| format!("{count} {what}, and at most {most} are possible"));
    found.faults.extend(above);
    found.faults
}

impl Found {
    fn read(&mut self, schema: &Value, at: &str) {
        let Some(fields) = schema.as_object() else {
            return self.faults.push(format!("{at}: the schema is no object"));
        };
        let unknown = fields.keys().filter(|keyword| !KEYWORDS.contains(&keyword.as_str()));
        self.faults
            .extend(unknown.map(|keyword| format!("{at}: `{keyword}` is not possible")));
        if schema["minItems"].as_u64().is_some_and(|least| least > 1) {
            self.faults.push(format!("{at}: `minItems` can only be 0 or 1"));
        }
        self.unions += usize::from(schema["type"].is_array() || schema["anyOf"].is_array());

        let properties = schema["properties"].as_object();
        if schema["type"] == "object" || properties.is_some() {
            if schema["additionalProperties"] != false {
                self.faults
                    .push(format!("{at}: `additionalProperties` has to be false"));
            }
            let required: BTreeSet<&str> = names(&schema["required"]);
            let known: BTreeSet<&str> = properties
                .into_iter()
                .flatten()
                .map(|(name, _)| name.as_str())
                .collect();
            let unknown = required.difference(&known);
            self.faults
                .extend(unknown.map(|name| format!("{at}: `{name}` is required and not described")));
            self.optional += known.difference(&required).count();
        }
        for (name, property) in properties.into_iter().flatten() {
            self.read(property, &format!("{at}.{name}"));
        }
        if let Some(items) = fields.get("items") {
            self.read(items, &format!("{at}[]"));
        }
        for list in ["allOf", "anyOf"] {
            for option in schema[list].as_array().into_iter().flatten() {
                self.read(option, at);
            }
        }
    }
}

fn names(list: &Value) -> BTreeSet<&str> {
    list.as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .collect()
}

#[cfg(test)]
mod tests;
