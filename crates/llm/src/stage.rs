//! The two `stage` lines of one run of a pipeline stage: what went in, and
//! what came out.
//!
//! A [`StageRun`] writes each of them exactly once, on every way out. A run
//! that is dropped without an end (a panic, or a task that was stopped) still
//! writes both, so no caller has to think of its early returns.

use std::any::Any;
use std::fmt::Display;
use std::future::{Future, poll_fn};
use std::panic::{AssertUnwindSafe, catch_unwind, resume_unwind};
use std::pin::pin;
use std::task::Poll;

use serde::Serialize;
use serde_json::{Map, Value, json};

use crate::CallContext;

/// Kind of the lines that a [`StageRun`] writes.
pub const STAGE_KIND: &str = "stage";

/// What a panic carries.
pub type PanicPayload = Box<dyn Any + Send>;

/// One run of a stage. Collect the input, [`start`](Self::start), run the
/// stage, then end it with [`finish`](Self::finish), [`succeed`](Self::succeed)
/// or [`fail`](Self::fail).
pub struct StageRun {
    /// Whose ids the lines carry. An id that only becomes known on the way can
    /// be set up to `start`.
    pub context: CallContext,
    stage: &'static str,
    try_number: Option<u32>,
    input: Map<String, Value>,
    output: Map<String, Value>,
    started: bool,
    ended: bool,
}

impl StageRun {
    pub fn new(context: CallContext, stage: &'static str) -> Self {
        Self {
            context,
            stage,
            try_number: None,
            input: Map::new(),
            output: Map::new(),
            started: false,
            ended: false,
        }
    }

    /// For a stage that is tried again on the same input: the number of the
    /// try, from 1, on both lines.
    pub fn with_try(mut self, number: u32) -> Self {
        self.try_number = Some(number);
        self
    }

    /// Add one part of the input. Only what is there at `start` is written.
    pub fn input(&mut self, name: &str, part: &(impl Serialize + ?Sized)) {
        debug_assert!(!self.started, "the input line of {} is written already", self.stage);
        self.input.insert(name.to_string(), to_value(part));
    }

    /// Add one part of the output. A run that fails later still shows it.
    pub fn output(&mut self, name: &str, part: &(impl Serialize + ?Sized)) {
        self.output.insert(name.to_string(), to_value(part));
    }

    /// Write the input line.
    pub fn start(&mut self) {
        if !self.started {
            self.started = true;
            let input = std::mem::take(&mut self.input);
            self.record("input", json!({ "input": input }));
        }
    }

    pub fn succeed(&mut self) {
        self.end("ok", None);
    }

    pub fn fail(&mut self, error: impl Display) {
        self.end("error", Some(error.to_string()));
    }

    /// End the run with what a caught agent future returned.
    pub fn finish<T: Serialize, E: Display>(&mut self, name: &str, result: &Result<Result<T, E>, PanicPayload>) {
        match result {
            Ok(Ok(output)) => {
                self.output(name, output);
                self.succeed();
            }
            Ok(Err(e)) => self.fail(e),
            Err(panic) => self.end("panic", Some(panic_message(&**panic))),
        }
    }

    /// Unwrap what [`catch_panic`] returned. A panic ends the run with its
    /// message and then goes on.
    pub fn or_panic<T>(&mut self, result: Result<T, PanicPayload>) -> T {
        result.unwrap_or_else(|panic| {
            self.end("panic", Some(panic_message(&*panic)));
            resume_unwind(panic)
        })
    }

    fn end(&mut self, outcome: &str, error: Option<String>) {
        if self.ended {
            return;
        }
        self.start();
        self.ended = true;
        let output = std::mem::take(&mut self.output);
        self.record(
            "output",
            json!({ "outcome": outcome, "output": output, "error": error }),
        );
    }

    fn record(&self, event: &str, mut data: Value) {
        data["stage"] = json!(self.stage);
        data["event"] = json!(event);
        if let Some(number) = self.try_number {
            data["try"] = json!(number);
        }
        self.context.record(STAGE_KIND, data);
    }
}

impl Drop for StageRun {
    fn drop(&mut self) {
        if std::thread::panicking() {
            self.end("panic", Some("the stage panicked".to_string()));
        } else {
            self.end("stopped", Some("the stage was stopped before it ended".to_string()));
        }
    }
}

fn to_value(part: &(impl Serialize + ?Sized)) -> Value {
    serde_json::to_value(part).unwrap_or_else(|e| json!(format!("cannot be written as JSON: {e}")))
}

/// Run `fut` and return a panic inside it as an error.
pub async fn catch_panic<F: Future>(fut: F) -> Result<F::Output, PanicPayload> {
    let mut fut = pin!(fut);
    poll_fn(|cx| match catch_unwind(AssertUnwindSafe(|| fut.as_mut().poll(cx))) {
        Ok(poll) => poll.map(Ok),
        Err(panic) => Poll::Ready(Err(panic)),
    })
    .await
}

/// Best-effort extraction of a panic payload's message.
/// `panic!("literal")` boxes a `&str`; `panic!("{x}")` and most asserts box a
/// `String`; anything else is opaque.
pub fn panic_message(payload: &(dyn Any + Send)) -> String {
    if let Some(s) = payload.downcast_ref::<&str>() {
        (*s).to_string()
    } else if let Some(s) = payload.downcast_ref::<String>() {
        s.clone()
    } else {
        "<non-string panic payload>".to_string()
    }
}

#[cfg(test)]
mod tests;
