//! Whether the plan demands what another reviewer has found. Asked about a defect that
//! is proven on the new code when the old code did not hold either: then the proof
//! does not say whether something broke, or whether nobody ever asked for it.
//!
//! An answer counts only with a quote that is in the plan. One that does not is asked
//! for once more, and what is open after that is left to the caller: no answer is
//! never a no.

use context::{AssembledContext, Claim, ContextBuilder, OpinionRequest};
use domain::{Audit, Opinion, ReviewerJob, ReviewerOutcome};
use llm::{LlmClient, ToolSchema};
use serde_json::{Value, json};
use tracing::{info, instrument, warn};

use super::look::price;
use super::report::in_words;
use super::{AuditDesk, AuditedPlan, AuditorDeps, AuditorEnd, Permit, Stop, end, may_begin};
use crate::retry::{RetryPolicy, with_llm_retry};

/// A shorter quote is in almost every plan.
pub(super) const QUOTE_WORDS: usize = 4;

/// How often a reviewer is asked.
pub(super) const TRIES: u32 = 2;

/// The list of the answers.
pub(super) const ANSWERS: &str = "answers";

/// Ask a model of loopr about the findings at `open` in `audit`. Its outcome is
/// `Finished` only when each of them has an opinion.
#[instrument(
    name = "auditor.ask_model",
    level = "info",
    skip_all,
    fields(audit_id = %audit.id, model = %deps.config.model, findings = open.len()),
)]
pub async fn ask_model<L, C, D>(
    plan: &AuditedPlan,
    audit: &mut Audit,
    open: &[usize],
    deps: &AuditorDeps<'_, L, C, D>,
) -> AuditorEnd
where
    L: LlmClient,
    C: ContextBuilder,
    D: AuditDesk,
{
    let model = &deps.config.model;
    audit.reviewer(model, ReviewerJob::Confirmation).outcome = None;
    let ended = ask(plan, audit, open, deps).await;
    end(audit, deps.desk, model, ReviewerJob::Confirmation, ended).await
}

async fn ask<L, C, D>(
    plan: &AuditedPlan,
    audit: &mut Audit,
    open: &[usize],
    deps: &AuditorDeps<'_, L, C, D>,
) -> Result<ReviewerOutcome, Stop>
where
    L: LlmClient,
    C: ContextBuilder,
    D: AuditDesk,
{
    let model = deps.config.model.as_str();
    let assembled = assemble(deps.context, plan, audit, open, false)?;
    let mut message = assembled.first_user_text().unwrap_or_default().to_string();
    let mut wrong = String::new();
    for number in 1..=TRIES {
        if !may_begin(audit, deps.config.max_spent_micros) {
            return Ok(ReviewerOutcome::OutOfMoney);
        }
        match deps.desk.permit().await {
            Permit::Granted => {}
            Permit::PlanLeft => return Err(Stop::PlanLeft),
            Permit::Refused(why) => return Err(Stop::Refused(why)),
        }
        let sent = with_llm_retry(&RetryPolicy::default(), || {
            let system = &assembled.system_prompt;
            deps.llm.complete_with_tool(system, &message, tool(), Some(model))
        })
        .await;
        let usage = match &sent {
            Ok((_, usage)) => Some(usage),
            Err(e) => e.billed_usage(),
        };
        if let Some(usage) = usage {
            audit.reviewer(model, ReviewerJob::Confirmation).spent_micros += price(usage, model);
        }
        let read = match &sent {
            Ok((call, _)) => record(&call.input, plan, audit, open, model),
            Err(_) => Ok(()),
        };
        deps.desk.save(audit).await.map_err(Stop::Refused)?;
        sent.map_err(|e| Stop::Failed(format!("the model did not answer: {e}")))?;
        let Err(why) = read else {
            return Ok(ReviewerOutcome::Finished);
        };
        warn!(number, %why, "auditor: answers do not count");
        message.push_str("\n\n");
        message.push_str(&ask_again(&why));
        wrong = why;
    }
    Err(Stop::Failed(format!("its answers do not count:\n{wrong}")))
}

/// What a reviewer reads about the findings at `open`.
pub(super) fn assemble<C: ContextBuilder>(
    context: &C,
    plan: &AuditedPlan,
    audit: &Audit,
    open: &[usize],
    own_shell: bool,
) -> Result<AssembledContext, Stop> {
    let claims = open.iter().filter_map(|&at| {
        let finding = &audit.findings[at];
        let proof = finding.proof.as_ref()?;
        let sentence_number = finding.sentence?;
        let item = sentence_number.checked_sub(1).and_then(|at| plan.items.get(at));
        Some(Claim {
            number: at + 1,
            sentence_number,
            sentence: item.map_or("", String::as_str),
            defect: &finding.defect,
            start_command: &proof.start_command,
            script: &proof.script,
            old: in_words(&proof.old),
            new: in_words(&proof.new),
        })
    });
    let request = OpinionRequest {
        plan: &plan.numbered,
        claims: &claims.collect::<Vec<_>>(),
        given_up: &plan.given_up,
        quote_words: QUOTE_WORDS,
        own_shell,
    };
    let assembled = context.build_for_opinion(&request);
    assembled.map_err(|e| Stop::Failed(format!("the prompt of the question: {e}")))
}

fn tool() -> ToolSchema {
    ToolSchema {
        name: "answer".to_string(),
        description: "Say for each finding whether the plan demands it.".to_string(),
        input_schema: json!({
            "type": "object",
            "required": [ANSWERS],
            "properties": { ANSWERS: { "type": "array", "items": answer_schema() } },
        }),
    }
}

pub(super) fn answer_schema() -> Value {
    let text = |what: &str| json!({ "type": "string", "description": what });
    json!({
        "type": "object",
        "additionalProperties": false,
        "required": ["finding", "answer", "quote", "why"],
        "properties": {
            "finding": { "type": "integer", "description": "The number of the finding." },
            "answer": { "type": "string", "enum": ["yes", "no"], "description": "Whether the plan demands it." },
            "quote": text("The words of the plan that decide it, copied exactly."),
            "why": text("One or two sentences."),
        },
    })
}

/// Write the answers that count into the findings at `open`. The error says what is
/// wrong with the others, one line each.
pub(super) fn record(
    input: &Value,
    plan: &AuditedPlan,
    audit: &mut Audit,
    open: &[usize],
    by: &str,
) -> Result<(), String> {
    let mut wrong = Vec::new();
    for &at in open.iter() {
        if audit.findings[at].opinion.is_some() {
            continue;
        }
        match answer_about(at + 1, input, plan) {
            Ok((demanded, quote, why)) => {
                info!(finding = at + 1, by, demanded, %quote, "auditor: the plan was asked");
                audit.findings[at].opinion = Some(Opinion {
                    by: by.to_string(),
                    demanded,
                    quote,
                    why,
                });
            }
            Err(what) => wrong.push(format!("- finding {}: {what}", at + 1)),
        }
    }
    if wrong.is_empty() { Ok(()) } else { Err(wrong.join("\n")) }
}

pub(super) fn ask_again(wrong: &str) -> String {
    format!("These answers do not count:\n\n{wrong}\n\nAnswer these findings again, and only these.")
}

/// The answer, its quote and its reason, or what is wrong with it.
fn answer_about(number: usize, input: &Value, plan: &AuditedPlan) -> Result<(bool, String, String), String> {
    let answers = input[ANSWERS].as_array().ok_or("`answers` is not a list")?;
    let mut about = answers.iter().filter(|a| a["finding"].as_u64() == Some(number as u64));
    let answer = match (about.next(), about.next()) {
        (Some(answer), None) => answer,
        (None, _) => return Err("there is no answer".to_string()),
        _ => return Err("there is more than one answer".to_string()),
    };
    let demanded = match answer["answer"].as_str() {
        Some("yes") => true,
        Some("no") => false,
        _ => return Err("`answer` has to be \"yes\" or \"no\"".to_string()),
    };
    let quote = answer["quote"].as_str().unwrap_or_default().trim();
    if !is_quote(quote, plan) {
        return Err(format!(
            "`quote` has to be at least {QUOTE_WORDS} words in a row, or a whole item, copied from the plan. \
             This is not in the plan: {quote:?}"
        ));
    }
    let why = answer["why"].as_str().unwrap_or_default().trim();
    Ok((demanded, quote.to_string(), why.to_string()))
}

/// Whether the plan has these words. Line breaks and the marks for bold text and code
/// do not count.
fn is_quote(quote: &str, plan: &AuditedPlan) -> bool {
    let quote = plain(quote);
    let quote = quote.trim_matches('"').trim();
    if quote.is_empty() {
        return false;
    }
    let is_long = quote.split(' ').count() >= QUOTE_WORDS;
    let is_there = |text: &str| plain(text).contains(quote);
    (is_long && (is_there(&plan.text) || is_there(&plan.numbered))) || plan.items.iter().any(|i| plain(i) == quote)
}

fn plain(text: &str) -> String {
    let text: String = text
        .chars()
        .filter(|c| !matches!(c, '*' | '`'))
        .map(|c| match c {
            '\u{2018}' | '\u{2019}' => '\'',
            '\u{201c}' | '\u{201d}' => '"',
            other => other,
        })
        .collect();
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

#[cfg(test)]
pub(super) mod tests;
