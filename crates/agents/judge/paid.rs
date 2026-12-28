//! A client for a paid test: it keeps what was asked and answered, and stops at
//! a cost cap that all calls of the test share. It is not in `tests/`, because
//! the check that a test can fail breaks no file there.

use std::path::Path;
use std::sync::{Arc, Mutex};

use llm::{
    FatalReason, LlmClient, LlmError, Message, MessageContent, RetryableReason, ToolCall, ToolSchema, Turn, Usage,
};
use tokio::sync::Notify;

use crate::price::price;

use self::ledger::{Kept, Ledger};

#[path = "ledger.rs"]
pub mod ledger;

/// What one paid test may use.
pub struct Limits {
    /// The cost cap when the caller names none.
    pub dollars: f64,
    /// More than $20 would need a new yes: working rule 6 of `CLAUDE.md`.
    pub most_dollars: f64,
    pub most_calls: usize,
    /// `LlmConfig::max_tokens` of the client.
    pub longest_reply: u32,
}

/// Prose and code have about three, so a call is never cheaper in the estimate.
const BYTES_PER_TOKEN: usize = 2;

/// In millionths of a dollar.
pub struct Budget {
    cap: u64,
    /// The caller has named the cap.
    is_named: bool,
    limits: Limits,
    state: Mutex<State>,
    /// `None` when the cap is for this process alone.
    ledger: Option<Ledger>,
    /// A call has ended, so there can be room for another.
    settled: Notify,
}

#[derive(Default)]
struct State {
    calls: usize,
    spent: u64,
    /// The most that the running calls can cost.
    reserved: u64,
    /// A call did not fit any more.
    refused: bool,
}

fn micros(dollars: f64) -> u64 {
    (dollars * 1e6) as u64
}

impl Budget {
    /// `dollars` as the caller wrote it, or the default.
    pub fn new(dollars: Option<&str>, limits: Limits) -> Result<Self, String> {
        let most = limits.most_dollars;
        let cap = match dollars {
            None => limits.dollars,
            Some(text) => text.parse().map_err(|e| format!("the cost cap {text:?}: {e}"))?,
        };
        if !(cap > 0.0 && cap <= most) {
            return Err(format!(
                "the cost cap has to be above $0 and at most ${most}, got {cap}"
            ));
        }
        Ok(Self {
            cap: micros(cap),
            is_named: dollars.is_some(),
            limits,
            state: Mutex::default(),
            ledger: None,
            settled: Notify::new(),
        })
    }

    /// The cap is for every process with the same `file`, and stays as it was when nobody
    /// names another one. What a killed process had on the way counts at its highest
    /// price, because nobody knows what became of it.
    #[allow(dead_code)] // not every test that includes this file has a ledger
    pub fn kept_in(mut self, file: &Path) -> Result<Self, String> {
        let failed = |e: std::io::Error| format!("the ledger {}: {e}", file.display());
        let (ledger, Kept { spent, cap }) = Ledger::open(file).map_err(failed)?;
        match cap {
            Some(cap) if !self.is_named => self.cap = cap.min(micros(self.limits.most_dollars)),
            Some(cap) if cap == self.cap => {}
            _ => ledger.set_cap(self.cap).map_err(failed)?,
        }
        self.ledger = Some(ledger);
        self.state.lock().unwrap().spent = spent;
        Ok(self)
    }

    /// The cap has refused a call, so whatever asked for it did not get to its end.
    #[allow(dead_code)]
    pub fn has_refused(&self) -> bool {
        self.state.lock().unwrap().refused
    }

    #[allow(dead_code)]
    pub fn spent_dollars(&self) -> f64 {
        self.state.lock().unwrap().spent as f64 / 1e6
    }

    pub fn cap_dollars(&self) -> f64 {
        self.cap as f64 / 1e6
    }

    /// The most that this call can cost, held until the call has ended. A call
    /// that could go over the cap is refused. One that could do so only together
    /// with those that run waits for them.
    async fn reserve(&self, model: &str, sent_bytes: usize) -> Result<Reserved<'_>, LlmError> {
        let refuse = |why: String| {
            Err(LlmError::Fatal {
                reason: FatalReason::ConfigInvalid(why),
            })
        };
        let most = price(
            model,
            &Usage {
                cache_creation_input_tokens: (sent_bytes / BYTES_PER_TOKEN) as u64,
                output_tokens: self.limits.longest_reply.into(),
                ..Usage::default()
            },
        );
        if most == 0 {
            return refuse(format!(
                "the price of {model:?} is not known, so the cost cap cannot hold"
            ));
        }
        loop {
            let settled = self.settled.notified();
            tokio::pin!(settled);
            // Before the look at the state, or a call that ends in between is missed.
            settled.as_mut().enable();
            {
                let mut state = self.state.lock().unwrap();
                if state.calls >= self.limits.most_calls {
                    return refuse(format!("the limit of {} calls stops the test", self.limits.most_calls));
                }
                if state.spent + most > self.cap {
                    state.refused = true;
                    let dollars = |micros: u64| micros as f64 / 1e6;
                    return refuse(format!(
                        "the cost cap of ${:.2} stops the test: ${:.4} spent, and the next call can cost ${:.4}",
                        self.cap_dollars(),
                        dollars(state.spent),
                        dollars(most)
                    ));
                }
                if state.spent + state.reserved + most <= self.cap {
                    let number = state.calls;
                    if let Some(ledger) = &self.ledger
                        && let Err(e) = ledger.reserve(number, most)
                    {
                        return refuse(format!(
                            "the ledger cannot be written, so the cost cap cannot hold: {e}"
                        ));
                    }
                    state.calls += 1;
                    state.reserved += most;
                    return Ok(Reserved {
                        budget: self,
                        number,
                        most,
                        cost: most,
                    });
                }
            }
            settled.await;
        }
    }
}

/// Given back when it is dropped, so a call that is broken off holds nothing.
struct Reserved<'a> {
    budget: &'a Budget,
    number: usize,
    most: u64,
    /// The same as `most` until the result says something else. The API goes on with a
    /// call that is dropped here, and bills it.
    cost: u64,
}

impl Drop for Reserved<'_> {
    fn drop(&mut self) {
        let mut state = self.budget.state.lock().unwrap();
        state.reserved -= self.most;
        // A result that is not in the ledger counts there at its highest price.
        let ledger = self.budget.ledger.as_ref();
        let is_kept = ledger.is_none_or(|ledger| ledger.settle(self.number, self.cost).is_ok());
        state.spent += if is_kept { self.cost } else { self.most };
        drop(state);
        self.budget.settled.notify_waiters();
    }
}

pub struct Call {
    pub what: &'static str,
    pub request: String,
    pub reply: Result<String, String>,
    pub usage: Usage,
    /// In millionths of a dollar.
    pub cost: u64,
}

impl Call {
    /// Everything but the request, for the log of the test.
    pub fn in_full(&self, number: usize) -> String {
        let usage = &self.usage;
        let mut out = format!(
            "\n--- reply {number} ({}, model {}, {} input, {} cache write, {} cache read, {} output tokens, ${:.4})\n",
            self.what,
            usage.model.as_deref().unwrap_or("unknown"),
            usage.input_tokens,
            usage.cache_creation_input_tokens,
            usage.cache_read_input_tokens,
            usage.output_tokens,
            self.cost as f64 / 1e6,
        );
        match &self.reply {
            Ok(reply) => out.push_str(reply),
            Err(error) => out.push_str(&format!("no usable reply: {error}")),
        }
        out
    }
}

pub type Calls = Arc<Mutex<Vec<Call>>>;

pub struct Paid<L> {
    pub inner: L,
    pub budget: Arc<Budget>,
    pub calls: Calls,
    /// What a call without tools is, for the log.
    pub free_call: &'static str,
}

impl<L: LlmClient> Paid<L> {
    fn keep<T>(
        &self,
        what: &'static str,
        request: String,
        mut reserved: Reserved<'_>,
        model: &str,
        result: &Result<(T, Usage), LlmError>,
        show: impl Fn(&T) -> String,
    ) {
        let (reply, usage) = match result {
            Ok((reply, usage)) => (Ok(show(reply)), usage.clone()),
            Err(e) => {
                let said = match e {
                    LlmError::Truncated { text, .. } => format!("{e}\n{text}"),
                    e => e.to_string(),
                };
                (Err(said), e.billed_usage().cloned().unwrap_or_default())
            }
        };
        reserved.cost = match result {
            Err(e) if e.billed_usage().is_none() => {
                if was_refused(e) {
                    0
                } else {
                    reserved.most
                }
            }
            _ => price(model, &usage),
        };
        self.calls.lock().unwrap().push(Call {
            what,
            request,
            reply,
            usage,
            cost: reserved.cost,
        });
    }

    fn priced<'a>(&'a self, model: Option<&'a str>) -> &'a str {
        model.unwrap_or(self.inner.model())
    }
}

/// Whether the API has done no work for a call that failed: it was refused with 429 or 529,
/// for its key or for its form, or it was not sent. After anything else nobody knows.
fn was_refused(error: &LlmError) -> bool {
    match error {
        LlmError::Retryable { reason } => {
            matches!(
                reason,
                RetryableReason::RateLimited { .. } | RetryableReason::Overloaded
            )
        }
        LlmError::Fatal { reason } => !matches!(reason, FatalReason::SchemaValidation { .. }),
        LlmError::Truncated { .. } => false,
    }
}

/// The texts, the requests for tools and their results, one after the other.
fn in_words(content: &[MessageContent]) -> String {
    let parts = content.iter().map(|part| match part {
        MessageContent::Text { text } => text.clone(),
        MessageContent::ToolUse { name, input, .. } => format!("[{name}] {input}"),
        MessageContent::ToolResult { content, .. } => content.clone(),
        MessageContent::Other(block) => block.to_string(),
    });
    parts.collect::<Vec<_>>().join("\n")
}

fn request_of(system: &str, messages: &[Message]) -> String {
    let messages = messages.iter().map(|message| in_words(&message.content));
    [system.to_string()]
        .into_iter()
        .chain(messages)
        .collect::<Vec<_>>()
        .join("\n")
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
        let priced = self.priced(model);
        let reserved = self.budget.reserve(priced, request.len()).await?;
        let result = self.inner.complete_with_tool(system, user, tool, model).await;
        self.keep("breaks", request, reserved, priced, &result, |call| {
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
        let request = request_of(system, messages);
        let priced = self.priced(model);
        let reserved = self.budget.reserve(priced, request.len()).await?;
        let result = self.inner.complete_free(system, messages, model).await;
        self.keep(self.free_call, request, reserved, priced, &result, String::clone);
        result
    }

    async fn converse(
        &self,
        system: &str,
        messages: &[Message],
        tools: &[ToolSchema],
        model: Option<&str>,
    ) -> Result<(Turn, Usage), LlmError> {
        let request = request_of(system, messages);
        let schemas: usize = tools
            .iter()
            .map(|tool| tool.description.len() + tool.input_schema.to_string().len())
            .sum();
        let priced = self.priced(model);
        let reserved = self.budget.reserve(priced, request.len() + schemas).await?;
        let result = self.inner.converse(system, messages, tools, model).await;
        self.keep("round", request, reserved, priced, &result, |turn| {
            format!("{}\n[stop: {:?}]", in_words(&turn.content), turn.stop_reason)
        });
        result
    }

    fn model(&self) -> &str {
        self.inner.model()
    }
}
