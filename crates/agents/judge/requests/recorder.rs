//! The model client of one try. It keeps each call in a file as soon as it has ended,
//! and remembers what broke off. It can play the Implementer from a script, so that only
//! the Director is a model.

use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use llm::{
    CallContext, FatalReason, LlmClient, LlmError, Message, MessageContent, ToolCall, ToolSchema, Turn, Usage, asks,
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use super::NotRun;
use super::saved::write;
use crate::paid::Paid;

/// One paid call.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Call {
    /// `director` or `implementer`: who pays for it in the records of loopr.
    pub role: String,
    pub request: String,
    /// The text or the tools of the reply, or why there is none.
    pub reply: Result<String, String>,
    pub model: Option<String>,
    pub input_tokens: u64,
    pub output_tokens: u64,
    pub cache_write_tokens: u64,
    pub cache_read_tokens: u64,
    /// In millionths of a dollar.
    pub cost: u64,
}

/// What a call cost, for `try.json`. Its texts are in the files of the calls.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Cost {
    pub role: String,
    pub cost: u64,
}

#[derive(Default)]
struct Seen {
    calls: usize,
    paid: Vec<Cost>,
    /// The paths of each `request_files`, in the order of the calls.
    asked: Vec<Vec<String>>,
    /// Of the last call, so that one that a retry made good is forgotten.
    not_run: Option<NotRun>,
}

pub struct Recorder<L> {
    paid: Paid<L>,
    folder: PathBuf,
    /// What the Implementer does, when it is no model.
    script: Option<Mutex<VecDeque<Turn>>>,
    seen: Mutex<Seen>,
}

/// What a scripted Implementer says when its script is over.
pub const SCRIPT_OVER: &str = "the script of the test is over";

/// What the calls of a try have shown.
pub struct Shown {
    pub paid: Vec<Cost>,
    pub asked: Vec<Vec<String>>,
    pub not_run: Option<NotRun>,
}

impl<L> Recorder<L> {
    pub fn new(paid: Paid<L>, folder: &Path, script: Option<Vec<Turn>>) -> Self {
        Self {
            paid,
            folder: folder.to_path_buf(),
            script: script.map(|turns| Mutex::new(turns.into())),
            seen: Mutex::default(),
        }
    }

    pub fn shown(self) -> Shown {
        let Seen {
            paid, asked, not_run, ..
        } = self.seen.into_inner().unwrap();
        Shown { paid, asked, not_run }
    }

    /// A try that has lost a call for good is lost. A shorter request could fit under the
    /// cap again, and would only cost money.
    fn refuse_after_a_cut(&self) -> Result<(), LlmError> {
        match &self.seen.lock().unwrap().not_run {
            Some(NotRun::Cut(why) | NotRun::Broken(why)) => Err(refusal(why)),
            _ => Ok(()),
        }
    }

    fn keep<T>(&self, result: &Result<(T, Usage), LlmError>) {
        let mut seen = self.seen.lock().unwrap();
        // The budget keeps no call that it refused.
        let Some(kept) = self.paid.calls.lock().unwrap().pop() else {
            seen.not_run = result.as_ref().err().map(|e| NotRun::Cut(e.to_string()));
            return;
        };
        seen.not_run = match result {
            Err(e) if e.billed_usage().is_none() => Some(NotRun::Outage(e.to_string())),
            _ => None,
        };
        seen.calls += 1;
        let role = CallContext::current().role.unwrap_or_default();
        seen.paid.push(Cost {
            role: role.clone(),
            cost: kept.cost,
        });
        let call = Call {
            role,
            request: kept.request,
            reply: kept.reply,
            model: kept.usage.model,
            input_tokens: kept.usage.input_tokens,
            output_tokens: kept.usage.output_tokens,
            cache_write_tokens: kept.usage.cache_creation_input_tokens,
            cache_read_tokens: kept.usage.cache_read_input_tokens,
            cost: kept.cost,
        };
        if let Err(why) = write(&self.folder.join(format!("call-{}.json", seen.calls)), &call) {
            seen.not_run = Some(NotRun::Broken(why));
        }
    }

    fn note_the_requests(&self, turn: &Turn) {
        for part in &turn.content {
            if let MessageContent::ToolUse { name, input, .. } = part
                && name == "request_files"
            {
                let files = input["files"].as_array().into_iter().flatten();
                let paths = files.filter_map(|file| file["path"].as_str().map(str::to_string));
                self.seen.lock().unwrap().asked.push(paths.collect());
            }
        }
    }
}

fn refusal(why: &str) -> LlmError {
    LlmError::Fatal {
        reason: FatalReason::ConfigInvalid(why.to_string()),
    }
}

/// `request_files` for files, each with its reason and what fails without it.
pub fn request_files<'a>(files: impl IntoIterator<Item = (&'a str, &'a str, &'a str)>) -> (&'static str, Value) {
    let files: Vec<Value> = files
        .into_iter()
        .map(|(path, reason, without_it)| json!({ "path": path, "reason": reason, "without_it": without_it }))
        .collect();
    ("request_files", json!({ "files": files }))
}

impl<L: LlmClient + Send + Sync> LlmClient for Recorder<L> {
    async fn complete_with_tool(
        &self,
        _system: &str,
        _user: &str,
        _tool: ToolSchema,
        _model: Option<&str>,
    ) -> Result<(ToolCall, Usage), LlmError> {
        Err(refusal("an attempt makes no such call"))
    }

    async fn complete_free(
        &self,
        system: &str,
        messages: &[Message],
        model: Option<&str>,
    ) -> Result<(String, Usage), LlmError> {
        self.refuse_after_a_cut()?;
        let result = self.paid.complete_free(system, messages, model).await;
        self.keep(&result);
        result
    }

    async fn converse(
        &self,
        system: &str,
        messages: &[Message],
        tools: &[ToolSchema],
        model: Option<&str>,
    ) -> Result<(Turn, Usage), LlmError> {
        if let Some(script) = &self.script {
            let next = script.lock().unwrap().pop_front();
            let turn = next.unwrap_or_else(|| asks([("need_help", json!({ "reason": SCRIPT_OVER }))]));
            self.note_the_requests(&turn);
            return Ok((turn, Usage::default()));
        }
        self.refuse_after_a_cut()?;
        let result = self.paid.converse(system, messages, tools, model).await;
        self.keep(&result);
        if let Ok((turn, _)) = &result {
            self.note_the_requests(turn);
        }
        result
    }

    fn model(&self) -> &str {
        self.paid.model()
    }
}
