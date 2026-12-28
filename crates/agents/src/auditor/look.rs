//! One conversation about one group of sentences.

use std::time::{Duration, Instant};

use context::{AuditJob, ContextBuilder};
use domain::{Audit, AuditSentence};
use llm::{CallContext, LlmClient, MessageContent, StopReason, ToolSchema, Turn, Usage};
use serde_json::Value;
use telemetry::digest::cost::{cost_micros, rate_for};
use tracing::{info, warn};

use super::report::{Reports, read_command, read_report, tools};
use super::{AuditDesk, Auditor, Permit, Stop, request};
use crate::conversation::{Conversation, Reply, ResultLimits, ResultText};
use crate::proof::Workshop;
use crate::retry::{RetryPolicy, with_llm_retry};

/// For one command of the reviewer.
pub(super) const COMMAND_TIMEOUT: Duration = Duration::from_secs(240);

/// The shell shows less than this of an output. See `Jail::to_review`.
const RESULT_LIMITS: ResultLimits = ResultLimits {
    max_result_chars: 20_000,
    max_round_chars: 60_000,
};

/// Calls after the limit, for a reviewer that did not report when it was told to.
const LATE_CALLS: u32 = 1;

/// Code has fewer bytes per token than prose, and the 5.6 models count up to 35%
/// more tokens for the same text than the models before them.
const BYTES_PER_TOKEN: u64 = 2;

/// The longest reply of an Auditor in the recorded audits had 1,296 tokens. Those had
/// no thinking, which counts as output.
const LONG_REPLY_TOKENS: u64 = 8_000;

/// Rounds for the repair of a proof that could not tell.
const REPAIR_ROUNDS: u32 = 5;

const REPORT_NOW: &str = "This is your last round. Call `report` now with what you have proven.";
const GO_ON: &str = "You stopped without a report. Go on, or call `report`.";
const RUN_FIRST: &str = "You report nothing, and you have not run a single command. Look at the sentences first: read \
     the code that they are about, and try the most doubtful input.";

/// How a conversation ended. The findings are in the audit, whatever the end is.
pub(super) enum Looked {
    Seen {
        /// The limit that it reached.
        cut_off: Option<String>,
    },
    /// Why this was no look at the sentences.
    Unseen(String),
    OutOfMoney,
}

/// Why the reviewer has to report now.
enum Limit {
    Money,
    Other(String),
}

/// What the requests of one reply came to.
enum Ran {
    Results(Vec<ResultText>),
    Reported,
    /// It reported nothing, without a look.
    NeverLooked,
}

/// What a conversation has so far, apart from its messages.
struct Talk<'a> {
    workshop: Workshop<'a>,
    commands: u32,
    told_to_look: bool,
    reports: Reports,
}

impl<L: LlmClient, C: ContextBuilder, D: AuditDesk> Auditor<'_, L, C, D> {
    /// About `sentences`, or about the whole branch when that is the job.
    pub(super) async fn look(&mut self, audit: &mut Audit, sentences: &[AuditSentence]) -> Result<Looked, Stop> {
        let begun = Instant::now();
        let (system, mut conversation) = self.begin(audit, sentences)?;
        let tools = tools(self.job);
        let workshop = self.checkouts.workshop();
        let mut talk = Talk {
            workshop: workshop.map_err(|e| Stop::Failed(format!("the folder of a reviewer: {e}")))?,
            commands: 0,
            told_to_look: false,
            reports: Reports::of(audit),
        };
        let mut last_round = self.deps.config.max_rounds;
        let mut limit: Option<Limit> = None;
        let mut late = 0;

        for round in 1.. {
            CallContext::begin_iteration(round);
            if !can_pay(
                audit,
                self.deps.config.max_spent_micros,
                self.reserve(&system, &conversation),
            ) {
                return Ok(Looked::OutOfMoney);
            }
            let (turn, usage) = self.call(audit, &system, &conversation, &tools).await?;
            let reply = Reply::new(turn);
            let stop_reason = reply.stop_reason();
            info!(
                round,
                ?stop_reason,
                spent_micros = audit.spent_micros(),
                "auditor: round"
            );
            if stop_reason == StopReason::Refusal {
                return Ok(Looked::Unseen("the model refused to look at it".to_string()));
            }

            let had_findings = talk.reports.has_findings(audit);
            let results = match self.run(audit, &reply, &mut talk, limit.is_some()).await? {
                Ran::Results(results) => results,
                Ran::NeverLooked => {
                    let why = "the reviewer reported nothing, twice, without running a command";
                    return Ok(Looked::Unseen(why.to_string()));
                }
                Ran::Reported => {
                    return Ok(match limit {
                        Some(Limit::Money) => Looked::OutOfMoney,
                        Some(Limit::Other(what)) => Looked::Seen { cut_off: Some(what) },
                        None => Looked::Seen { cut_off: None },
                    });
                }
            };
            let asked_for_nothing = results.is_empty();
            conversation.add_round(reply, results, RESULT_LIMITS);
            if stop_reason == StopReason::MaxTokens {
                conversation.add_text(format!(
                    "Your reply was cut off at the limit of {} output tokens. Go on in smaller steps.",
                    usage.output_tokens
                ));
            } else if asked_for_nothing {
                conversation.add_text(GO_ON);
            }

            // The second try gets its rounds, also at the end.
            let has_findings = talk.reports.has_findings(audit);
            if has_findings && !had_findings {
                last_round = last_round.max(round + REPAIR_ROUNDS);
                if matches!(limit, Some(Limit::Other(_))) {
                    limit = None;
                    late = 0;
                }
            }
            if limit.is_some() {
                late += 1;
                if late > LATE_CALLS {
                    return Ok(without_report(limit, has_findings));
                }
            } else {
                limit = if self.is_out_of_money(audit, self.reserve(&system, &conversation)) {
                    Some(Limit::Money)
                } else if stop_reason == StopReason::ContextFull {
                    Some(Limit::Other("the context window of the model was full".to_string()))
                } else if round + 1 >= last_round {
                    Some(Limit::Other(format!("it used all its {last_round} rounds")))
                } else {
                    let time_used_up = self.deps.config.max_time.filter(|time| begun.elapsed() >= *time);
                    time_used_up.map(|time| Limit::Other(format!("it used all its {} seconds", time.as_secs())))
                };
            }
            if limit.is_some() {
                conversation.add_text(REPORT_NOW);
            }
        }
        unreachable!("the rounds have no end")
    }

    fn begin(&self, audit: &Audit, sentences: &[AuditSentence]) -> Result<(String, Conversation), Stop> {
        let config = &self.deps.config;
        let rounds = config.max_rounds;
        let job = if self.job.is_at_once() {
            let time = config.max_time;
            AuditJob::Branch { rounds, time }
        } else {
            AuditJob::Sentences { sentences, rounds }
        };
        let builds = self.checkouts.build_commands();
        let request = request(self.plan, audit, self.checkouts, &self.changes, &builds, self.job, job);
        let assembled = self.deps.context.build_for_auditor(&request);
        let assembled = assembled.map_err(|e| Stop::Failed(format!("the prompt of the reviewer: {e}")))?;
        let blocks = assembled.messages.iter().flat_map(|m| &m.content);
        let mut texts = blocks.filter_map(|block| match block {
            MessageContent::Text { text } => Some(text.as_str()),
            _ => None,
        });
        let mut conversation = Conversation::new(texts.next().unwrap_or_default());
        texts.for_each(|text| conversation.add_text(text));
        Ok((assembled.system_prompt, conversation))
    }

    /// What the next call can cost.
    fn reserve(&self, system: &str, conversation: &Conversation) -> u64 {
        let sent = serde_json::to_string(conversation.messages()).map_or(0, |text| text.len());
        reserve(&self.deps.config.model, system.len() + sent)
    }

    /// One model call. Its cost is saved before anybody sees the reply.
    async fn call(
        &mut self,
        audit: &mut Audit,
        system: &str,
        conversation: &Conversation,
        tools: &[ToolSchema],
    ) -> Result<(Turn, Usage), Stop> {
        match self.deps.desk.permit().await {
            Permit::Granted => {}
            Permit::PlanLeft => return Err(Stop::PlanLeft),
            Permit::Refused(why) => return Err(Stop::Refused(why)),
        }
        let model = self.deps.config.model.as_str();
        let sent = with_llm_retry(&RetryPolicy::default(), || {
            self.deps
                .llm
                .converse(system, conversation.messages(), tools, Some(model))
        })
        .await;
        let usage = match &sent {
            Ok((_, usage)) => Some(usage),
            Err(e) => e.billed_usage(),
        };
        if let Some(usage) = usage {
            self.last_call_micros = price(usage, model);
            audit.reviewer(model, self.job).spent_micros += self.last_call_micros;
            self.deps.desk.save(audit).await.map_err(Stop::Refused)?;
        }
        sent.map_err(|e| Stop::Failed(format!("the model did not answer: {e}")))
    }

    /// Answer the requests of a reply, in order. After the limit only `report` runs.
    async fn run(&self, audit: &mut Audit, reply: &Reply, talk: &mut Talk<'_>, only_report: bool) -> Result<Ran, Stop> {
        let mut results = Vec::new();
        let mut reported = false;
        for (tool, input) in reply.requests() {
            let result = match tool {
                // It could not know what became of the first one.
                "report" if reported => ResultText::error("Only the first report of a reply is read."),
                "bash" if only_report => ResultText::error("`bash` did not run: your rounds are used up."),
                "bash" => bash(input, talk).await,
                "report" => match self.report(audit, input, talk).await? {
                    Ok(ran) => return Ok(ran),
                    Err(answer) => {
                        reported = true;
                        answer
                    }
                },
                _ => ResultText::error(format!("There is no tool `{tool}`. Use `bash` or `report`.")),
            };
            results.push(result);
        }
        Ok(Ran::Results(results))
    }

    /// The answer to a report that does not end the conversation is the inner error.
    async fn report(
        &self,
        audit: &mut Audit,
        input: &Value,
        talk: &mut Talk<'_>,
    ) -> Result<Result<Ran, ResultText>, Stop> {
        let report = match read_report(input, self.plan.items.len(), self.job) {
            Ok(report) => report,
            Err(wrong) => {
                warn!(%wrong, "auditor: the report cannot be read; the reviewer is told");
                let text = format!("The report cannot be read: {wrong}. Send all of it again.");
                return Ok(Err(ResultText::error(text)));
            }
        };
        if report.is_empty() && talk.commands == 0 && !talk.reports.has_findings(audit) {
            if talk.told_to_look {
                return Ok(Ok(Ran::NeverLooked));
            }
            talk.told_to_look = true;
            return Ok(Err(ResultText::error(RUN_FIRST)));
        }
        if !report.wrong.is_empty() {
            warn!(wrong = ?report.wrong, "auditor: findings cannot be read; the reviewer is told");
        }
        let is_new = !report.findings.is_empty();
        let model = &self.deps.config.model;
        let back = talk.reports.add(audit, report, self.checkouts, model).await;
        if is_new {
            self.deps.desk.save(audit).await.map_err(Stop::Refused)?;
        }
        Ok(match back {
            Some(text) => Err(ResultText::error(text)),
            None => Ok(Ran::Reported),
        })
    }
}

async fn bash(input: &Value, talk: &mut Talk<'_>) -> ResultText {
    let (version, command) = match read_command(input) {
        Ok(read) => read,
        Err(wrong) => return ResultText::error(format!("`bash` did not run: {wrong}.")),
    };
    match talk.workshop.run(version, command, COMMAND_TIMEOUT).await {
        Ok(run) => {
            talk.commands += 1;
            let ended = if run.timed_out {
                format!("stopped at its time limit after {} seconds", COMMAND_TIMEOUT.as_secs())
            } else {
                format!("exit {}", run.exit_code)
            };
            ResultText::plain(format!("{ended}\n{}", run.output))
        }
        Err(e) => ResultText::error(format!("`bash` did not run: {e}")),
    }
}

/// The conversation is over, and its last report is the one with the findings, if any.
fn without_report(limit: Option<Limit>, has_findings: bool) -> Looked {
    match limit {
        Some(Limit::Money) => Looked::OutOfMoney,
        Some(Limit::Other(what)) if has_findings => Looked::Seen { cut_off: Some(what) },
        Some(Limit::Other(what)) => Looked::Unseen(format!("{what}, and no report of it could be read")),
        None => Looked::Unseen("no report of it could be read".to_string()),
    }
}

/// What a call that sends so many bytes can cost: nothing of it is in the cache, and the
/// reply is a long one. A longer reply is possible, and then the limit is passed by the
/// rest of that one call.
pub(super) fn reserve(model: &str, sent_bytes: usize) -> u64 {
    let usage = Usage {
        cache_creation_input_tokens: sent_bytes as u64 / BYTES_PER_TOKEN,
        output_tokens: LONG_REPLY_TOKENS,
        ..Usage::default()
    };
    price(&usage, model)
}

/// Asked before every paid call.
pub(super) fn can_pay(audit: &Audit, max_spent_micros: u64, reserve: u64) -> bool {
    audit.spent_micros() + reserve <= max_spent_micros
}

/// By the model that answered. When its name has no price, by the one that was asked:
/// a call that counts as free would lift the limit.
pub(super) fn price(usage: &Usage, asked: &str) -> u64 {
    let answered = usage.model.as_deref().filter(|model| rate_for(model).is_some());
    cost_micros(
        answered.unwrap_or(asked),
        usage.input_tokens,
        usage.output_tokens,
        usage.cache_creation_input_tokens,
        usage.cache_read_input_tokens,
    )
}
