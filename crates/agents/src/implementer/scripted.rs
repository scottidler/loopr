//! Test-only: how a scripted model adds files to its Work. No model is offered
//! [`TOOL`], and a build of the product does not have it.

use context::ContextBuilder;
use domain::{AnsweredBy, FileAnswer, FileRequest, now_millis};
use llm::LlmClient;
use serde::Deserialize;
use serde_json::Value;

use super::rounds::Attempt;
use super::{AttemptStore, ImplementerError};
use crate::conversation::ResultText;
use crate::dispatch::ToolExecutor;

pub(super) const TOOL: &str = "scripted_files";

/// The input: `{ "files": [{ "path", "answer", "answer_text" }] }`.
#[derive(Deserialize)]
struct Input {
    files: Vec<Answered>,
}

#[derive(Deserialize)]
struct Answered {
    path: String,
    answer: FileAnswer,
    answer_text: String,
}

impl<L, T, S, C> Attempt<'_, L, T, S, C>
where
    L: LlmClient,
    T: ToolExecutor,
    S: AttemptStore,
    C: ContextBuilder,
{
    /// As if the Director had answered a request for these files.
    pub(super) async fn scripted_files(&mut self, input: &Value) -> Result<ResultText, ImplementerError> {
        let input: Input = serde_json::from_value(input.clone()).expect("the test scripts a valid input");
        let attempt = self.work.attempt_count;
        let requests = input.files.into_iter().map(|file| FileRequest {
            attempt,
            call: Some(1),
            path: file.path,
            reason: Some("scripted".to_string()),
            without_it: None,
            answer: file.answer,
            answer_text: file.answer_text,
            answered_by: AnsweredBy::Director,
            answered_at: now_millis(),
        });
        let saved = self.save_requests(requests.collect()).await?;
        Ok(ResultText::plain(format!("{saved:?}")))
    }
}
