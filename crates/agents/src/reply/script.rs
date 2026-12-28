//! A model for the tests of cut-off replies, shared by the roles.

use std::collections::VecDeque;
use std::sync::Mutex;

use llm::{FatalReason, LlmClient, LlmError, Message, MessageContent, MessageRole, ToolCall, ToolSchema, Usage};

/// The model refused, and that cost `usage`.
pub(crate) fn refused(usage: Usage) -> LlmError {
    LlmError::Fatal {
        reason: FatalReason::Refused {
            message: "the model refused to answer".to_string(),
            usage,
        },
    }
}

/// Plays its replies and keeps the messages of every call. Panics on a call past
/// the script.
#[derive(Default)]
pub(crate) struct Script {
    replies: Mutex<VecDeque<Result<(String, Usage), LlmError>>>,
    calls: Mutex<Vec<Vec<Message>>>,
}

impl Script {
    pub(crate) fn whole(self, text: &str) -> Self {
        self.push(Ok((text.to_string(), Usage::default())))
    }

    /// A reply that was cut off at 20,000 output tokens, with that usage.
    pub(crate) fn cut(self, text: &str) -> Self {
        self.push(Err(LlmError::Truncated {
            text: text.to_string(),
            limit: 20_000,
            usage: Usage {
                output_tokens: 20_000,
                model: Some("claude-sonnet-4-6".to_string()),
                ..Usage::default()
            },
        }))
    }

    pub(crate) fn refused(self) -> Self {
        self.push(Err(refused(Usage::default())))
    }

    fn push(self, reply: Result<(String, Usage), LlmError>) -> Self {
        self.replies.lock().unwrap().push_back(reply);
        self
    }

    pub(crate) fn calls(&self) -> usize {
        self.calls.lock().unwrap().len()
    }

    /// The messages of call `n`, counted from 1, with their roles. No two that
    /// follow each other have the same one.
    pub(crate) fn asked(&self, n: usize) -> Vec<(&'static str, String)> {
        let calls = self.calls.lock().unwrap();
        let messages: Vec<_> = calls[n - 1].iter().map(role_and_text).collect();
        assert!(messages.windows(2).all(|pair| pair[0].0 != pair[1].0), "{messages:?}");
        messages
    }

    /// The text of the last message of call `n`, which is always the user's.
    pub(crate) fn last_asked(&self, n: usize) -> String {
        let (role, text) = self.asked(n).pop().unwrap();
        assert_eq!(role, "user");
        text
    }
}

pub(crate) fn role_and_text(message: &Message) -> (&'static str, String) {
    let role = match message.role {
        MessageRole::User => "user",
        MessageRole::Assistant => "assistant",
    };
    match message.content.as_slice() {
        [MessageContent::Text { text }] => (role, text.clone()),
        other => panic!("not one text: {other:?}"),
    }
}

impl LlmClient for Script {
    async fn complete_with_tool(
        &self,
        _: &str,
        _: &str,
        _: ToolSchema,
        _: Option<&str>,
    ) -> Result<(ToolCall, Usage), LlmError> {
        unreachable!("the agents make free calls only")
    }

    async fn complete_free(&self, _: &str, messages: &[Message], _: Option<&str>) -> Result<(String, Usage), LlmError> {
        self.calls.lock().unwrap().push(messages.to_vec());
        self.replies.lock().unwrap().pop_front().expect("the script is over")
    }
}
