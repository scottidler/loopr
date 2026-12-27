//! One conversation about one group of sentences.

use std::time::Duration;

use context::{AuditRequest, ContextBuilder};
use domain::{Audit, AuditFinding, AuditSentence};
use llm::{CallContext, LlmClient, MessageContent, StopReason, ToolSchema, Turn, Usage};
use serde_json::Value;
use telemetry::digest::cost::{cost_micros, rate_for};
use tracing::{info, warn};

use super::report::{could_not_tell, give_back, prove, read_command, read_report, tools};
use super::{AuditDesk, Auditor, Permit, Stop};
use crate::conversation::{Conversation, Reply, ResultLimits, ResultText};
use crate::proof::{Version, Workshop};
use crate::retry::{RetryPolicy, with_llm_retry};

/// For one command of the reviewer.
const COMMAND_TIMEOUT: Duration = Duration::from_secs(240);

/// The shell shows less than this of an output. See `Jail::to_review`.
const RESULT_LIMITS: ResultLimits = ResultLimits {
    max_result_chars: 20_000,
    max_round_chars: 60_000,
};

/// Calls after the limit, for a reviewer that did not report when it was told to.
const LATE_CALLS: u32 = 1;

/// Rounds for the repair of a proof that could not tell.
const REPAIR_ROUNDS: u32 = 5;

const REPORT_NOW: &str = "This is your last round. Call `report` now with what you have proven.";
const GO_ON: &str = "You stopped without a report. Go on, or call `report`.";
const RUN_FIRST: &str = "You report nothing, and you have not run a single command. Look at the sentences first: read \
     the code that they are about, and try the most doubtful input.";

pub(super) enum Looked {
    Seen {
        findings: Vec<AuditFinding>,
        /// The limit that it reached.
        cut_off: Option<String>,
    },
    /// Why this was no look at the sentences.
    Unseen(String),
    /// With the findings up to there.
    OutOfMoney { findings: Vec<AuditFinding> },
}

/// Why the reviewer has to report now.
enum Limit {
    Money,
    Other(String),
}

/// What the requests of one reply came to.
enum Ran {
    Results(Vec<ResultText>),
    Reported(Vec<AuditFinding>),
    /// It reported nothing, without a look.
    NeverLooked,
}

/// What a conversation has so far, apart from its messages.
struct Talk<'a> {
    workshop: Workshop<'a>,
    commands: u32,
    told_to_look: bool,
    /// The findings of the first report, when a proof of it could not tell.
    first: Option<Vec<AuditFinding>>,
}

impl<L: LlmClient, C: ContextBuilder, D: AuditDesk> Auditor<'_, L, C, D> {
    pub(super) async fn look(&mut self, audit: &mut Audit, group: &[usize]) -> Result<Looked, Stop> {
        let sentences: Vec<AuditSentence> = group.iter().map(|&at| audit.sentences[at].clone()).collect();
        let (system, mut conversation) = self.begin(audit, &sentences)?;
        let tools = tools();
        let workshop = self.checkouts.workshop();
        let mut talk = Talk {
            workshop: workshop.map_err(|e| Stop::Failed(format!("the folder of a reviewer: {e}")))?,
            commands: 0,
            told_to_look: false,
            first: None,
        };
        let mut last_round = self.deps.config.max_rounds;
        let mut limit: Option<Limit> = None;
        let mut late = 0;

        for round in 1.. {
            CallContext::begin_iteration(round);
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

            let had_first = talk.first.is_some();
            let results = match self.run(&reply, &mut talk, limit.is_some()).await {
                Ran::Results(results) => results,
                Ran::NeverLooked => {
                    let why = "the reviewer reported nothing, twice, without running a command";
                    return Ok(Looked::Unseen(why.to_string()));
                }
                Ran::Reported(findings) => {
                    return Ok(match limit {
                        Some(Limit::Money) => Looked::OutOfMoney { findings },
                        Some(Limit::Other(what)) => Looked::Seen {
                            findings,
                            cut_off: Some(what),
                        },
                        None => Looked::Seen {
                            findings,
                            cut_off: None,
                        },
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
            if talk.first.is_some() && !had_first {
                last_round = last_round.max(round + REPAIR_ROUNDS);
                if matches!(limit, Some(Limit::Other(_))) {
                    limit = None;
                    late = 0;
                }
            }
            if limit.is_some() {
                late += 1;
                if late > LATE_CALLS {
                    return Ok(without_report(limit, talk.first));
                }
            } else {
                limit = if self.is_out_of_money(audit) {
                    Some(Limit::Money)
                } else if stop_reason == StopReason::ContextFull {
                    Some(Limit::Other("the context window of the model was full".to_string()))
                } else if round + 1 >= last_round {
                    Some(Limit::Other(format!("it used all its {last_round} rounds")))
                } else {
                    None
                };
            }
            if limit.is_some() {
                conversation.add_text(REPORT_NOW);
            }
        }
        unreachable!("the rounds have no end")
    }

    fn begin(&self, audit: &Audit, sentences: &[AuditSentence]) -> Result<(String, Conversation), Stop> {
        let config = self.checkouts.config();
        let assembled = self.deps.context.build_for_auditor(&AuditRequest {
            plan: &self.plan.numbered,
            base_commit: audit.base_commit.as_deref(),
            head_commit: &audit.head_commit,
            changes: &self.changes,
            build_commands: &self.checkouts.build_commands(),
            old_unusable: match &audit.base_commit {
                Some(_) => self.checkouts.built(Version::Old).err(),
                None => None,
            },
            given_up: &self.plan.given_up,
            sentences,
            rounds: self.deps.config.max_rounds,
            command_seconds: COMMAND_TIMEOUT.as_secs(),
            proof_seconds: config.run_timeout.as_secs(),
            start_seconds: config.start_timeout.as_secs(),
        });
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
            audit.reviewer(model).spent_micros += self.last_call_micros;
            self.deps.desk.save(audit).await.map_err(Stop::Refused)?;
        }
        sent.map_err(|e| Stop::Failed(format!("the model did not answer: {e}")))
    }

    /// Answer the requests of a reply, in order. After the limit only `report` runs.
    async fn run(&self, reply: &Reply, talk: &mut Talk<'_>, only_report: bool) -> Ran {
        let mut results = Vec::new();
        let mut reported = false;
        for (tool, input) in reply.requests() {
            let result = match tool {
                // It could not know what became of the first one.
                "report" if reported => ResultText::error("Only the first report of a reply is read."),
                "bash" if only_report => ResultText::error("`bash` did not run: your rounds are used up."),
                "bash" => bash(input, talk).await,
                "report" => match self.report(input, talk).await {
                    Ok(ran) => return ran,
                    Err(answer) => {
                        reported = true;
                        answer
                    }
                },
                _ => ResultText::error(format!("There is no tool `{tool}`. Use `bash` or `report`.")),
            };
            results.push(result);
        }
        Ran::Results(results)
    }

    /// The answer to a report that does not end the conversation is the error.
    async fn report(&self, input: &Value, talk: &mut Talk<'_>) -> Result<Ran, ResultText> {
        let reported = read_report(input, self.plan.item_count).map_err(|wrong| {
            warn!(%wrong, "auditor: the report cannot be read; the reviewer is told");
            ResultText::error(format!("The report cannot be read: {wrong}. Send all of it again."))
        })?;
        if reported.is_empty() && talk.commands == 0 && talk.first.is_none() {
            if talk.told_to_look {
                return Ok(Ran::NeverLooked);
            }
            talk.told_to_look = true;
            return Err(ResultText::error(RUN_FIRST));
        }
        let findings = prove(reported, self.checkouts, &self.deps.config.model).await;
        if let Some(first) = &talk.first {
            let mut all: Vec<AuditFinding> = first.iter().filter(|f| !could_not_tell(f)).cloned().collect();
            all.extend(findings);
            return Ok(Ran::Reported(all));
        }
        match give_back(&findings) {
            Some(text) => {
                talk.first = Some(findings);
                Err(ResultText::error(text))
            }
            None => Ok(Ran::Reported(findings)),
        }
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

/// The conversation is over, and its last report is the first one, if any.
fn without_report(limit: Option<Limit>, first: Option<Vec<AuditFinding>>) -> Looked {
    match (limit, first) {
        (Some(Limit::Money), first) => Looked::OutOfMoney {
            findings: first.unwrap_or_default(),
        },
        (Some(Limit::Other(what)), Some(findings)) => Looked::Seen {
            findings,
            cut_off: Some(what),
        },
        (Some(Limit::Other(what)), None) => Looked::Unseen(format!("{what}, and no report of it could be read")),
        (None, _) => Looked::Unseen("no report of it could be read".to_string()),
    }
}

/// By the model that answered. When its name has no price, by the one that was asked:
/// a call that counts as free would lift the limit.
fn price(usage: &Usage, asked: &str) -> u64 {
    let answered = usage.model.as_deref().filter(|model| rate_for(model).is_some());
    cost_micros(
        answered.unwrap_or(asked),
        usage.input_tokens,
        usage.output_tokens,
        usage.cache_creation_input_tokens,
        usage.cache_read_input_tokens,
    )
}
