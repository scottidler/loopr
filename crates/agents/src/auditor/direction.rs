//! What follows a repair that failed: the Director says why it failed, and then orders
//! another one, asks the operator about the plan, or gives up.
//!
//! The answer is returned and not written into the audit. The caller saves it only when
//! nothing has changed while the Director was working.

use std::collections::BTreeSet;

use context::{ContextBuilder, DirectionRequest, RepairHistory};
use domain::{Audit, Direction, DirectionAnswer, ProposedChange, RedCheck, ReviewerJob, ReviewerOutcome, entry_mark};
use llm::{FatalReason, LlmClient, LlmError, ToolSchema};
use serde_json::{Value, json};
use tracing::{info, instrument, warn};

use super::opinion::send;
use super::report::in_repo;
use super::{AuditDesk, AuditedPlan, AuditorDeps, AuditorEnd, Stop, end};
use crate::breaks::is_test_file;
use crate::scope::partition_by_scope;

/// How often the Director is asked for an answer that counts.
const TRIES: u32 = 3;

/// Why there is no answer. What the calls cost is in the audit.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NoDirection {
    /// The money does not last for another call.
    OutOfMoney,
    /// The model refused or did not answer, or none of its answers counts. The text has
    /// the last reason.
    Failed(String),
    PlanLeft,
    /// The daemon does not let it go on, for this reason.
    Stopped(String),
}

/// Whether the plan can take these changes, or why not. The caller knows how a plan is read,
/// and this crate does not.
pub type TryChange<'a> = &'a (dyn Fn(&[ProposedChange]) -> Result<(), String> + Sync);

/// Ask the Director about `audit`, which is finished, saved, and blocks although a repair
/// was made before. `deps` has the model of the Director, and what `audit` may have spent
/// after the question. An answer with changes counts only when `try_change` takes them. It is
/// `None` for a plan whose text cannot be changed, which is every plan but a planning doc.
#[instrument(
    name = "auditor.ask_director",
    level = "info",
    skip_all,
    fields(audit_id = %audit.id, model = %deps.config.model, repairs_left = history.repairs_left),
)]
pub async fn ask_director<L, C, D>(
    plan: &AuditedPlan,
    audit: &mut Audit,
    history: &RepairHistory<'_>,
    try_change: Option<TryChange<'_>>,
    deps: &AuditorDeps<'_, L, C, D>,
) -> Result<Direction, NoDirection>
where
    L: LlmClient,
    C: ContextBuilder,
    D: AuditDesk,
{
    let (model, job) = (deps.config.model.as_str(), ReviewerJob::Direction);
    audit.reviewer(model, job).outcome = None;
    let mut direction = None;
    let ended = ask(plan, audit, history, try_change, deps).await.map(|answer| {
        direction = answer;
        match direction {
            Some(_) => ReviewerOutcome::Finished,
            None => ReviewerOutcome::OutOfMoney,
        }
    });
    let failed = match &ended {
        Err(Stop::Failed(why)) => Some(why.clone()),
        _ => None,
    };
    match end(audit, deps.desk, model, job, ended).await {
        AuditorEnd::Ended => direction.ok_or_else(|| failed.map_or(NoDirection::OutOfMoney, NoDirection::Failed)),
        AuditorEnd::PlanLeft => Err(NoDirection::PlanLeft),
        AuditorEnd::Stopped(why) => Err(NoDirection::Stopped(why)),
    }
}

/// `None` when the money ran out.
async fn ask<L, C, D>(
    plan: &AuditedPlan,
    audit: &mut Audit,
    history: &RepairHistory<'_>,
    try_change: Option<TryChange<'_>>,
    deps: &AuditorDeps<'_, L, C, D>,
) -> Result<Option<Direction>, Stop>
where
    L: LlmClient,
    C: ContextBuilder,
    D: AuditDesk,
{
    let request = DirectionRequest {
        plan: &plan.numbered,
        intent: &plan.intent,
        items: &plan.items,
        audit,
        history,
    };
    let assembled = deps.context.build_for_direction(&request);
    let assembled = assembled.map_err(|e| Stop::Failed(format!("the prompt of the question: {e}")))?;
    let mut message = assembled.first_user_text().unwrap_or_default().to_string();
    let tool = tool(try_change.is_some());
    let mut wrong = String::new();
    for number in 1..=TRIES {
        let system = &assembled.system_prompt;
        let Some(sent) = send(audit, ReviewerJob::Direction, system, &message, &tool, deps).await? else {
            return Ok(None);
        };
        // Before anybody reads the answer: a restart does not lose what it cost.
        deps.desk.save(audit).await.map_err(Stop::Refused)?;
        let read = match sent {
            Ok(call) => read(&call.input, plan, &history.allowed_files, try_change),
            Err(LlmError::Fatal {
                reason: FatalReason::SchemaValidation { message, .. },
            }) => Err(format!("- {message}")),
            Err(e) if e.is_unreadable_reply() => Err(format!("- {e}")),
            Err(e) => return Err(Stop::Failed(format!("the model did not answer: {e}"))),
        };
        match read {
            Ok((cause, answer)) => {
                info!(number, ?answer, %cause, "auditor: the Director has answered");
                return Ok(Some(Direction {
                    findings: audit.numbered_open_findings().map(|(number, _)| number).collect(),
                    red_checks: audit.red_checks().map(RedCheck::from).collect(),
                    cause,
                    answer,
                }));
            }
            Err(why) => {
                warn!(number, %why, "auditor: the answer of the Director does not count");
                message.push_str(&format!(
                    "\n\nYour answer does not count:\n\n{why}\n\nAnswer again, with all of its fields."
                ));
                wrong = why;
            }
        }
    }
    Err(Stop::Failed(format!(
        "none of its {TRIES} answers counts. What is wrong with the last one:\n{wrong}"
    )))
}

/// Only the text of a planning doc can be changed. `takes_changes` is false for a goal.
fn tool(takes_changes: bool) -> ToolSchema {
    let text = |what: &str| json!({ "type": "string", "description": what });
    let mut tool = ToolSchema {
        name: "direct_repair".to_string(),
        description: "Say why the last repair has failed, and what happens next.".to_string(),
        input_schema: json!({
            "type": "object",
            "additionalProperties": false,
            "required": ["cause", "answer"],
            "properties": {
                "cause": text("Why the last repair has failed."),
                "answer": { "type": "string", "enum": ["repair", "design", "give-up"] },
                "guidance": text("Only for `repair`: what has to be different this time, and which inputs to test."),
                "files": {
                    "type": "array",
                    "items": { "type": "string" },
                    "description": "Only for `repair`: the files that it needs and the last one could not change.",
                },
                "question": text("Only for `design`: what the operator has to decide."),
            },
        }),
        strict: false,
    };
    let fields = &mut tool.input_schema["properties"];
    if takes_changes {
        fields["changes"] = json!({
            "type": "array",
            "description": "Only for `design`: the new text of items of the plan, one entry per item.",
            "items": {
                "type": "object",
                "additionalProperties": false,
                "required": ["item", "text"],
                "properties": {
                    "item": { "type": "integer", "description": "The number in brackets in front of the item." },
                    "text": text("The whole new text of the item, without its number and without the mark of a bullet."),
                },
            },
        });
        fields["proof"] = text("Only for `design` with `changes`: what shows that the plan as it is cannot hold.");
    } else {
        // The system prompt asks for `changes`, whatever the plan is.
        fields["question"] = text(
            "Only for `design`: what the operator has to decide, and what the plan would have to say instead. Loopr \
             cannot change the text of this plan, so there is no `changes` and no `proof`.",
        );
    }
    tool
}

/// The cause and the answer, or what is wrong with them, one line each. A field that
/// belongs to another answer is not read.
fn read(
    input: &Value,
    plan: &AuditedPlan,
    allowed: &[String],
    try_change: Option<TryChange<'_>>,
) -> Result<(String, DirectionAnswer), String> {
    let mut wrong = Vec::new();
    let mut text = |field: &str, of: &str| {
        let text = input[field].as_str().unwrap_or_default().trim();
        if text.is_empty() {
            wrong.push(format!("- `{field}` is missing{of}"));
        }
        text.to_string()
    };
    let cause = text("cause", "");
    let answer = match input["answer"].as_str() {
        Some("repair") => {
            let guidance = text("guidance", ", and a `repair` needs it");
            let files = files(&input["files"], allowed);
            Some(DirectionAnswer::Repair {
                guidance,
                files: files.unwrap_or_else(|why| {
                    wrong.push(why);
                    Vec::new()
                }),
            })
        }
        Some("design") => {
            let question = text("question", ", and a `design` needs it");
            let changes = match try_change {
                Some(try_change) => changes(&input["changes"], &plan.items, try_change),
                None => Ok(Vec::new()),
            };
            // One that cannot be read needs its proof as well.
            let proof = match &changes {
                Ok(changes) if changes.is_empty() => String::new(),
                _ => text("proof", ", and `changes` need it"),
            };
            Some(DirectionAnswer::Design {
                question,
                changes: changes.unwrap_or_else(|why| {
                    wrong.push(why);
                    Vec::new()
                }),
                proof,
            })
        }
        Some("give-up") => Some(DirectionAnswer::GiveUp),
        _ => {
            wrong.push("- `answer` has to be \"repair\", \"design\" or \"give-up\"".to_string());
            None
        }
    };
    match answer {
        Some(answer) if wrong.is_empty() => Ok((cause, answer)),
        _ => Err(wrong.join("\n")),
    }
}

/// The new texts for the items of a plan, or what is wrong with them, one line each.
/// `try_change` is asked when nothing else is.
fn changes(input: &Value, items: &[String], try_change: TryChange<'_>) -> Result<Vec<ProposedChange>, String> {
    let mut changes: Vec<ProposedChange> = match input {
        Value::Null => Vec::new(),
        list => serde_json::from_value(list.clone())
            .map_err(|_| "- `changes` is not a list of entries with `item`, a number, and `text`".to_string())?,
    };
    let mut wrong = Vec::new();
    let mut named = BTreeSet::new();
    let mut twice = BTreeSet::new();
    for ProposedChange { item, text } in &mut changes {
        *text = text.trim().to_string();
        if !named.insert(*item) && twice.insert(*item) {
            wrong.push(format!("- `changes` names [{item}] twice: give it one new text"));
        }
        if !(1..=items.len()).contains(item) {
            wrong.push(format!("- the plan has no item [{item}]"));
        } else if text.is_empty() {
            wrong.push(format!(
                "- the new text of [{item}] is empty, and no change can remove an item"
            ));
        } else if let Some(mark) = mark_of(text, *item) {
            wrong.push(format!(
                "- the new text of [{item}] begins with `{mark}`. Leave that out and begin with the words: loopr \
                 keeps the number and the mark that the item has in the plan"
            ));
        }
    }
    if !wrong.is_empty() {
        return Err(wrong.join("\n"));
    }
    if !changes.is_empty() {
        try_change(&changes).map_err(|why| format!("- the plan cannot take `changes`: {why}"))?;
    }
    Ok(changes)
}

/// What the numbered plan shows in front of the words of an item, when `text` begins with it
/// or with a part of it: the number in brackets, and the mark of a bullet or of a numbered
/// entry.
fn mark_of(text: &str, item: usize) -> Option<&str> {
    let numbered = text.strip_prefix(&format!("[{item}]"));
    // "[2](https://...)" is a link.
    let numbered = numbered.filter(|rest| rest.starts_with(char::is_whitespace));
    let words = numbered.unwrap_or(text).trim_start();
    let words = entry_mark(words).map_or(words, |mark| &words[mark.len()..]);
    let mark = text[..text.len() - words.len()].trim_end();
    (!mark.is_empty()).then_some(mark)
}

/// The files that a repair needs, relative to the repository. `allowed` is
/// `RepairHistory::allowed_files`.
fn files(input: &Value, allowed: &[String]) -> Result<Vec<String>, String> {
    let named: Vec<String> = match input {
        Value::Null => Vec::new(),
        list => serde_json::from_value(list.clone()).map_err(|_| "- `files` is not a list of paths".to_string())?,
    };
    let named: Vec<String> = named.iter().filter_map(|file| in_repo(file)).collect();
    let (_, outside) = partition_by_scope(&named, allowed);
    let outside: Vec<String> = outside
        .iter()
        .filter(|file| !is_test_file(file))
        .map(|file| {
            format!(
                "- no repair may change `{}`: no Work of the plan had it",
                context::one_line(file)
            )
        })
        .collect();
    if outside.is_empty() { Ok(named) } else { Err(outside.join("\n")) }
}

#[cfg(test)]
mod tests;
