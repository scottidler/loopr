//! The first message of an audit of the merged branch.

use domain::AuditSentence;
use llm::{Message, MessageContent};
use serde::Serialize;
use tracing::instrument;

use crate::implementer::CHARS_PER_TOKEN;
use crate::{AssembledContext, Block, ContextError, InlineContextBuilder};

/// What `build_for_auditor` tells a reviewer of the final audit.
#[derive(Debug, Clone)]
pub struct AuditRequest<'a> {
    /// The plan, with a number in front of each item.
    pub plan: &'a str,
    pub base_commit: Option<&'a str>,
    pub head_commit: &'a str,
    pub changes: &'a AuditChanges,
    pub build_commands: &'a [String],
    /// Why the old code could not be built.
    pub old_unusable: Option<&'a str>,
    /// The titles of the Works that were given up.
    pub given_up: &'a [String],
    pub sentences: &'a [AuditSentence],
    pub rounds: u32,
    pub command_seconds: u64,
    pub proof_seconds: u64,
    pub start_seconds: u64,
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
struct BranchCtx<'a> {
    plan: Block,
    base_commit: Option<&'a str>,
    head_commit: &'a str,
    build_commands: &'a [String],
    given_up: &'a [String],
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
    /// The message has two blocks. The first one is the same for all sentences of an
    /// audit, so that it is paid for in full only once.
    #[instrument(
        name = "context.build_for_auditor",
        level = "debug",
        skip_all,
        fields(
            role = "auditor",
            sentences = request.sentences.len(),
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
            plan: Block::fenced(request.plan),
            base_commit: request.base_commit,
            head_commit: request.head_commit,
            build_commands: request.build_commands,
            given_up: request.given_up,
            old_unusable: request.old_unusable.map(Block::fenced),
            no_change: diff.is_none() && files.is_none(),
            diff,
            files,
        };
        let sentences = request.sentences.iter().map(|s| SentenceCtx {
            number: s.number,
            heading: &s.heading,
            text: Block::fenced(&s.text),
        });
        let sentences = SentencesCtx {
            sentences: sentences.collect(),
            rounds: request.rounds,
        };
        let system_prompt = self.loader.render("agents/auditor/rules.pmt", &rules)?;
        let branch = self.loader.render("agents/auditor/branch.pmt", &branch)?;
        let sentences = self.loader.render("agents/auditor/sentences.pmt", &sentences)?;

        let user_chars = branch.len() + sentences.len();
        let token_estimate = (system_prompt.len() + user_chars) / CHARS_PER_TOKEN;
        let span = tracing::Span::current();
        span.record("system_chars", system_prompt.len());
        span.record("user_chars", user_chars);
        span.record("token_estimate", token_estimate);
        let mut message = Message::user(branch);
        message.content.push(MessageContent::Text { text: sentences });
        Ok(AssembledContext {
            system_prompt,
            messages: vec![message],
            token_estimate,
        })
    }
}

#[cfg(test)]
mod tests;
