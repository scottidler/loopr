//! The question whether the plan demands what a reviewer of the final audit found.

use llm::Message;
use serde::Serialize;
use tracing::instrument;

use crate::implementer::CHARS_PER_TOKEN;
use crate::{AssembledContext, Block, ContextError, InlineContextBuilder, intent_block};

/// What `build_for_opinion` tells a reviewer about the findings of another one.
#[derive(Debug, Clone)]
pub struct OpinionRequest<'a> {
    /// The plan, with a number in front of each item.
    pub plan: &'a str,
    /// The items of the Intent of the plan. Empty without one.
    pub intent: &'a [String],
    pub claims: &'a [Claim<'a>],
    /// The titles of the Works that were given up.
    pub given_up: &'a [String],
    /// A quote with fewer words has to be a whole item of the plan.
    pub quote_words: usize,
    /// It is a program with a shell of its own, and its last message is the answer.
    pub own_shell: bool,
}

/// One finding, with its proof.
#[derive(Debug, Clone)]
pub struct Claim<'a> {
    /// Its number in the audit.
    pub number: usize,
    pub sentence_number: usize,
    /// The plan's own words.
    pub sentence: &'a str,
    pub defect: &'a str,
    pub start_command: &'a str,
    pub script: &'a str,
    /// What the proof did on each version, in words of loopr.
    pub old: String,
    pub new: String,
}

#[derive(Serialize)]
struct RulesCtx {
    quote_words: usize,
    own_shell: bool,
}

#[derive(Serialize)]
struct ClaimsCtx<'a> {
    intent: Option<Block>,
    plan: Block,
    given_up: &'a [String],
    claims: Vec<ClaimCtx<'a>>,
}

#[derive(Serialize)]
struct ClaimCtx<'a> {
    number: usize,
    sentence_number: usize,
    sentence: Block,
    defect: Block,
    start_command: Block,
    script: Block,
    old: &'a str,
    new: &'a str,
}

impl InlineContextBuilder {
    #[instrument(name = "context.build_for_opinion", level = "debug", skip_all, fields(claims = request.claims.len()), err)]
    pub(crate) fn opinion_impl(&self, request: &OpinionRequest<'_>) -> Result<AssembledContext, ContextError> {
        let rules = RulesCtx {
            quote_words: request.quote_words,
            own_shell: request.own_shell,
        };
        let claims = request.claims.iter().map(|claim| ClaimCtx {
            number: claim.number,
            sentence_number: claim.sentence_number,
            sentence: Block::fenced(claim.sentence),
            defect: Block::fenced(claim.defect),
            start_command: Block::fenced(claim.start_command),
            script: Block::fenced(claim.script),
            old: &claim.old,
            new: &claim.new,
        });
        let message = ClaimsCtx {
            intent: intent_block(request.intent),
            plan: Block::fenced(request.plan),
            given_up: request.given_up,
            claims: claims.collect(),
        };
        let system_prompt = self.loader.render("agents/auditor/opinion.pmt", &rules)?;
        let message = self.loader.render("agents/auditor/findings.pmt", &message)?;
        let token_estimate = (system_prompt.len() + message.len()) / CHARS_PER_TOKEN;
        Ok(AssembledContext {
            system_prompt,
            messages: vec![Message::user(message)],
            token_estimate,
        })
    }
}

#[cfg(test)]
mod tests;
