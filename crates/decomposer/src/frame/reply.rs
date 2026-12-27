//! The tool call that fills the frame of a planning doc.

use serde::Deserialize;
use serde_json::{Value, json};

use domain::SortedPath;
use llm::ToolSchema;

use crate::tool::{BackgroundEntry, RequirementEntry, item_numbers, read_with_list};

#[derive(Debug, Clone, Deserialize)]
pub(crate) struct DocReply {
    pub phases: Vec<FilledPhase>,
    /// The items about the whole doc that no phase owns.
    #[serde(default)]
    pub background: Vec<BackgroundEntry>,
}

#[derive(Debug, Clone, Default, Deserialize)]
pub(crate) struct FilledPhase {
    /// The heading of the phase, word for word.
    pub phase: String,
    #[serde(default)]
    pub brief: String,
    #[serde(default)]
    pub paths: Vec<SortedPath>,
    #[serde(default)]
    pub acceptance_criteria: Vec<String>,
    #[serde(default)]
    pub plan_requirements: Vec<RequirementEntry>,
    #[serde(default)]
    pub plan_criteria: Vec<String>,
}

pub(crate) fn read_doc_reply(input: &Value) -> Result<DocReply, String> {
    read_with_list(input, "phases")
}

/// `headings` are those of the phases of the doc. Every field is required: under a strict schema
/// the model leaves out what is optional, `background` above all.
pub(crate) fn submit_phases_schema(headings: &[&str]) -> ToolSchema {
    ToolSchema {
        name: "submit_phases".to_string(),
        description: "Submit what the phases of the planning doc need. Call this exactly once with all phases."
            .to_string(),
        input_schema: json!({
            "type": "object",
            "additionalProperties": false,
            "properties": {
                "phases": {
                    "type": "array",
                    "description": "One entry for each phase of the doc, and no other",
                    "items": {
                        "type": "object",
                        "additionalProperties": false,
                        "properties": {
                            "phase": {
                                "type": "string",
                                "enum": headings,
                                "description": "The heading of the phase"
                            },
                            "brief": {
                                "type": "string",
                                "description": "What the implementer needs to know beside the text of the phase, as markdown. Never a double quotation mark in it: use backticks"
                            },
                            "paths": {
                                "type": "array",
                                "description": "Every path that the phase names, and every other file that it has to change",
                                "items": {
                                    "type": "object",
                                    "additionalProperties": false,
                                    "properties": {
                                        "path": {
                                            "type": "string",
                                            "description": "Relative to the root of the repo. A folder ends in `/` and stands for everything in it"
                                        },
                                        "use": {
                                            "type": "string",
                                            "enum": ["change", "read", "example"],
                                            "description": "change: the phase creates, changes or deletes it, and may. read: it is needed and stays as it is. example: the text only mentions it"
                                        }
                                    },
                                    "required": ["path", "use"]
                                }
                            },
                            "acceptance_criteria": {
                                "type": "array",
                                "items": {"type": "string"},
                                "description": "Sharper criteria, only where the success criteria of the phase would let a wrong program pass"
                            },
                            "plan_requirements": {
                                "type": "array",
                                "description": "The numbered items that this phase must meet, except those in plan_criteria",
                                "items": {
                                    "type": "object",
                                    "additionalProperties": false,
                                    "properties": {
                                        "items": item_numbers(),
                                        "part": {
                                            "type": "string",
                                            "description": "One line: which part of these items this phase builds. Empty only when no other phase owns one of them"
                                        }
                                    },
                                    "required": ["items", "part"]
                                }
                            },
                            "plan_criteria": {
                                "type": "array",
                                "items": {"type": "string"},
                                "description": "The numbered acceptance criteria of the whole doc that this phase has to pass: numbers and ranges, such as [\"21-24\", \"60\"]"
                            }
                        },
                        "required": ["phase", "brief", "paths", "acceptance_criteria", "plan_requirements", "plan_criteria"]
                    }
                },
                "background": {
                    "type": "array",
                    "description": "The numbered items that no phase owns, each with the reason",
                    "items": {
                        "type": "object",
                        "additionalProperties": false,
                        "properties": {
                            "items": item_numbers(),
                            "reason": {
                                "type": "string",
                                "description": "One line: why no phase has to build or to check these items"
                            }
                        },
                        "required": ["items", "reason"]
                    }
                }
            },
            "required": ["phases", "background"]
        }),
        strict: true,
    }
}
