//! Codex answers whether the plan demands what another reviewer has found.

use std::time::Instant;

use context::ContextBuilder;
use domain::{Audit, ReviewerJob, ReviewerOutcome};
use serde_json::Value;
use tracing::{info, instrument, warn};

use super::super::opinion::{ANSWERS, TRIES, answer_schema, ask_again, assemble, record};
use super::super::{AuditDesk, AuditedPlan, AuditorEnd, Stop, end};
use super::{CODEX, Codex, CodexDeps, Fault, as_one_question, begin};
use crate::proof::Checkouts;

/// Ask Codex about the findings at `open` in `audit`, as [`ask_model`] asks a model.
///
/// [`ask_model`]: crate::auditor::ask_model
#[instrument(name = "auditor.ask_codex", level = "info", skip_all, fields(audit_id = %audit.id, findings = open.len()))]
pub async fn ask_codex<C, D>(
    plan: &AuditedPlan,
    audit: &mut Audit,
    open: &[usize],
    checkouts: &Checkouts,
    deps: &CodexDeps<'_, C, D>,
) -> AuditorEnd
where
    C: ContextBuilder,
    D: AuditDesk,
{
    let job = ReviewerJob::Confirmation;
    begin(audit, job);
    let codex = Codex {
        plan,
        checkouts,
        deps,
        job,
    };
    let ended = codex.answer(audit, open).await;
    end(audit, deps.desk, CODEX, job, ended).await
}

impl<C: ContextBuilder, D: AuditDesk> Codex<'_, C, D> {
    async fn answer(&self, audit: &mut Audit, open: &[usize]) -> Result<ReviewerOutcome, Stop> {
        let assembled = assemble(self.deps.context, self.plan, audit, open, true)?;
        let first = as_one_question(assembled);
        let mut faults: Vec<String> = Vec::new();
        let mut next = None;
        for number in 1..=TRIES {
            info!(number, "codex: a question about findings begins");
            self.permitted().await?;
            let begun = Instant::now();
            let (conversation, question) = match next.take() {
                Some((conversation, question)) => (Ok(conversation), question),
                None => (self.begin(audit, answer_schema(), ANSWERS), first.clone()),
            };
            let asked = match conversation {
                Ok(mut conversation) => {
                    let limit = self.deps.config.timeout;
                    let answer = conversation.ask(self, audit, &question, limit).await;
                    answer.map(|answer| (conversation, answer))
                }
                Err(fault) => Err(fault),
            };
            let why = match asked {
                Ok((conversation, answer)) => {
                    // Not JSON is a list that is missing.
                    let answers = serde_json::from_str(&answer.text).unwrap_or(Value::Null);
                    let read = record(&answers, self.plan, audit, open, CODEX);
                    self.deps.desk.save(audit).await.map_err(Stop::Refused)?;
                    let Err(why) = read else {
                        info!(seconds = begun.elapsed().as_secs(), "codex: answered");
                        return Ok(ReviewerOutcome::Finished);
                    };
                    next = conversation.thread.is_some().then(|| (conversation, ask_again(&why)));
                    format!("its answers do not count:\n{why}")
                }
                Err(Fault::Once(why)) => why,
                Err(Fault::Final(why)) => {
                    faults.push(why);
                    break;
                }
                Err(Fault::Stop(stop)) => return Err(stop),
            };
            warn!(number, %why, "codex: the question has no answer that counts");
            faults.push(why);
        }
        Err(Stop::Failed(faults.join(". Its second try: ")))
    }
}
