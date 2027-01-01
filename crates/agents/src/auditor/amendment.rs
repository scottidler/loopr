//! Whether the plan still promises the same with a change to its text. Code protects the words
//! of every promise; here somebody reads what the other items do to them.
//!
//! `audit.replacement` is asked first, and then Codex, when the config has it. Both get the
//! same question, and neither sees the other's answer. Nobody takes the place of one that does
//! not answer, and [`all_keep`] takes only a `keeps` of everybody.
//!
//! An answer that counts is in the audit as soon as its cost is (`Audit.change_checks`), and
//! whoever has given one is not asked again, also after a restart. Nothing is applied here.

use std::collections::BTreeSet;
use std::future::Future;

use context::{AmendmentRequest, AssembledContext, ContextBuilder};
use domain::{AmendmentCheck, Audit, Change, ReviewerCheck, ReviewerJob, ReviewerOutcome, SavedCheck};
use llm::{LlmClient, ToolSchema};
use serde_json::{Value, json};
use tracing::{info, instrument};

use super::codex::check_with_codex;
use super::config::spent_on;
use super::opinion::until_it_counts;
use super::{AuditConfig, AuditDesk, AuditedPlan, AuditorDeps, AuditorEnd, CODEX, RoundDeps, end};
use crate::proof::{Checkouts, ProofError};

const JOB: ReviewerJob = ReviewerJob::Amendment;

/// A change as its reviewers see it.
#[derive(Debug, Clone, Copy)]
pub struct Proposal<'a> {
    pub changes: &'a [Change],
    pub proof: &'a str,
    /// The numbers of all items of the plan that only the author may change. None of
    /// `changes` is about one.
    pub protected: &'a [usize],
    /// The place in `Audit.directions` of the answer that it came from.
    pub direction: usize,
    /// How many changes to the plan were applied when it was written.
    pub after: usize,
}

impl Proposal<'_> {
    /// Write what `model` has said into `audit`, so that it is saved together with its cost.
    pub(super) fn keep(&self, audit: &mut Audit, model: &str, check: &AmendmentCheck) {
        audit.change_checks.push(SavedCheck {
            direction: self.direction,
            after: self.after,
            check: said(model, check.clone()),
        });
    }
}

/// Ask everybody who checks a change, one after the other, so that their costs do not get
/// lost. `audit` is the one that led to the change, and `others` is what the other audits of
/// the Plan have spent, in millionths of a dollar. `checkouts` is awaited only when Codex is
/// asked. The error is an end that is not [`AuditorEnd::Ended`].
#[instrument(
    name = "auditor.check_amendment",
    level = "info",
    skip_all,
    fields(audit_id = %audit.id, changes = proposal.changes.len()),
)]
pub async fn ask<L, C, D>(
    plan: &AuditedPlan,
    proposal: Proposal<'_>,
    audit: &mut Audit,
    checkouts: impl Future<Output = Result<Checkouts, ProofError>> + Send,
    deps: &RoundDeps<'_, L, C, D>,
    others: u64,
) -> Result<Vec<ReviewerCheck>, AuditorEnd>
where
    L: LlmClient,
    C: ContextBuilder,
    D: AuditDesk,
{
    let config = deps.config;
    let model = config.replacement.as_str();
    let allowance = config.allowance_with_a_question_micros(audit, others);
    let of_the_model = deps.deps_of(model, 1, None, config.allowance_of_an_answer(audit, model, allowance));
    let known = |audit: &Audit, model: &str| audit.saved_check(model, proposal.direction, proposal.after).cloned();
    let first = match (known(audit, model), assemble(deps.context, plan, proposal, false)) {
        (Some(check), _) => check,
        (None, Ok(assembled)) => check_with_a_model(plan, &assembled, proposal, audit, &of_the_model).await?,
        (None, Err(why)) => AmendmentCheck::NotAsked { why },
    };
    let says_keeps = first == AmendmentCheck::Keeps;
    let mut checks = vec![said(model, first)];
    if config.has_codex() {
        let second = if let Some(check) = known(audit, CODEX) {
            check
        } else if says_keeps {
            let assembled = assemble(deps.context, plan, proposal, true);
            match (assembled, checkouts.await) {
                (Ok(assembled), Ok(checkouts)) => {
                    let codex = deps.codex();
                    let (check, ended) = check_with_codex(plan, assembled, proposal, audit, &checkouts, &codex).await;
                    only_ended(ended)?;
                    check.unwrap_or_else(|| no_answer(audit, CODEX))
                }
                (Err(why), _) => AmendmentCheck::NotAsked { why },
                (_, Err(e)) => AmendmentCheck::NoAnswer {
                    why: format!("the merged branch could not be checked out for it: {e}"),
                },
            }
        } else {
            AmendmentCheck::NotAsked {
                why: format!("{model} was asked first and did not say `keeps`"),
            }
        };
        checks.push(said(CODEX, second));
    }
    info!(?checks, "auditor: a change to the plan was checked");
    Ok(checks)
}

/// Whether everybody that the config names for it has said that the plan promises the same.
/// A missing answer is no yes, and an empty list is none either.
pub fn all_keep(checks: &[ReviewerCheck], config: &AuditConfig) -> bool {
    let nobody_objects = checks.iter().all(|c| c.check == AmendmentCheck::Keeps);
    let has_answered = |model: &str| checks.iter().any(|c| c.model == model);
    nobody_objects && config.checkers().into_iter().all(has_answered)
}

async fn check_with_a_model<L, C, D>(
    plan: &AuditedPlan,
    assembled: &AssembledContext,
    proposal: Proposal<'_>,
    audit: &mut Audit,
    deps: &AuditorDeps<'_, L, C, D>,
) -> Result<AmendmentCheck, AuditorEnd>
where
    L: LlmClient,
    C: ContextBuilder,
    D: AuditDesk,
{
    let model = deps.config.model.as_str();
    audit.reviewer(model, JOB).outcome = None;
    let before = spent_on(audit, model, |job| job == JOB);
    let read = |answer: &Value, audit: &mut Audit| {
        let check = read(answer, plan.items.len())?;
        proposal.keep(audit, model, &check);
        Ok(check)
    };
    let answered = until_it_counts(audit, JOB, assembled, &tool(), read, ask_again, deps).await;
    let mut check = None;
    let ended = answered.map(|answer| {
        check = answer;
        match check {
            Some(_) => ReviewerOutcome::Finished,
            None => ReviewerOutcome::OutOfMoney,
        }
    });
    only_ended(end(audit, deps.desk, model, JOB, ended).await)?;
    Ok(match check {
        Some(check) => check,
        // The first question alone did not fit.
        None if spent_on(audit, model, |job| job == JOB) == before && is_out_of_money(audit, model) => {
            AmendmentCheck::NotAsked {
                why: "the money does not last for the question: `audit.answers-cost-usd` limits it, and \
                      `audit.next-round-cost-usd` has to be left of what the audits may cost"
                    .to_string(),
            }
        }
        None => no_answer(audit, model),
    })
}

fn assemble<C: ContextBuilder>(
    context: &C,
    plan: &AuditedPlan,
    proposal: Proposal<'_>,
    own_shell: bool,
) -> Result<AssembledContext, String> {
    let request = AmendmentRequest {
        plan: &plan.numbered,
        intent: &plan.intent,
        protected: proposal.protected,
        changes: proposal.changes,
        proof: proposal.proof,
        own_shell,
    };
    let assembled = context.build_for_amendment(&request);
    assembled.map_err(|e| format!("the prompt of the question: {e}"))
}

fn said(model: &str, check: AmendmentCheck) -> ReviewerCheck {
    ReviewerCheck {
        model: model.to_string(),
        check,
    }
}

fn only_ended(end: AuditorEnd) -> Result<(), AuditorEnd> {
    match end {
        AuditorEnd::Ended => Ok(()),
        end => Err(end),
    }
}

fn is_out_of_money(audit: &Audit, model: &str) -> bool {
    outcome_of(audit, model) == Some(&ReviewerOutcome::OutOfMoney)
}

fn outcome_of<'a>(audit: &'a Audit, model: &str) -> Option<&'a ReviewerOutcome> {
    let mut entries = audit.reviewers.iter();
    entries.find(|r| r.model == model && r.job == JOB)?.outcome.as_ref()
}

/// In the words of its entry in `audit`.
fn no_answer(audit: &Audit, model: &str) -> AmendmentCheck {
    let why = match outcome_of(audit, model) {
        Some(ReviewerOutcome::Failed(why)) => why.clone(),
        Some(ReviewerOutcome::OutOfMoney) => "its money ran out before an answer counted".to_string(),
        other => format!("it ended without an answer: {other:?}"),
    };
    AmendmentCheck::NoAnswer { why }
}

fn tool() -> ToolSchema {
    ToolSchema {
        name: "check_change".to_string(),
        description: "Say whether every protected item still holds with the change in the plan.".to_string(),
        input_schema: answer_schema(),
        strict: false,
    }
}

pub(super) fn answer_schema() -> Value {
    json!({
        "type": "object",
        "additionalProperties": false,
        "required": ["answer", "items"],
        "properties": {
            "answer": {
                "type": "string",
                "enum": ["keeps", "changes"],
                "description": "Whether every protected item still holds.",
            },
            "items": {
                "type": "array",
                "description": "Only for `changes`: each protected item that does not hold any more, or that \
                                promises something else. Empty for `keeps`.",
                "items": {
                    "type": "object",
                    "additionalProperties": false,
                    "required": ["item", "why"],
                    "properties": {
                        "item": { "type": "integer", "description": "Its number." },
                        "why": { "type": "string", "description": "One sentence." },
                    },
                },
            },
        },
    })
}

pub(super) fn ask_again(wrong: &str) -> String {
    format!("This answer does not count:\n\n{wrong}\n\nAnswer again, with all of its fields.")
}

/// The answer about a plan with `items` items, or what is wrong with it, one line each. Never a
/// guess: one number that the plan does not have makes all of it unreadable.
///
/// A `changes` can name an item that is not protected. The reviewer sees a promise there that
/// the code does not know as one, and that is an objection like any other.
pub(super) fn read(answer: &Value, items: usize) -> Result<AmendmentCheck, String> {
    let named = answer["items"].as_array().ok_or("- `items` is not a list")?;
    let mut wrong = unknown_fields(answer, &["answer", "items"], "the answer");
    let keeps = match (answer["answer"].as_str(), named.is_empty()) {
        (Some("keeps"), true) => true,
        (Some("changes"), false) => false,
        (Some("keeps"), false) => {
            wrong.push("- a `keeps` has no `items`".to_string());
            true
        }
        (Some("changes"), true) => {
            wrong.push("- a `changes` names at least one item in `items`".to_string());
            false
        }
        _ => {
            wrong.push("- `answer` has to be \"keeps\" or \"changes\"".to_string());
            false
        }
    };
    let mut broken = BTreeSet::new();
    let mut reasons = Vec::new();
    for entry in named {
        wrong.extend(unknown_fields(entry, &["item", "why"], "an entry of `items`"));
        let (number, why) = (&entry["item"], entry["why"].as_str().unwrap_or_default().trim());
        let item = number.as_u64().and_then(|item| usize::try_from(item).ok());
        match item.filter(|item| (1..=items).contains(item)) {
            None => wrong.push(format!("- {number} is not the number of an item of the plan")),
            Some(item) if !broken.insert(item) => wrong.push(format!("- [{item}] is named twice")),
            Some(item) if why.is_empty() => wrong.push(format!("- [{item}] has no `why`")),
            Some(item) => reasons.push(format!("[{item}] {why}")),
        }
    }
    if !wrong.is_empty() {
        return Err(wrong.join("\n"));
    }
    Ok(match keeps {
        true => AmendmentCheck::Keeps,
        false => AmendmentCheck::Changes {
            items: broken.into_iter().collect(),
            why: reasons.join("\n"),
        },
    })
}

/// The schema is closed, and nobody holds a reply to it: the tool is not strict. A `keeps` with
/// a doubt in a field of its own would be read as a yes.
fn unknown_fields(value: &Value, known: &[&str], of: &str) -> Vec<String> {
    let fields = value.as_object().into_iter().flat_map(|fields| fields.keys());
    let unknown = fields.filter(|field| !known.contains(&field.as_str()));
    unknown
        .map(|field| format!("- `{}` is no field of {of}", context::one_line(field)))
        .collect()
}

#[cfg(test)]
pub(super) mod tests;
