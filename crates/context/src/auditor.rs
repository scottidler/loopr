//! The first message of an audit of the merged branch.

use std::time::Duration;

use domain::AuditSentence;
use llm::{Message, MessageContent};
use serde::Serialize;
use tracing::instrument;

use crate::implementer::CHARS_PER_TOKEN;
use crate::{AssembledContext, Block, ContextError, InlineContextBuilder, intent_block};

/// What `build_for_auditor` tells a reviewer of the final audit.
#[derive(Debug, Clone)]
pub struct AuditRequest<'a> {
    /// The plan, with a number in front of each item.
    pub plan: &'a str,
    /// The items of the Intent of the plan. Empty without one.
    pub intent: &'a [String],
    pub base_commit: Option<&'a str>,
    pub head_commit: &'a str,
    pub changes: &'a AuditChanges,
    pub build_commands: &'a [String],
    /// Why the old code could not be built.
    pub old_unusable: Option<&'a str>,
    /// The titles of the Works that were given up.
    pub given_up: &'a [String],
    /// The findings that the operator has overruled, one line each.
    pub dismissed: &'a [String],
    /// The commit before the last change. `Some` when the look at everything at once
    /// is about that change alone, and `changes` are the ones since then.
    pub fix_base: Option<&'a str>,
    pub job: AuditJob<'a>,
    pub command_seconds: u64,
    pub proof_seconds: u64,
    pub start_seconds: u64,
}

#[derive(Debug, Clone, Copy)]
pub enum AuditJob<'a> {
    /// These sentences alone, with the tools of loopr.
    Sentences {
        sentences: &'a [AuditSentence],
        rounds: u32,
    },
    /// The whole branch, with the tools of loopr.
    Branch { rounds: u32, time: Option<Duration> },
    /// The whole branch, by a program that has a shell of its own. Its last message is
    /// the report.
    BranchAlone { time: Duration },
}

/// What the branch changed, as far as it fits into a prompt.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AuditChanges {
    Diff(String),
    /// One line per changed file, instead of a diff that is too long.
    Files(String),
    /// The two versions are the same, or the old one is not recorded.
    None,
}

#[derive(Serialize)]
struct RulesCtx {
    command_seconds: u64,
    proof_seconds: u64,
    start_seconds: u64,
}

#[derive(Serialize)]
struct WholeCtx<'a> {
    fix_base: Option<&'a str>,
    own_shell: bool,
    rounds: Option<u32>,
    minutes: Option<u64>,
    #[serde(flatten)]
    rules: RulesCtx,
}

#[derive(Serialize)]
struct BranchCtx<'a> {
    intent: Option<Block>,
    plan: Block,
    base_commit: Option<&'a str>,
    head_commit: &'a str,
    build_commands: &'a [String],
    given_up: &'a [String],
    dismissed: &'a [String],
    fix_base: Option<&'a str>,
    old_unusable: Option<Block>,
    diff: Option<Block>,
    files: Option<Block>,
    no_change: bool,
}

#[derive(Serialize)]
struct SentencesCtx<'a> {
    sentences: Vec<SentenceCtx<'a>>,
    rounds: u32,
}

#[derive(Serialize)]
struct SentenceCtx<'a> {
    number: usize,
    heading: &'a str,
    text: Block,
}

impl InlineContextBuilder {
    /// The message has two blocks for sentences. The first one is the same for all
    /// sentences of an audit, so that it is paid for in full only once. For the whole
    /// branch there is only that one, and the rules are other ones.
    #[instrument(
        name = "context.build_for_auditor",
        level = "debug",
        skip_all,
        fields(
            role = "auditor",
            system_chars = tracing::field::Empty,
            user_chars = tracing::field::Empty,
            token_estimate = tracing::field::Empty,
        ),
        err,
    )]
    pub(crate) fn auditor_impl(&self, request: &AuditRequest<'_>) -> Result<AssembledContext, ContextError> {
        let rules = RulesCtx {
            command_seconds: request.command_seconds,
            proof_seconds: request.proof_seconds,
            start_seconds: request.start_seconds,
        };
        let (diff, files) = match request.changes {
            AuditChanges::Diff(diff) => (Some(Block::fenced(diff)), None),
            AuditChanges::Files(files) => (None, Some(Block::fenced(files))),
            AuditChanges::None => (None, None),
        };
        let branch = BranchCtx {
            intent: intent_block(request.intent),
            plan: Block::fenced(request.plan),
            base_commit: request.base_commit,
            head_commit: request.head_commit,
            build_commands: request.build_commands,
            given_up: request.given_up,
            dismissed: request.dismissed,
            fix_base: request.fix_base,
            old_unusable: request.old_unusable.map(Block::fenced),
            no_change: diff.is_none() && files.is_none(),
            diff,
            files,
        };
        let whole = |own_shell, rounds, time: Option<Duration>, rules| {
            let minutes = time.map(|time| (time.as_secs() / 60).max(1));
            let whole = WholeCtx {
                fix_base: request.fix_base,
                own_shell,
                rounds,
                minutes,
                rules,
            };
            self.loader.render("agents/auditor/whole.pmt", &whole)
        };
        let branch = self.loader.render("agents/auditor/merged.pmt", &branch)?;
        let (system_prompt, own) = match request.job {
            AuditJob::Sentences { sentences, rounds } => {
                let own = SentencesCtx {
                    sentences: sentences.iter().map(shown).collect(),
                    rounds,
                };
                (
                    self.loader.render("agents/auditor/rules.pmt", &rules)?,
                    Some(self.loader.render("agents/auditor/sentences.pmt", &own)?),
                )
            }
            AuditJob::Branch { rounds, time } => (whole(false, Some(rounds), time, rules)?, None),
            AuditJob::BranchAlone { time } => (whole(true, None, Some(time), rules)?, None),
        };

        let user_chars = branch.len() + own.as_ref().map_or(0, String::len);
        let token_estimate = (system_prompt.len() + user_chars) / CHARS_PER_TOKEN;
        let span = tracing::Span::current();
        span.record("system_chars", system_prompt.len());
        span.record("user_chars", user_chars);
        span.record("token_estimate", token_estimate);
        let mut message = Message::user(branch);
        message.content.extend(own.map(|text| MessageContent::Text { text }));
        Ok(AssembledContext {
            system_prompt,
            messages: vec![message],
            token_estimate,
        })
    }
}

fn shown(sentence: &AuditSentence) -> SentenceCtx<'_> {
    SentenceCtx {
        number: sentence.number,
        heading: &sentence.heading,
        text: Block::fenced(&sentence.text),
    }
}

#[cfg(test)]
mod tests;
