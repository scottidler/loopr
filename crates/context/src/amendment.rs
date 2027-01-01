//! The question whether a plan still promises the same with a change to its text.

use domain::Change;
use llm::Message;
use serde::Serialize;
use tracing::instrument;

use crate::implementer::CHARS_PER_TOKEN;
use crate::{AssembledContext, Block, ContextError, InlineContextBuilder, intent_block};

/// What `build_for_amendment` tells whoever checks a change.
#[derive(Debug, Clone)]
pub struct AmendmentRequest<'a> {
    /// The plan before the change, with a number in front of each item.
    pub plan: &'a str,
    /// The items of the Intent of the plan. Empty without one.
    pub intent: &'a [String],
    /// The numbers of all items that only the author may change.
    pub protected: &'a [usize],
    pub changes: &'a [Change],
    pub proof: &'a str,
    /// It is a program with a shell of its own, and its last message is the answer.
    pub own_shell: bool,
}

#[derive(Serialize)]
struct RulesCtx {
    own_shell: bool,
}

#[derive(Serialize)]
struct AmendmentCtx {
    intent: Option<Block>,
    plan: Block,
    protected: String,
    changes: Vec<ChangeCtx>,
    proof: Block,
}

#[derive(Serialize)]
struct ChangeCtx {
    item: usize,
    was: Block,
    now: Block,
}

impl InlineContextBuilder {
    #[instrument(name = "context.build_for_amendment", level = "debug", skip_all, fields(changes = request.changes.len()), err)]
    pub(crate) fn amendment_impl(&self, request: &AmendmentRequest<'_>) -> Result<AssembledContext, ContextError> {
        let protected: Vec<String> = request.protected.iter().map(|item| format!("[{item}]")).collect();
        let changes = request.changes.iter().map(|change| ChangeCtx {
            item: change.item,
            was: Block::fenced(&change.was),
            now: Block::fenced(&change.now),
        });
        let message = AmendmentCtx {
            intent: intent_block(request.intent),
            plan: Block::fenced(request.plan),
            protected: protected.join(", "),
            changes: changes.collect(),
            proof: Block::fenced(request.proof),
        };
        let rules = RulesCtx {
            own_shell: request.own_shell,
        };
        let system_prompt = self.loader.render("agents/auditor/promises.pmt", &rules)?;
        let message = self.loader.render("agents/auditor/amended.pmt", &message)?;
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
