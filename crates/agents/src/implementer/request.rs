//! The tools that the model is offered, and a request for one as an action.

use serde_json::{Value, json};

use llm::ToolSchema;

use super::ask;
use crate::action::AgentAction;

/// Comes before the part of an error that can quote the input. The tools' own
/// errors have it too (`tools::ToolError::InvalidInput`).
pub(super) const INVALID_INPUT: &str = "invalid input";

/// How much of an input that is not an object goes back to the model.
const QUOTED_INPUT_CHARS: usize = 500;

/// The tools that `dispatch.rs` carries out itself. The names are the serde tags
/// of `AgentAction`.
const ACTION_TOOLS: [&str; 4] = ["commit_changes", "propose_bundle", "done", "need_help"];

/// `work_tools`, then `request_files` when `may_ask_for_files`, then the four that commit
/// or end the attempt. The order is always the same, because the prompt cache starts with
/// the tools.
pub(super) fn schemas(work_tools: &[tools::ToolSchema], may_ask_for_files: bool) -> Vec<ToolSchema> {
    let work_tools = work_tools.iter().map(|tool| ToolSchema {
        name: tool.name.to_string(),
        description: tool.description.to_string(),
        input_schema: tool.input_schema.clone(),
        strict: false,
    });
    let ask = may_ask_for_files.then(|| ToolSchema {
        name: ask::TOOL.to_string(),
        description: format!(
            "Ask the Director for files that you have to change and that are not in Allowed Files, 1 to {} per call. The \
             answer comes as the result, and you go on in this attempt. Nothing after it in the same reply runs. \
             Reading a file needs no permission, and neither does a new file: create it with `write`, and ask for it \
             only when `write` says that the Director has to decide.",
            ask::MAX_FILES
        ),
        input_schema: ask::input_schema(),
        strict: false,
    });
    let text = |what: &str| json!({ "type": "string", "description": what });
    let action_tools = [
        (
            "Commit the changes in this Work's scope. Changes outside of it, and anything under `.loopr/`, are left \
             out and named in the result.",
            json!({ "message": text("The commit message.") }),
        ),
        (
            "Submit the work in this worktree as a Bundle for review, and end the attempt. Changes in scope that are \
             not committed yet are committed first. Refused when nothing differs from the base.",
            json!({ "claims": {
                "type": "array",
                "items": { "type": "string" },
                "description": "What the Bundle achieves, one claim each.",
            } }),
        ),
        (
            "End the attempt and declare that this Work needs no change at all. Refused when this worktree holds work.",
            json!({ "message": text("Why no change is needed.") }),
        ),
        (
            "End the attempt and ask a human for help. Its edits are kept for the next attempt.",
            json!({ "reason": text("The ambiguity or the blocker.") }),
        ),
    ];
    let action_tools = ACTION_TOOLS
        .into_iter()
        .zip(action_tools)
        .map(|(name, (description, properties))| ToolSchema {
            name: name.to_string(),
            description: description.to_string(),
            input_schema: json!({
                "type": "object",
                "required": properties.as_object().map(|fields| fields.keys().collect::<Vec<_>>()),
                "properties": properties,
            }),
            strict: false,
        });
    work_tools.chain(ask).chain(action_tools).collect()
}

/// What the model asked for.
pub(super) struct Request {
    pub(super) action: AgentAction,
    /// Why it must not run. The action then holds the input as it came.
    pub(super) refusal: Option<String>,
}

impl Request {
    pub(super) fn new(tool: &str, input: &Value) -> Self {
        let as_it_came = |refusal| Self {
            action: AgentAction::RunTool {
                tool: tool.to_string(),
                input: input.clone(),
            },
            refusal,
        };
        let Some(fields) = input.as_object() else {
            let written = input.as_str().map_or_else(|| input.to_string(), str::to_string);
            let start: String = written.chars().take(QUOTED_INPUT_CHARS).collect();
            return as_it_came(Some(format!(
                "`{tool}` did not run, {INVALID_INPUT}: it is not a JSON object. The input started with: {start}"
            )));
        };
        if !ACTION_TOOLS.contains(&tool) {
            return as_it_came(None);
        }
        let mut tagged = fields.clone();
        tagged.insert("type".to_string(), json!(tool));
        match serde_json::from_value(Value::Object(tagged)) {
            Ok(action) => Self { action, refusal: None },
            Err(e) => as_it_came(Some(format!(
                "`{tool}` did not run, {INVALID_INPUT}: it does not fit: {e}"
            ))),
        }
    }
}

#[cfg(test)]
mod tests;
