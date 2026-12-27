//! Replays a saved Bundle through `run_reviewer`, against the paid API or a
//! script. The live tests of the reviewer share it.

use std::future::Future;
use std::path::Path;
use std::pin::Pin;
use std::sync::{Arc, Mutex};

use tempfile::TempDir;

use agents::{CheckOutcome, CheckRunner, parse_verdict};
use domain::{Plan, Verdict};
use llm::{LlmClient, LlmError, Message, MessageContent, ScriptedLlm, ToolCall, ToolSchema, Usage};

use crate::price::price;
use crate::repo::{commit, init};
use crate::saved::{self, REVIEWER_MODEL, SavedBundle, SavedCheck, SavedWork};

/// Hands back the recorded outcomes of the configured checks.
struct StoredChecks(Vec<SavedCheck>);

impl CheckRunner for StoredChecks {
    fn run<'a>(
        &'a self,
        _checkout_path: &'a Path,
        commands: &'a [String],
    ) -> Pin<Box<dyn Future<Output = Vec<CheckOutcome>> + Send + 'a>> {
        let saved = commands.iter().map(|command| {
            let check = self.0.iter().find(|c| c.command == *command);
            check.expect("only the saved checks have an outcome")
        });
        let outcomes = saved.map(|check| CheckOutcome {
            command: check.command.clone(),
            exit_code: check.exit_code,
            combined_output: check.output.clone(),
            persisted_output_path: None,
            duration_ms: check.duration_ms,
            environment_error: None,
            overruled: None,
        });
        let outcomes = outcomes.collect();
        Box::pin(async move { outcomes })
    }
}

pub struct Call {
    system: String,
    first_user: String,
    reply: Result<(String, Usage), String>,
}

/// Keeps each prompt and each raw reply. The verdict that `run_reviewer`
/// returns is not always the one the model wrote. A replay is about the verdict,
/// so the request for breaks gets an empty list and is not paid for.
struct Recording<L> {
    inner: L,
    calls: Arc<Mutex<Vec<Call>>>,
}

impl<L: LlmClient + Send + Sync> LlmClient for Recording<L> {
    async fn complete_with_tool(
        &self,
        _system: &str,
        _user: &str,
        tool: ToolSchema,
        _model: Option<&str>,
    ) -> Result<(ToolCall, Usage), LlmError> {
        Ok((
            ToolCall {
                tool_name: tool.name,
                input: serde_json::json!({ "breaks": [] }),
            },
            Usage::default(),
        ))
    }

    async fn complete_free(
        &self,
        system: &str,
        messages: &[Message],
        model: Option<&str>,
    ) -> Result<(String, Usage), LlmError> {
        let result = self.inner.complete_free(system, messages, model).await;
        let first_user = match messages.first().and_then(|m| m.content.first()) {
            Some(MessageContent::Text { text }) => text.clone(),
            _ => String::new(),
        };
        self.calls.lock().unwrap().push(Call {
            system: system.to_string(),
            first_user,
            reply: result.as_ref().map(Clone::clone).map_err(ToString::to_string),
        });
        result
    }

    fn model(&self) -> &str {
        self.inner.model()
    }
}

/// One Bundle to review. Files are pairs of path and text.
pub struct Submission<'a> {
    pub base: &'a [(&'a str, &'a str)],
    pub head: &'a [(&'a str, &'a str)],
    pub work: SavedWork,
    pub with_brief: bool,
    pub bundle: SavedBundle,
}

pub struct Reviewed {
    pub calls: Vec<Call>,
    /// What `run_reviewer` returned, after its evidence gate.
    pub harness: Result<Verdict, String>,
}

impl Reviewed {
    /// The verdict the model settled on: its last reply that is a verdict. An
    /// accept that the harness converted for want of evidence stays an accept. A
    /// review that ended in an error has no verdict, whatever was said before it.
    pub fn model_verdict(&self) -> Result<Verdict, String> {
        self.harness.as_ref().map_err(Clone::clone)?;
        self.calls
            .iter()
            .rev()
            .filter_map(|call| call.reply.as_ref().ok())
            .find_map(|(raw, _)| parse_verdict(raw).ok())
            .ok_or_else(|| "no reply is a verdict".to_string())
    }

    /// False when the harness turned an accept into something else.
    pub fn accept_stands(&self) -> bool {
        matches!(self.harness, Ok(Verdict::Accept { .. }))
    }

    pub fn system(&self) -> &str {
        &self.calls[0].system
    }

    pub fn user(&self) -> &str {
        &self.calls[0].first_user
    }

    /// At list price, in millionths of a dollar.
    pub fn cost_micros(&self) -> u64 {
        let replies = self.calls.iter().filter_map(|call| call.reply.as_ref().ok());
        replies.map(|(_, usage)| price(REVIEWER_MODEL, usage)).sum()
    }

    pub fn print_replies(&self) {
        for (i, call) in self.calls.iter().enumerate() {
            match &call.reply {
                Ok((raw, usage)) => println!(
                    "--- reply {} (model {}, {} input, {} cache write, {} cache read, {} output tokens, ${:.4})\n{raw}",
                    i + 1,
                    usage.model.as_deref().unwrap_or("unknown"),
                    usage.input_tokens,
                    usage.cache_creation_input_tokens,
                    usage.cache_read_input_tokens,
                    usage.output_tokens,
                    price(REVIEWER_MODEL, usage) as f64 / 1e6,
                ),
                Err(error) => println!("--- call {} failed: {error}", i + 1),
            }
        }
    }
}

pub async fn review<L: LlmClient + Send + Sync>(submission: Submission<'_>, client: L) -> Reviewed {
    let dir = TempDir::new().unwrap();
    let repo = dir.path().to_path_buf();
    init(&repo);
    let base = commit(&repo, submission.base, "base");
    let head = commit(&repo, submission.head, "submission");

    let plan = Plan::new("the saved plan".to_string());
    let mut work = submission.work.into_work(&plan.id);
    if !submission.with_brief {
        work.brief = None;
    }
    let checks = submission.bundle.checks.clone();
    let calls = Arc::new(Mutex::new(Vec::new()));
    let llm = Recording {
        inner: client,
        calls: Arc::clone(&calls),
    };
    let submission = saved::Submission {
        checkout: repo,
        base,
        head,
        plan,
        work,
        others: Vec::new(),
        bundle: submission.bundle,
        check_commands: checks.iter().map(|c| c.command.clone()).collect(),
        check_runner: Arc::new(StoredChecks(checks)),
    };
    let (harness, _) = saved::run(submission, llm).await;
    let calls = std::mem::take(&mut *calls.lock().unwrap());
    Reviewed { calls, harness }
}

pub fn scripted(replies: &[&str]) -> ScriptedLlm {
    let llm = ScriptedLlm::new();
    for reply in replies {
        llm.queue_free(Ok(reply.to_string()));
    }
    llm
}
