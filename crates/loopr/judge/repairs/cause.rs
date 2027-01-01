//! Part A: the Director says why the repair has failed, through loopr's own question.
//! Whether a cause counts is for a person to read.

use std::sync::Arc;

use agents::DirectorConfig;
use agents::auditor::{AuditConfig, AuditDesk, AuditorDeps, NoDirection, Permit, TryChange, ask_director};
use context::InlineContextBuilder;
use domain::{Audit, Direction, DirectionAnswer};
use futures_util::future::join_all;
use llm::LlmClient;
use loopr::daemon::runner::{Past, audited_plan, question_config, try_change};
use serde::{Deserialize, Serialize};

use crate::paid::{Calls, Paid};

use super::case::Folder;
use super::{Asked, TRIES, Trial, dollars};

/// How `ask_director` begins when the model gave no reply at all.
const NO_REPLY: &str = "the model did not answer: ";

/// The one of these that says something about the model.
const REFUSED: &str = "Refused";

/// One try.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Answer {
    pub number: usize,
    /// `None` when none of its calls counts, or when it refused.
    pub direction: Option<Direction>,
    pub why_none: Option<String>,
    pub cost_micros: u64,
    pub calls: usize,
}

impl Answer {
    /// The answer, when it orders a repair.
    pub fn repair(&self) -> Option<&Direction> {
        let is_repair = |d: &&Direction| matches!(d.answer, DirectionAnswer::Repair { .. });
        self.direction.as_ref().filter(is_repair)
    }

    fn shown(&self) -> String {
        let (cost, calls) = (dollars(self.cost_micros), self.calls);
        let said = match (&self.direction, &self.why_none) {
            (Some(d), _) => format!("cause:\n{}\n--- answer:\n{:#?}", d.cause, d.answer),
            (None, why) => format!("no answer that can be used: {why:?}"),
        };
        format!("\n=== cause {}, ${cost:.4}, {calls} calls\n{said}", self.number)
    }
}

struct Desk;

impl AuditDesk for Desk {
    async fn permit(&self) -> Permit {
        Permit::Granted
    }

    async fn save(&self, _: &mut Audit) -> Result<(), String> {
        Ok(())
    }
}

impl Trial {
    /// Ask for every try that has no result yet, all at the same time. The error says which
    /// ones have none: another start asks for those again.
    pub async fn ask_for_the_causes<L>(&self, client: impl Fn(Asked) -> Arc<L>) -> Result<Vec<Answer>, String>
    where
        L: LlmClient + Send + Sync,
    {
        let due = (1..=TRIES).filter(|number| self.answer(*number).is_none());
        // Boxed: the future of the question is near the stack of a thread.
        let asked = join_all(due.map(|number| Box::pin(self.ask(number, client(Asked::Director(number)))))).await;
        let broken: Vec<String> = asked.into_iter().filter_map(Result::err).collect();
        let answers: Vec<Answer> = (1..=TRIES).filter_map(|number| self.answer(number)).collect();
        answers.iter().for_each(|answer| println!("{}", answer.shown()));
        let spent = self.budget.spent_dollars();
        println!("\n=== ${spent:.4} of ${:.2} spent", self.budget.cap_dollars());
        match broken.is_empty() {
            true => Ok(answers),
            false => Err(format!("NO RESULT, start it again:\n- {}", broken.join("\n- "))),
        }
    }

    async fn ask<L: LlmClient + Send + Sync>(&self, number: usize, client: Arc<L>) -> Result<(), String> {
        let folder = Folder::new();
        let repo = folder.path().join("target");
        self.case.copy(&repo);
        let (plan, works, audits) = (&self.case.plan, &self.case.works, &self.case.audits);
        let mut audit = self.case.blocked().clone();
        let store = self.case.store(&repo, &audit).await;

        let config = AuditConfig::default();
        let past = Past::collect(&store, &repo, config.diff_byte_cap, works, audits).await?;
        let others = audits
            .iter()
            .filter(|a| a.id != audit.id)
            .map(Audit::spent_micros)
            .sum();
        let calls = Calls::default();
        let deps = AuditorDeps {
            llm: &Paid {
                inner: client,
                budget: Arc::clone(&self.budget),
                calls: Arc::clone(&calls),
                free_call: "not used",
            },
            context: &InlineContextBuilder::new(),
            desk: &Desk,
            config: question_config(&config, &DirectorConfig::default().model, &audit, others),
        };
        let audited = audited_plan(plan, works, &audit);
        let history = past.shown(works, audits, config.max_repairs);
        let try_change = try_change(plan);
        let try_change = try_change.as_ref().map(|try_change| try_change as TryChange<'_>);
        let asked = Box::pin(ask_director(&audited, &mut audit, &history, try_change, &deps)).await;

        let calls = std::mem::take(&mut *calls.lock().unwrap());
        let replies: Vec<String> = calls.iter().enumerate().map(|(at, c)| c.in_full(at + 1)).collect();
        // Beside the one of an earlier start that has no result.
        let run = (1..).find(|run| !self.results.join(format!("cause-{number}-{run}.log")).exists());
        self.write(&format!("cause-{number}-{}.log", run.unwrap()), replies.join("\n"));
        if let Some(first) = calls.first() {
            self.write("prompt.md", &first.request);
        }
        let (direction, why_none) = match asked {
            Ok(direction) => (Some(direction), None),
            Err(NoDirection::Failed(why)) if !why.starts_with(NO_REPLY) || why.contains(REFUSED) => (None, Some(why)),
            Err(why) => return Err(format!("cause {number}: {why:?}")),
        };
        let answer = Answer {
            number,
            direction,
            why_none,
            cost_micros: calls.iter().map(|call| call.cost).sum(),
            calls: calls.len(),
        };
        self.save(&format!("cause-{number}.json"), &answer);
        Ok(())
    }
}
