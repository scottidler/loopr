//! The tool loop: one conversation with the model per attempt.
//!
//! A round is one reply and the results of the tools that it asked for. The
//! model ends the attempt with `propose_bundle`, `done` or `need_help`.

use std::time::Instant;

use tracing::{info, warn};

use context::{ContextBuilder, ContextError, one_line};
use domain::{Bundle, FailureCause, FileRequest, Work};
use llm::{CallContext, LlmClient, Message, StopReason, Usage};
use worktree::Worktree;

use super::ask;
use super::create::Creates;
use super::files::save_requests;
use super::request::{self, INVALID_INPUT, Request};
use super::spend::Spend;
use super::{AttemptStore, Deps, ImplementerError, commit_context, forced, format_dropped_note};
use crate::action::AgentAction;
use crate::attempt::AttemptFiles;
use crate::conversation::{Conversation, Reply, ResultText, SUMMARY_PROMPT};
use crate::dispatch::{ActionResult, CommitContext, DispatchError, ToolExecutor, dispatch_action};
use crate::evidence::{RunLog, ScopeSnapshot};
use crate::lifeguard::{Decision, Lifeguard};
use crate::reply;

/// Cut-off replies in a row that end the attempt.
const MAX_CUT_OFF: u32 = 4;

/// Rounds in a row in which every tool failed: after so many the model is told
/// to change its approach, and after so many the attempt ends.
const FAILED_ROUNDS_HINT: u32 = 3;
const MAX_FAILED_ROUNDS: u32 = 5;

/// Replies in a row without a tool that end the attempt.
const MAX_STOPS: u32 = 2;

/// The model is told once, when so many rounds are left.
const ROUNDS_LEFT_NOTICE: u32 = 10;

/// Characters of the last tool error in the reason of an attempt that it ended.
/// The next attempt reads that reason.
const LAST_ERROR_CHARS: usize = 500;

const REMINDER: &str = "You stopped without ending the attempt. Go on with the next tool. When the Work is built and \
every criterion has its run, call `propose_bundle`. When you are blocked, call `need_help`.";

const CHANGE_APPROACH: &str = "Every tool failed in the last 3 rounds. Do not try the same again. Read the errors, \
then use another tool or another way.";

/// One attempt while it runs.
pub(super) struct Attempt<'a, L, T, S, C>
where
    L: LlmClient,
    T: ToolExecutor,
    S: AttemptStore,
    C: ContextBuilder,
{
    /// The caller's own, see `run_implementer`.
    pub(super) work: &'a mut Work,
    pub(super) worktree: &'a Worktree,
    pub(super) deps: &'a Deps<L, T, S, C>,
    pub(super) files: &'a mut AttemptFiles,
    /// How many files the Work had when the first message was written.
    files_at_start: usize,
    pub(super) commit_ctx: CommitContext,
    pub(super) spend: Spend,
    run_log: RunLog,
    lifeguard: Lifeguard,
    in_a_row: InARow,
    last_failure: Option<ToolFailure>,
}

/// A tool that failed itself. One that did not run, because an earlier one of the
/// same reply had failed, is none.
struct ToolFailure {
    tool: String,
    error: String,
}

/// What happened in the last replies without a break.
#[derive(Default)]
struct InARow {
    cut_off: u32,
    failed_rounds: u32,
    stops: u32,
}

/// The tools of one reply.
enum Ran {
    Ended(Box<Bundle>),
    Results(Vec<ResultText>),
}

pub(super) async fn run<L, T, S, C>(
    work: &mut Work,
    worktree: &Worktree,
    deps: &Deps<L, T, S, C>,
    files: &mut AttemptFiles,
) -> Result<Bundle, ImplementerError>
where
    L: LlmClient,
    T: ToolExecutor,
    S: AttemptStore,
    C: ContextBuilder,
{
    let attempt = Attempt {
        commit_ctx: commit_context(work, deps),
        files_at_start: work.files.len(),
        work,
        worktree,
        deps,
        files,
        spend: Spend::default(),
        run_log: RunLog::default(),
        lifeguard: Lifeguard::new(deps.config.max_repeat_action),
        in_a_row: InARow::default(),
        last_failure: None,
    };
    attempt.run().await
}

impl<L, T, S, C> Attempt<'_, L, T, S, C>
where
    L: LlmClient,
    T: ToolExecutor,
    S: AttemptStore,
    C: ContextBuilder,
{
    async fn run(mut self) -> Result<Bundle, ImplementerError> {
        let (deps, config) = (self.deps, &self.deps.config);
        let assembled = deps
            .context
            .build_for_implementer(self.work, self.worktree.path(), &deps.state)?;
        let first = assembled
            .first_user_text()
            .ok_or_else(|| ContextError::Assembly("the implementer's first message has no text".to_string()))?;
        let mut conversation = Conversation::new(first);
        let tools = request::schemas(&deps.tool_schemas, deps.phase.is_some());
        let mut summary_is_due = false;

        for round in 1..=config.max_iterations {
            self.files.end_turn().await;
            CallContext::begin_iteration(round);
            self.files.begin_turn();
            info!(iteration = round, work_id = %self.work.id, "implementer iteration start");

            if summary_is_due {
                self.summarize(&mut conversation).await?;
            }
            let (turn, usage) = self
                .spend
                .converse(
                    &deps.llm,
                    config,
                    &assembled.system_prompt,
                    conversation.messages(),
                    &tools,
                )
                .await?;
            let reply = Reply::new(turn);
            let stop_reason = reply.stop_reason();
            summary_is_due = stop_reason == StopReason::ContextFull || input_tokens(&usage) > config.compact_at_tokens;
            if stop_reason == StopReason::Refusal {
                return Err(ImplementerError::ended(
                    FailureCause::ModelRefused,
                    "the model refused to go on with this Work (stop reason `refusal`)",
                ));
            }

            let results = match self.run_tools(&reply).await? {
                Ran::Ended(bundle) => return Ok(*bundle),
                Ran::Results(results) => results,
            };
            let after = self.after_round(&reply, &results, &usage)?;
            let shown = conversation.add_round(reply, results, config.result_limits());
            match after {
                After::GoOn(texts) => texts.into_iter().for_each(|text| conversation.add_text(text)),
                After::Propose(reason, cause) => return self.force_propose(reason, cause).await,
            }
            // After the last round nobody reads the results any more.
            if round < config.max_iterations {
                self.files.showed(shown);
            }
            if config.max_iterations - round == ROUNDS_LEFT_NOTICE {
                conversation.add_text(format!("{ROUNDS_LEFT_NOTICE} rounds are left in this attempt."));
            }
        }
        let limit = config.max_iterations;
        self.force_propose("iteration cap reached", FailureCause::RoundsUsedUp { limit })
            .await
    }

    /// Run the tools of a reply, one at a time and in order, because evidence
    /// depends on the order of edits and runs. There is one result per request
    /// unless one of them ended the attempt.
    async fn run_tools(&mut self, reply: &Reply) -> Result<Ran, ImplementerError> {
        let mut results = Vec::new();
        let mut failed: Option<&str> = None;
        let mut asked_for_files = false;
        let phase = self.deps.phase.as_ref();
        for (tool, input) in reply.requests() {
            let Request { action, refusal } = Request::new(tool, input);
            if let Decision::Escalate(reason) = self.lifeguard.check_action(&action) {
                let tool = tool.to_string();
                return Err(ImplementerError::ended(FailureCause::ActionRepeated { tool }, reason));
            }
            let skipped = match failed {
                // It was written before the answer was known.
                _ if asked_for_files => Some(format!(
                    "`{tool}` did not run, because `{}` came before it in the same reply. Read the answer first.",
                    ask::TOOL
                )),
                Some(earlier) if refusal.is_none() && builds_on_the_earlier_tools(&action) => Some(format!(
                    "`{tool}` did not run, because `{earlier}` failed earlier in the same reply. Read that result first."
                )),
                _ => None,
            };
            let is_skipped = skipped.is_some();
            let mut refusal = refusal.or(skipped);
            let mut new_file = None;
            if refusal.is_none()
                && let Some(phase) = phase
            {
                match self.creates(phase, tool, input).await? {
                    Creates::Nothing => {}
                    Creates::File(path) => new_file = Some(path),
                    Creates::Refused(why) => refusal = Some(why),
                }
            }
            let result = match refusal {
                Some(refusal) => {
                    self.files.refused(&action, &refusal);
                    ResultText::error(refusal)
                }
                None if tool == ask::TOOL
                    && let Some(phase) = phase =>
                {
                    asked_for_files = true;
                    self.request_files(phase, &action, input).await?
                }
                None if let Some(path) = new_file => self.create(&action, input, path).await?,
                None => match self.dispatch(&action).await {
                    Ok(ActionResult::BundleCreated { bundle, .. } | ActionResult::Done(bundle)) => {
                        return Ok(Ran::Ended(Box::new(self.persist(bundle).await?)));
                    }
                    Ok(ActionResult::NeedHelp(reason)) => {
                        return Err(ImplementerError::ended(FailureCause::AskedForHelp, reason));
                    }
                    Ok(ActionResult::ToolOutput(output)) => ResultText::of_tool(tool, input, &output),
                    Ok(ActionResult::Committed { sha, dropped }) => {
                        self.of_commit(&format!("committed {sha}"), &dropped)
                    }
                    Ok(ActionResult::NothingToCommit { dropped }) => self.of_commit("nothing to commit", &dropped),
                    Ok(ActionResult::Error(error)) => ResultText::error(error),
                    // Such as a commit that a hook of the target refused: the
                    // model can fix that.
                    Err(e @ DispatchError::Git(_)) => ResultText::error(format!("`{tool}` failed: {e}")),
                    // Git could not be started or read.
                    Err(e) => return Err(e.into()),
                },
            };
            if result.is_error() {
                warn!(
                    tool,
                    error = without_input(&result.shown(LAST_ERROR_CHARS)),
                    "implementer: tool failed; the model is told"
                );
                failed.get_or_insert(tool);
                if !is_skipped {
                    self.last_failure = Some(ToolFailure {
                        tool: tool.to_string(),
                        error: result.shown(LAST_ERROR_CHARS),
                    });
                }
            }
            results.push(result);
        }
        Ok(Ran::Results(results))
    }

    /// The way to get more files into the running attempt: save `requests` with their
    /// answers, and go on with the Work as it was saved. A question for the operator ends
    /// the attempt.
    pub(super) async fn save_requests(
        &mut self,
        requests: Vec<FileRequest>,
    ) -> Result<Vec<FileRequest>, ImplementerError> {
        let denied = &self.deps.path_deny_patterns;
        let files_before = self.work.files.len();
        let saved = save_requests(self.work, &self.deps.store, self.worktree.path(), denied, requests).await?;
        if self.work.files.len() > files_before {
            // These runs did not watch the new files, so nobody knows whether one of them
            // was changed after a run.
            self.run_log.files_changed("a new file on the list");
        }
        match self.work.open_question() {
            Some(question) => Err(ImplementerError::ended(FailureCause::AskedForHelp, question)),
            None => Ok(saved),
        }
    }

    fn of_commit(&self, what: &str, dropped: &[String]) -> ResultText {
        let note = format_dropped_note("this commit", dropped, &self.work.files, self.commit_ctx.adds_new_files);
        ResultText::plain(format!("{what}\n{note}").trim_end())
    }

    /// `dispatch_action` plus the trace and the run log. What can change a file
    /// without `write` or `edit` is bracketed by hashes of the in-scope files: a
    /// `bash` call, and a commit, whose hooks belong to the target. A change
    /// makes the earlier runs stale, also when the action failed.
    async fn dispatch(&mut self, action: &AgentAction) -> Result<ActionResult, DispatchError> {
        let (work, worktree) = (&*self.work, self.worktree);
        let may_change_files = match action {
            AgentAction::RunTool { tool, .. } => tool == "bash",
            AgentAction::CommitChanges { .. } | AgentAction::ProposeBundle { .. } => true,
            AgentAction::Done { .. } | AgentAction::NeedHelp { .. } => false,
        };
        let before = if may_change_files {
            Some(ScopeSnapshot::take(worktree.path(), &work.files).await)
        } else {
            None
        };
        let started = Instant::now();
        let result = dispatch_action(action.clone(), work, worktree, &self.deps.tools, &self.commit_ctx).await;
        self.files.ran(action, &result, started.elapsed());
        if let Some(before) = before
            && ScopeSnapshot::take(worktree.path(), &work.files)
                .await
                .changed_since(&before)
        {
            self.run_log.files_changed(action.kind());
        }
        let result = result?;
        self.run_log.observe(action, &result);
        Ok(result)
    }

    /// Count what happens in a row, and decide what the model is told after the
    /// results of this round.
    fn after_round(&mut self, reply: &Reply, results: &[ResultText], usage: &Usage) -> Result<After, ImplementerError> {
        let mut texts = Vec::new();

        if let Some((limit, why)) = cut_off(reply.stop_reason(), usage) {
            self.in_a_row.cut_off += 1;
            warn!(
                in_a_row = self.in_a_row.cut_off,
                dropped = reply.dropped_request(),
                ran = results.len(),
                "implementer: {why}"
            );
            if self.in_a_row.cut_off == MAX_CUT_OFF {
                return Err(ImplementerError::ended(
                    FailureCause::RepliesCutOff { limit },
                    format!("{MAX_CUT_OFF} replies in a row were cut off. The last one: {why}"),
                ));
            }
            texts.push(cut_off_text(&why, reply.dropped_request()));
        } else {
            self.in_a_row.cut_off = 0;
        }

        // A round without tools says nothing about them.
        if !results.is_empty() {
            if results.iter().all(ResultText::is_error) {
                self.in_a_row.failed_rounds += 1;
            } else {
                self.in_a_row.failed_rounds = 0;
            }
            if self.in_a_row.failed_rounds == MAX_FAILED_ROUNDS
                && let Some(ToolFailure { tool, error }) = self.last_failure.take()
            {
                return Err(ImplementerError::ended(
                    FailureCause::ToolsFailed { tool },
                    format!("every tool failed in {MAX_FAILED_ROUNDS} rounds in a row. The last error: {error}"),
                ));
            }
            if self.in_a_row.failed_rounds == FAILED_ROUNDS_HINT {
                texts.push(CHANGE_APPROACH.to_string());
            }
        }

        if results.is_empty() && self.in_a_row.cut_off == 0 {
            self.in_a_row.stops += 1;
            if self.in_a_row.stops == MAX_STOPS {
                return Ok(After::Propose("the model stopped twice", FailureCause::NoToolUsed));
            }
            texts.push(REMINDER.to_string());
        } else {
            self.in_a_row.stops = 0;
        }
        Ok(After::GoOn(texts))
    }

    /// Replace the older messages by a summary, when there are enough of them. A
    /// summary that fails does not end the attempt, but one that reaches the cost
    /// cap does.
    async fn summarize(&mut self, conversation: &mut Conversation) -> Result<(), ImplementerError> {
        let Some(older) = conversation.older() else {
            return Ok(());
        };
        info!("implementer: summarizing the older messages");
        let messages = [Message::user(older.text())];
        let (llm, config) = (&self.deps.llm, &self.deps.config);
        match self.spend.call(llm, config, SUMMARY_PROMPT, &messages).await {
            Ok(reply::Reply::Whole(text) | reply::Reply::CutOff { text, .. }) => older.replace(&text),
            Err(ImplementerError::Llm(e)) => {
                warn!(error = %e, "implementer: no summary; long older results are removed instead");
                older.summary_failed();
            }
            Err(e) => return Err(e),
        }
        // The answer to a request can be among the messages that are gone, and the first
        // message has the list from before it.
        if self.work.files.len() > self.files_at_start {
            let files = self.work.files.iter().map(|file| format!("\n- {}", one_line(file)));
            conversation.add_text(format!(
                "Allowed Files as they are now. An older list in this conversation lacks what was added since:{}",
                files.collect::<String>()
            ));
        }
        Ok(())
    }

    async fn persist(&mut self, mut bundle: Bundle) -> Result<Bundle, ImplementerError> {
        bundle.model = self.spend.model.clone();
        bundle.recorded_runs = std::mem::take(&mut self.run_log).into_recorded();
        self.save(bundle).await
    }

    /// Every Bundle of an attempt is saved here. The review can end in a later
    /// daemon, so the Bundle itself says where its Implementer ran and what that
    /// changed.
    async fn save(&self, mut bundle: Bundle) -> Result<Bundle, ImplementerError> {
        bundle.implementer_run = self.deps.run_id.clone();
        bundle.changed_files = self.files.changed_files(&self.work.files).await;
        bundle.id = self.deps.store.persist(bundle.clone()).await?;
        Ok(bundle)
    }

    async fn force_propose(mut self, reason: &str, cause: FailureCause) -> Result<Bundle, ImplementerError> {
        self.files.end_turn().await;
        let started = Instant::now();
        let proposed = forced::propose(
            self.work,
            self.worktree,
            self.deps,
            &self.commit_ctx,
            std::mem::take(&mut self.run_log),
            reason,
            cause,
        )
        .await;
        let result = match proposed {
            Ok(bundle) => self.save(bundle).await,
            Err(e) => Err(e),
        };
        self.files.force_proposed(&result, started.elapsed());
        result
    }
}

/// How the attempt goes on after a round.
enum After {
    /// With these texts at the end of the user message.
    GoOn(Vec<String>),
    /// It is over, for this reason, and the model did not end it. The cause is
    /// for the records, when there is nothing to propose.
    Propose(&'static str, FailureCause),
}

/// These say that the tools before them did what they should. The model cannot
/// know that when one of the same reply failed: a failed `edit` could be followed
/// by a green test of the old code and a Bundle.
fn builds_on_the_earlier_tools(action: &AgentAction) -> bool {
    match action {
        AgentAction::CommitChanges { .. } | AgentAction::ProposeBundle { .. } | AgentAction::Done { .. } => true,
        AgentAction::RunTool { .. } | AgentAction::NeedHelp { .. } => false,
    }
}

/// `error` up to where it quotes what the model wrote as input. That belongs in
/// the trace and not in the log.
fn without_input(error: &str) -> &str {
    match error.find(INVALID_INPUT) {
        Some(at) => &error[..at + INVALID_INPUT.len()],
        None => error,
    }
}

/// All input of a call, cached or not.
fn input_tokens(usage: &Usage) -> u64 {
    usage.input_tokens + usage.cache_creation_input_tokens + usage.cache_read_input_tokens
}

/// The limit that cut the reply off, and why it is unfinished. `None` when it is
/// complete. A reply that reached `llm.max-tokens` has exactly that many output
/// tokens. The limit has its number, because a raised one is another limit: a
/// further attempt can end otherwise.
fn cut_off(stop_reason: StopReason, usage: &Usage) -> Option<(String, String)> {
    match stop_reason {
        StopReason::MaxTokens => Some((
            format!("llm.max-tokens {}", usage.output_tokens),
            format!(
                "your reply was cut off at the limit of {} output tokens (`llm.max-tokens`)",
                usage.output_tokens
            ),
        )),
        StopReason::ContextFull => Some((
            "the context window".to_string(),
            "your reply was cut off, because this conversation filled the model's context window".to_string(),
        )),
        StopReason::ToolUse | StopReason::EndTurn | StopReason::Refusal => None,
    }
}

fn cut_off_text(why: &str, dropped: Option<&str>) -> String {
    let dropped = match dropped {
        Some(tool) => format!(" Its last request, for `{tool}`, was not complete, so it did not run."),
        None => String::new(),
    };
    format!(
        "Note: {why}.{dropped} Go on from there in smaller steps, with fewer tools per reply. Split a big file: `write` \
         the first part, then add the rest with `edit`."
    )
}

#[cfg(test)]
mod tests;
