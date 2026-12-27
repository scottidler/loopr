//! `submit_decomposition` tool schema plus the `DecomposeChild` /
//! `DecomposeResponse` shapes the LLM's tool-use input deserializes
//! into.
//!
//! The plan's items are named by number and range, because one entry per item
//! would cost several times the output tokens. `owners` checks them.

use serde::Deserialize;
use serde::de::{DeserializeOwned, IgnoredAny};
use serde_json::{Value, json};

use llm::ToolSchema;

/// The model's per-child item. Field names match the schema. Optional
/// arrays default to empty so the LLM may omit them when a Work has
/// no deps or no pre-extracted AC.
#[derive(Debug, Clone, Deserialize)]
pub(crate) struct DecomposeChild {
    pub title: String,
    #[serde(default)]
    pub content: String,
    #[serde(default)]
    pub dependencies: Vec<String>,
    #[serde(default)]
    pub acceptance_criteria: Vec<String>,
    /// Files this Work is expected to create or modify, relative to
    /// the worktree root. Used as the staging allow-list at commit
    /// time and as the propose-time scope gate (Phase 14). Required:
    /// an empty (or omitted) `files` is rejected at validation via the
    /// retry-with-error path. `#[serde(default)]` is kept so an omitted
    /// key routes through that same clear `EmptyFiles` message rather
    /// than a generic deserialize failure.
    #[serde(default)]
    pub files: Vec<String>,
    #[serde(default)]
    pub plan_requirements: Vec<RequirementEntry>,
    /// Numbers and ranges, such as "21-24".
    #[serde(default)]
    pub plan_criteria: Vec<String>,
}

#[derive(Debug, Clone, Deserialize)]
pub(crate) struct RequirementEntry {
    /// Numbers and ranges, such as "21-24".
    #[serde(default)]
    pub items: Vec<String>,
    /// Which part of the items this Work builds.
    #[serde(default)]
    pub part: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
pub(crate) struct BackgroundEntry {
    /// Numbers and ranges, such as "21-24".
    #[serde(default)]
    pub items: Vec<String>,
    #[serde(default)]
    pub reason: String,
}

/// The top-level shape of the tool call's `input` JSON.
#[derive(Debug, Deserialize)]
pub(crate) struct DecomposeResponse {
    pub children: Vec<DecomposeChild>,
    /// The items that no Work owns.
    #[serde(default)]
    pub background: Vec<BackgroundEntry>,
}

/// Read the input of the tool call.
pub(crate) fn read_reply(input: &Value) -> Result<DecomposeResponse, String> {
    read_with_list(input, "children")
}

/// Read `input`, whose field `list` is an array. A model can send that one as a string
/// with JSON in it, and the string can go on to the end of the call, with `background`
/// inside. Such a string is read when it is whole as it stands. Nothing is repaired.
pub(crate) fn read_with_list<T: DeserializeOwned>(input: &Value, list: &str) -> Result<T, String> {
    let Some(text) = input[list].as_str() else {
        return serde_json::from_value(input.clone()).map_err(|e| e.to_string());
    };
    let response = read_list_text(input, list, text)
        .map_err(|e| format!("`{list}` has to be an array. It is a string, and its text cannot be read: {e}"))?;
    tracing::warn!(
        text_chars = text.len(),
        "decomposer: `{list}` came as a string with JSON in it, and was read"
    );
    Ok(response)
}

fn read_list_text<T: DeserializeOwned>(input: &Value, list: &str, text: &str) -> serde_json::Result<T> {
    // The text goes to the types as it stands: as a `Value`, the last of two equal fields
    // would win without a word.
    match serde_json::from_str::<IgnoredAny>(text) {
        Ok(_) => {
            let others = input
                .as_object()
                .into_iter()
                .flatten()
                .filter(|(name, _)| *name != list);
            let others = others.map(|(name, value)| format!(",{}:{value}", Value::from(name.as_str())));
            serde_json::from_str(&format!("{{\"{list}\":{text}{}}}", others.collect::<String>()))
        }
        // With a `background` beside it, a second one inside would be a guess.
        Err(e) if !input["background"].is_null() => Err(e),
        // `[...],"background":[...]}` is the rest of an object. A field that
        // is there twice is an error.
        Err(_) => serde_json::from_str(&format!("{{\"{list}\":{text}")),
    }
}

/// The schema of a list of item numbers.
pub(crate) fn item_numbers() -> Value {
    json!({
        "type": "array",
        "items": {"type": "string"},
        "description": "Item numbers of the Plan and ranges of them, such as [\"21-24\", \"60\"]"
    })
}

/// Build the `submit_decomposition` tool schema.
pub(crate) fn submit_decomposition_schema() -> ToolSchema {
    ToolSchema {
        name: "submit_decomposition".to_string(),
        description: "Submit the decomposed child Works. Call this exactly once with all children.".to_string(),
        input_schema: json!({
            "type": "object",
            "additionalProperties": false,
            "properties": {
                "children": {
                    "type": "array",
                    "description": "The decomposed child Works",
                    "items": {
                        "type": "object",
                        "additionalProperties": false,
                        "properties": {
                            "title": {
                                "type": "string",
                                "description": "Short descriptive title of the Work"
                            },
                            "content": {
                                "type": "string",
                                "description": "Full markdown content of the Work"
                            },
                            "dependencies": {
                                "type": "array",
                                "items": {"type": "string"},
                                "description": "Titles of sibling Works this one depends on"
                            },
                            "acceptance_criteria": {
                                "type": "array",
                                "items": {"type": "string"},
                                "description": "Concrete, testable assertions for this Work"
                            },
                            "files": {
                                "type": "array",
                                "items": {"type": "string"},
                                "description": "Files this Work will create or modify (paths relative to repo root). REQUIRED and non-empty: the implementer's commit is restricted to these paths and a bundle touching any path outside them is rejected at propose time. A directory prefix (trailing slash, e.g. `src/foo/`) scopes everything under it."
                            },
                            "plan_requirements": {
                                "type": "array",
                                "description": "The items of the Plan that this Work must meet, except those in plan_criteria",
                                "items": {
                                    "type": "object",
                                    "additionalProperties": false,
                                    "properties": {
                                        "items": item_numbers(),
                                        "part": {
                                            "type": "string",
                                            "description": "One line: which part of these items this Work builds. Empty only when no other Work owns one of them; \"all of it\" is a valid part."
                                        }
                                    },
                                    "required": ["items", "part"]
                                }
                            },
                            "plan_criteria": {
                                "type": "array",
                                "items": {"type": "string"},
                                "description": "The items of the Plan that are acceptance criteria of this Work: numbers and ranges, such as [\"21-24\", \"60\"]. Never a table, a quote or a fenced block."
                            }
                        },
                        "required": ["title", "content", "dependencies", "acceptance_criteria", "files", "plan_requirements", "plan_criteria"]
                    }
                },
                "background": {
                    "type": "array",
                    "description": "The items of the Plan that no Work owns, each with the reason",
                    "items": {
                        "type": "object",
                        "additionalProperties": false,
                        "properties": {
                            "items": item_numbers(),
                            "reason": {
                                "type": "string",
                                "description": "One line: why nothing has to be built or checked for these items"
                            }
                        },
                        "required": ["items", "reason"]
                    }
                }
            },
            "required": ["children", "background"]
        }),
        strict: true,
    }
}

#[cfg(test)]
mod tests;
