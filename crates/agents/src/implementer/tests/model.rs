//! A model that plays a script and keeps what it was sent.

use std::collections::VecDeque;
use std::sync::Mutex;

use llm::{
    CallContext, FatalReason, LlmClient, LlmError, Message, MessageContent, MessageRole, StopReason, ToolCall,
    ToolSchema, Turn, Usage,
};

use crate::conversation::signature;

/// One call of `converse`.
pub(crate) struct Call {
    pub(crate) messages: Vec<Message>,
    pub(crate) tools: Vec<ToolSchema>,
}

/// Every call checks the conversation against the rules of the API, and a call
/// past the script panics.
#[derive(Default)]
pub(crate) struct Model {
    replies: Mutex<VecDeque<Result<(Turn, Usage), LlmError>>>,
    summaries: Mutex<VecDeque<Result<(String, Usage), LlmError>>>,
    calls: Mutex<Vec<Call>>,
    summarized: Mutex<Vec<String>>,
    director: Mutex<VecDeque<Result<(String, Usage), LlmError>>>,
    questions: Mutex<Vec<Question>>,
}

/// One question to the Director.
pub(crate) struct Question {
    /// The text of each message.
    pub(crate) messages: Vec<String>,
    pub(crate) model: Option<String>,
    pub(crate) context: CallContext,
}

pub(crate) fn fatal(message: &str) -> LlmError {
    LlmError::Fatal {
        reason: FatalReason::BadRequest(message.to_string()),
    }
}

/// A reply that the client could not use, although it was paid for.
pub(crate) fn unusable(usage: Usage) -> LlmError {
    LlmError::Fatal {
        reason: FatalReason::SchemaValidation {
            message: "no text block".to_string(),
            usage,
        },
    }
}

/// A reply without a tool.
pub(crate) fn says(text: &str, stop_reason: StopReason) -> Turn {
    Turn {
        content: vec![MessageContent::Text { text: text.to_string() }],
        stop_reason,
    }
}

/// `turn`, cut off at `llm.max-tokens`.
pub(crate) fn cut_off(turn: Turn) -> Turn {
    Turn {
        stop_reason: StopReason::MaxTokens,
        ..turn
    }
}

impl Model {
    pub(crate) fn of(turns: impl IntoIterator<Item = Turn>) -> Self {
        turns.into_iter().fold(Self::default(), Self::then)
    }

    pub(crate) fn then(self, turn: Turn) -> Self {
        // What a reply that was cut off has. It costs $0.30.
        let output_tokens = if turn.stop_reason == StopReason::MaxTokens { 20_000 } else { 0 };
        let usage = Usage {
            output_tokens,
            model: Some("claude-sonnet-4-6".to_string()),
            ..Usage::default()
        };
        self.then_with(turn, usage)
    }

    pub(crate) fn then_with(self, turn: Turn, usage: Usage) -> Self {
        self.replies.lock().unwrap().push_back(Ok((turn, usage)));
        self
    }

    pub(crate) fn fails(self, error: LlmError) -> Self {
        self.replies.lock().unwrap().push_back(Err(error));
        self
    }

    pub(crate) fn summary(self, reply: Result<(&str, Usage), LlmError>) -> Self {
        let reply = reply.map(|(text, usage)| (text.to_string(), usage));
        self.summaries.lock().unwrap().push_back(reply);
        self
    }

    /// What the Director says when it is asked for files.
    pub(crate) fn directs(self, reply: Result<(String, Usage), LlmError>) -> Self {
        self.director.lock().unwrap().push_back(reply);
        self
    }

    pub(crate) fn questions(&self) -> std::sync::MutexGuard<'_, Vec<Question>> {
        self.questions.lock().unwrap()
    }

    pub(crate) fn calls(&self) -> usize {
        self.calls.lock().unwrap().len()
    }

    /// The messages of call `n`, counted from 1.
    pub(crate) fn sent(&self, n: usize) -> Vec<Message> {
        self.calls.lock().unwrap()[n - 1].messages.clone()
    }

    pub(crate) fn offered(&self, n: usize) -> Vec<ToolSchema> {
        self.calls.lock().unwrap()[n - 1].tools.clone()
    }

    /// The results in the last message of call `n`: the text, and whether it is
    /// an error.
    pub(crate) fn results(&self, n: usize) -> Vec<(String, bool)> {
        let last = self.sent(n).pop().unwrap();
        let results = last.content.into_iter().filter_map(|block| match block {
            MessageContent::ToolResult { content, is_error, .. } => Some((content, is_error)),
            _ => None,
        });
        results.collect()
    }

    /// The harness text in the last message of call `n`.
    pub(crate) fn told(&self, n: usize) -> Vec<String> {
        let last = self.sent(n).pop().unwrap();
        let texts = last.content.into_iter().filter_map(|block| match block {
            MessageContent::Text { text } => Some(text),
            _ => None,
        });
        texts.collect()
    }

    /// What the calls for a summary were given.
    pub(crate) fn summarized(&self) -> Vec<String> {
        self.summarized.lock().unwrap().clone()
    }

    fn next(&self) -> Result<(Turn, Usage), LlmError> {
        self.replies.lock().unwrap().pop_front().expect("the script is over")
    }
}

/// What the API refuses.
fn check(messages: &[Message]) {
    let mut waiting: Vec<&str> = Vec::new();
    for (at, message) in messages.iter().enumerate() {
        let from_user = matches!(message.role, MessageRole::User);
        assert_eq!(from_user, at % 2 == 0, "message {at} has the role of the one before");
        assert!(!message.content.is_empty(), "message {at} is empty");
        let results: Vec<&str> = message
            .content
            .iter()
            .map_while(|block| match block {
                MessageContent::ToolResult { tool_use_id, .. } => Some(tool_use_id.as_str()),
                _ => None,
            })
            .collect();
        assert_eq!(results, waiting, "message {at} does not start with the results");
        waiting = message
            .content
            .iter()
            .filter_map(|block| match block {
                MessageContent::ToolUse { id, .. } => Some(id.as_str()),
                _ => None,
            })
            .collect();
    }
    assert!(messages.len() % 2 == 1, "the last message is not the user's");
    signature::check(messages);
}

impl LlmClient for Model {
    async fn complete_with_tool(
        &self,
        _: &str,
        _: &str,
        _: ToolSchema,
        _: Option<&str>,
    ) -> Result<(ToolCall, Usage), LlmError> {
        unreachable!("the implementer is free to choose its tools")
    }

    async fn complete_free(
        &self,
        system: &str,
        messages: &[Message],
        model: Option<&str>,
    ) -> Result<(String, Usage), LlmError> {
        if system.starts_with("You are the Director") {
            let texts = messages.iter().map(|message| match message.content.as_slice() {
                [MessageContent::Text { text }] => text.clone(),
                other => panic!("not one text: {other:?}"),
            });
            self.questions.lock().unwrap().push(Question {
                messages: texts.collect(),
                model: model.map(str::to_string),
                context: CallContext::current(),
            });
            let reply = self.director.lock().unwrap().pop_front();
            return reply.expect("the Director is not asked that often");
        }
        assert!(system.contains("context compactor"), "{system}");
        let [Message { content, .. }] = messages else {
            panic!("not one message: {messages:?}");
        };
        let [MessageContent::Text { text }] = content.as_slice() else {
            panic!("not one text: {content:?}");
        };
        self.summarized.lock().unwrap().push(text.clone());
        self.summaries.lock().unwrap().pop_front().expect("no summary is due")
    }

    async fn converse(
        &self,
        _: &str,
        messages: &[Message],
        tools: &[ToolSchema],
        _: Option<&str>,
    ) -> Result<(Turn, Usage), LlmError> {
        check(messages);
        self.calls.lock().unwrap().push(Call {
            messages: messages.to_vec(),
            tools: tools.to_vec(),
        });
        let (mut turn, usage) = self.next()?;
        signature::sign(&mut turn, messages);
        Ok((turn, usage))
    }
}
