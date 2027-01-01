//! The conversation of one attempt: the messages that go to the model, and the
//! rules of the API for them. It makes no model call and runs no tool.
//!
//! What always holds for the messages: every tool request has its result in the
//! next message, results come before text, no message is empty, and user and
//! assistant take turns, starting with the user. A thinking block belongs to
//! everything before it, and the API refuses it after a change there. So
//! whatever changes older messages removes the thinking from all of them.

mod result;

use std::fmt::Write;

use serde::Serialize;
use serde_json::Value;
use tracing::{debug, warn};

use context::cut::{cut, fair_shares};
use llm::{Message, MessageContent, MessageRole, StopReason, Turn};

pub use result::ResultText;

/// The system prompt of the call that summarizes. It is v4's up to the bullet
/// points.
pub const SUMMARY_PROMPT: &str = "You are a context compactor. Summarize the following conversation \
history into a concise recap. Preserve: key findings, file contents that were analyzed, decisions made, \
and any state the assistant needs to continue its work. Be factual and structured. Use bullet points. \
The task itself stays in the conversation, so do not repeat it. An earlier summary does not stay: your \
recap replaces it, so carry over what still matters.";

/// The newest messages that a summary never replaces.
const KEPT_MESSAGES: usize = 6;

/// Fewer older messages than this are not worth a summary.
const MIN_OLDER_MESSAGES: usize = 6;

/// Characters of one tool input or result that the model which summarizes sees
/// (v4's value).
const SUMMARY_BLOCK_CHARS: usize = 4_000;

/// When a summary fails, old results over this many characters are removed.
const SMALL_RESULT_CHARS: usize = 200;

const REMOVED_RESULT: &str = "removed, read it again if needed";
const NOT_RUN: &str = "This tool did not run.";
const NO_OUTPUT: &str = "(no output)";

/// How much of the tool results reaches the model, in characters. Notes and
/// markers come on top.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ResultLimits {
    /// For one result.
    pub max_result_chars: usize,
    /// For all results of one round.
    pub max_round_chars: usize,
}

/// How much of one result reached the model, in characters and without its notes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct Shown {
    pub shown: usize,
    pub of: usize,
}

/// A reply of the model without the parts that must not go back to the API.
#[derive(Debug)]
pub struct Reply {
    content: Vec<MessageContent>,
    stop_reason: StopReason,
    dropped_request: Option<String>,
}

impl Reply {
    /// When the reply was cut off and ends in a tool request, that request is
    /// dropped: its input can be incomplete and still parse. Blank text goes
    /// too, because the API refuses it in a message, and with it the thinking
    /// that came after it. The same goes for thinking after input that is not an
    /// object, because that input is sent back as an empty one. Thinking at the
    /// end goes too, which can be cut off. A reply with only thinking is then
    /// empty, and adds no message.
    pub fn new(turn: Turn) -> Self {
        let Turn {
            mut content,
            stop_reason,
        } = turn;
        let mut dropped_request = None;
        if matches!(stop_reason, StopReason::MaxTokens | StopReason::ContextFull)
            && let Some(MessageContent::ToolUse { name, .. }) = content.last()
        {
            debug!(tool = %name, ?stop_reason, "conversation: unfinished tool request dropped");
            dropped_request = Some(name.clone());
            content.pop();
        }
        let mut after_a_change = false;
        content.retain(|block| {
            let is_blank = matches!(block, MessageContent::Text { text } if text.trim().is_empty());
            let is_replaced = matches!(block, MessageContent::ToolUse { input, .. } if !input.is_object());
            after_a_change |= is_blank || is_replaced;
            !is_blank && !(after_a_change && is_thinking(block))
        });
        while content.last().is_some_and(is_thinking) {
            content.pop();
        }
        Self {
            content,
            stop_reason,
            dropped_request,
        }
    }

    /// The name and the input of each tool request, in order. Input that is not
    /// an object is what the model wrote instead of one: such a tool must not
    /// run.
    pub fn requests(&self) -> impl Iterator<Item = (&str, &Value)> {
        self.content.iter().filter_map(|block| match block {
            MessageContent::ToolUse { name, input, .. } => Some((name.as_str(), input)),
            _ => None,
        })
    }

    pub fn stop_reason(&self) -> StopReason {
        self.stop_reason
    }

    /// The tool of the request that was cut off.
    pub fn dropped_request(&self) -> Option<&str> {
        self.dropped_request.as_deref()
    }

    /// Nothing is left of it, so it adds no message.
    pub fn is_empty(&self) -> bool {
        self.content.is_empty()
    }
}

#[derive(Debug)]
pub struct Conversation {
    messages: Vec<Message>,
    /// Which block of the first message is the summary.
    summary: Option<usize>,
    /// After a summary that failed: no new one while there are fewer messages.
    wait_until: usize,
}

impl Conversation {
    /// `first` is the user message that stays whole.
    pub fn new(first: impl Into<String>) -> Self {
        Self {
            messages: vec![Message::user(first)],
            summary: None,
            wait_until: 0,
        }
    }

    pub fn messages(&self) -> &[Message] {
        &self.messages
    }

    /// Add a reply together with the results of its requests, in their order.
    /// A request without a result gets one that says so. After a reply without
    /// requests, the next message has to come from `add_text`. Returns how much of
    /// each result is in the conversation.
    pub fn add_round(&mut self, reply: Reply, results: Vec<ResultText>, limits: ResultLimits) -> Vec<Shown> {
        let ids: Vec<String> = reply
            .content
            .iter()
            .filter_map(|block| match block {
                MessageContent::ToolUse { id, .. } => Some(id.clone()),
                _ => None,
            })
            .collect();
        if results.len() != ids.len() {
            warn!(
                requests = ids.len(),
                results = results.len(),
                "conversation: not one result per tool request"
            );
        }
        if !reply.content.is_empty() {
            debug_assert!(
                self.messages
                    .last()
                    .is_some_and(|m| matches!(m.role, MessageRole::User)),
                "a reply without requests needs `add_text` after it"
            );
            self.messages.push(Message {
                role: MessageRole::Assistant,
                content: reply.content,
            });
        }
        if ids.is_empty() {
            return Vec::new();
        }

        let sizes: Vec<Option<usize>> = results
            .iter()
            .map(|result| Some(result.chars().min(limits.max_result_chars)))
            .collect();
        let shares = fair_shares(&sizes, limits.max_round_chars);
        let sizes = results.iter().zip(&shares).map(|(result, share)| Shown {
            shown: *share,
            of: result.chars(),
        });
        let sizes = sizes.collect();
        let mut shown = results
            .iter()
            .zip(shares)
            .map(|(result, share)| (result.shown(share), result.is_error()));
        let content = ids
            .into_iter()
            .map(|tool_use_id| {
                let (content, is_error) = shown.next().unwrap_or_else(|| (NOT_RUN.to_string(), true));
                MessageContent::ToolResult {
                    tool_use_id,
                    content,
                    is_error,
                }
            })
            .collect();
        self.messages.push(Message {
            role: MessageRole::User,
            content,
        });
        sizes
    }

    /// Add harness text at the end of the last user message, or as a new one
    /// after a reply. Blank text adds nothing.
    pub fn add_text(&mut self, text: impl Into<String>) {
        let text = text.into();
        if text.trim().is_empty() {
            return;
        }
        match self.messages.last_mut() {
            Some(last) if matches!(last.role, MessageRole::User) => last.content.push(MessageContent::Text { text }),
            _ => self.messages.push(Message::user(text)),
        }
    }

    /// The messages that a summary can replace, or `None` when there are too
    /// few of them or the last summary failed a short while ago.
    pub fn older(&mut self) -> Option<Older<'_>> {
        if self.messages.len() < self.wait_until {
            return None;
        }
        // The first message stays, and so do the newest ones. Those start with
        // an assistant message, so no request is separated from its result.
        let newest = self.messages.len().checked_sub(KEPT_MESSAGES)?;
        let end = (1..=newest)
            .rev()
            .find(|&at| matches!(self.messages[at].role, MessageRole::Assistant))?;
        (end > MIN_OLDER_MESSAGES).then_some(Older {
            conversation: self,
            end,
        })
    }

    /// No message is empty after that, because no reply is only thinking.
    fn remove_thinking(&mut self) {
        for message in &mut self.messages {
            message.content.retain(|block| !is_thinking(block));
        }
    }
}

/// The messages between the first one and the newest ones.
#[derive(Debug)]
pub struct Older<'a> {
    conversation: &'a mut Conversation,
    /// They are `1..end`.
    end: usize,
}

impl Older<'_> {
    /// What the model that summarizes reads, for the user message. It includes
    /// the task and the summary that the new one replaces, and no thinking.
    pub fn text(&self) -> String {
        let mut out = String::from("Summarize this conversation history:\n\n");
        let messages = &self.conversation.messages;
        for (at, block) in messages[0].content.iter().enumerate() {
            let heading = if self.conversation.summary == Some(at) { "earlier summary" } else { "task" };
            let _ = writeln!(out, "--- {heading} ---");
            write_block(&mut out, block);
        }
        for message in &messages[1..self.end] {
            let role = match message.role {
                MessageRole::User => "user",
                MessageRole::Assistant => "assistant",
            };
            let _ = writeln!(out, "--- {role} ---");
            for block in message.content.iter().filter(|block| !is_thinking(block)) {
                write_block(&mut out, block);
            }
        }
        out
    }

    /// Put the summary in place of the older messages and of the summary before
    /// it. A blank one counts as failed.
    pub fn replace(self, summary: &str) {
        if summary.trim().is_empty() {
            warn!("conversation: the summary is empty");
            return self.summary_failed();
        }
        let conversation = self.conversation;
        conversation.messages.drain(1..self.end);
        conversation.remove_thinking();
        let block = MessageContent::Text {
            text: format!("[Context compacted: a summary of the earlier messages, which are gone]\n\n{summary}"),
        };
        let first = &mut conversation.messages[0].content;
        match conversation.summary {
            Some(at) => first[at] = block,
            None => {
                conversation.summary = Some(first.len());
                first.push(block);
            }
        }
        conversation.wait_until = 0;
        debug!(
            replaced = self.end - 1,
            messages = conversation.messages.len(),
            "conversation: older messages summarized"
        );
    }

    /// There is no summary: remove the older results instead, except for small
    /// ones, and wait for a few more messages before the next try.
    pub fn summary_failed(self) {
        let conversation = self.conversation;
        let mut removed = 0;
        for block in conversation.messages[1..self.end]
            .iter_mut()
            .flat_map(|m| &mut m.content)
        {
            if let MessageContent::ToolResult { content, .. } = block
                && content.chars().count() > SMALL_RESULT_CHARS
            {
                *content = REMOVED_RESULT.to_string();
                removed += 1;
            }
        }
        conversation.remove_thinking();
        conversation.wait_until = conversation.messages.len() + MIN_OLDER_MESSAGES;
        debug!(removed, "conversation: older results removed, there is no summary");
    }
}

fn is_thinking(block: &MessageContent) -> bool {
    matches!(
        block,
        MessageContent::Other(block) if matches!(block["type"].as_str(), Some("thinking" | "redacted_thinking"))
    )
}

fn write_block(out: &mut String, block: &MessageContent) {
    let short = |text: &str| cut(text, SUMMARY_BLOCK_CHARS, "");
    let _ = match block {
        MessageContent::Text { text } => writeln!(out, "{text}"),
        MessageContent::ToolUse { name, input, .. } => {
            writeln!(out, "[tool call: {name} args={}]", short(&input.to_string()))
        }
        MessageContent::ToolResult { content, is_error, .. } => {
            let kind = if *is_error { "tool error" } else { "tool result" };
            writeln!(out, "[{kind}] {}", short(content))
        }
        MessageContent::Other(block) => writeln!(out, "{}", short(&block.to_string())),
    };
}

#[cfg(test)]
pub(crate) mod signature;
#[cfg(test)]
mod tests;
