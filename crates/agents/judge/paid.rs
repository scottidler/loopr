//! A client for a paid test: it keeps what was asked and answered, and stops at
//! a cost cap that all reviews of the test share. It is not in `tests/`, because
//! the check that a test can fail breaks no file there.

use std::sync::{Arc, Mutex};

use llm::{FatalReason, LlmClient, LlmError, Message, MessageContent, ToolCall, ToolSchema, Usage};

use crate::saved::price;

/// More would need a new yes: working rule 6 of `CLAUDE.md`.
const MOST_DOLLARS: f64 = 20.0;
pub const DEFAULT_DOLLARS: f64 = 10.0;

/// Prose and code have about three, so a call is never cheaper in the estimate.
const BYTES_PER_TOKEN: usize = 2;

/// In millionths of a dollar.
pub struct Budget {
    cap: u64,
    longest_reply: u32,
    state: Mutex<State>,
}

#[derive(Default)]
struct State {
    spent: u64,
    /// The most that the running calls can cost.
    reserved: u64,
}

impl Budget {
    /// `dollars` as the caller wrote it, or the default.
    pub fn new(dollars: Option<&str>, longest_reply: u32) -> Result<Self, String> {
        let cap = match dollars {
            None => DEFAULT_DOLLARS,
            Some(text) => text.parse().map_err(|e| format!("the cost cap {text:?}: {e}"))?,
        };
        if !(cap > 0.0 && cap <= MOST_DOLLARS) {
            return Err(format!(
                "the cost cap has to be above $0 and at most ${MOST_DOLLARS}, got {cap}"
            ));
        }
        Ok(Self {
            cap: (cap * 1e6) as u64,
            longest_reply,
            state: Mutex::default(),
        })
    }

    pub fn cap_dollars(&self) -> f64 {
        self.cap as f64 / 1e6
    }

    /// Refuses a call that could go over the cap together with those that run.
    fn reserve(&self, sent_bytes: usize) -> Result<u64, LlmError> {
        let most = price(&Usage {
            cache_creation_input_tokens: (sent_bytes / BYTES_PER_TOKEN) as u64,
            output_tokens: self.longest_reply.into(),
            ..Usage::default()
        });
        let mut state = self.state.lock().unwrap();
        let State { spent, reserved } = *state;
        if spent + reserved + most > self.cap {
            let dollars = |micros: u64| micros as f64 / 1e6;
            return Err(LlmError::Fatal {
                reason: FatalReason::ConfigInvalid(format!(
                    "the cost cap of ${:.2} stops the test: ${:.4} spent, ${:.4} for running calls, and the next \
                     call can cost ${:.4}",
                    self.cap_dollars(),
                    dollars(spent),
                    dollars(reserved),
                    dollars(most)
                )),
            });
        }
        state.reserved += most;
        Ok(most)
    }

    fn settle(&self, reserved: u64, cost: u64) {
        let mut state = self.state.lock().unwrap();
        state.reserved -= reserved;
        state.spent += cost;
    }
}

pub struct Call {
    pub what: &'static str,
    pub request: String,
    pub reply: Result<String, String>,
    pub usage: Usage,
}

pub type Calls = Arc<Mutex<Vec<Call>>>;

pub struct Paid<L> {
    pub inner: L,
    pub budget: Arc<Budget>,
    pub calls: Calls,
}

impl<L> Paid<L> {
    fn keep<T>(
        &self,
        what: &'static str,
        request: String,
        reserved: u64,
        result: &Result<(T, Usage), LlmError>,
        show: impl Fn(&T) -> String,
    ) {
        let (reply, usage) = match result {
            Ok((reply, usage)) => (Ok(show(reply)), usage.clone()),
            Err(e) => (Err(e.to_string()), e.billed_usage().cloned().unwrap_or_default()),
        };
        self.budget.settle(reserved, price(&usage));
        self.calls.lock().unwrap().push(Call {
            what,
            request,
            reply,
            usage,
        });
    }
}

impl<L: LlmClient + Send + Sync> LlmClient for Paid<L> {
    async fn complete_with_tool(
        &self,
        system: &str,
        user: &str,
        tool: ToolSchema,
        model: Option<&str>,
    ) -> Result<(ToolCall, Usage), LlmError> {
        let request = format!("{system}\n{user}\n{}", tool.input_schema);
        let reserved = self.budget.reserve(request.len())?;
        let result = self.inner.complete_with_tool(system, user, tool, model).await;
        self.keep("breaks", request, reserved, &result, |call| {
            serde_json::to_string_pretty(&call.input).unwrap_or_else(|e| e.to_string())
        });
        result
    }

    async fn complete_free(
        &self,
        system: &str,
        messages: &[Message],
        model: Option<&str>,
    ) -> Result<(String, Usage), LlmError> {
        let mut request = system.to_string();
        for content in messages.iter().flat_map(|message| &message.content) {
            if let MessageContent::Text { text } = content {
                request.push('\n');
                request.push_str(text);
            }
        }
        let reserved = self.budget.reserve(request.len())?;
        let result = self.inner.complete_free(system, messages, model).await;
        self.keep("verdict", request, reserved, &result, String::clone);
        result
    }

    fn model(&self) -> &str {
        self.inner.model()
    }
}
