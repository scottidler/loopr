//! Replays a saved Bundle through `run_reviewer`, against the paid API or a
//! script. The live tests of the reviewer share it.

use std::future::Future;
use std::path::Path;
use std::pin::Pin;
use std::process::Command as StdCommand;
use std::sync::{Arc, Mutex};

use serde::Deserialize;
use tempfile::TempDir;

use agents::{CheckOutcome, CheckRunner, ReviewerConfig, ReviewerDeps, parse_verdict, run_reviewer};
use context::InlineContextBuilder;
use domain::{AcceptanceCriteria, Bundle, BundleId, BundleStatus, Plan, RecordedRuns, Role, Verdict, Work, WorkId};
use llm::{LlmClient, LlmError, Message, MessageContent, ScriptedLlm, ToolCall, ToolSchema, Usage};
use store::Store;
use telemetry::digest::cost::cost_micros;
use tools::env::scrubbed;

/// The `advisor` tier, which reviewed the saved runs.
pub const REVIEWER_MODEL: &str = "claude-opus-4-7";

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SavedWork {
    pub id: WorkId,
    pub title: String,
    pub files: Vec<String>,
    pub brief: String,
    pub acceptance_criteria: AcceptanceCriteria,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SavedBundle {
    pub id: BundleId,
    pub branch_name: String,
    pub paths: Vec<String>,
    pub claims: Vec<String>,
    pub loc_changed: u32,
    pub recorded_runs: RecordedRuns,
    #[serde(default)]
    pub dropped_paths: Vec<String>,
    pub checks: Vec<SavedCheck>,
}

#[derive(Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SavedCheck {
    pub command: String,
    pub exit_code: i32,
    pub output: String,
    pub duration_ms: u64,
}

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

/// Author and committer dates are fixed, so that two arms with the same files
/// get the same commit ids.
fn git(repo: &Path, args: &[&str]) -> String {
    let out = scrubbed(StdCommand::new("git"))
        .arg("-C")
        .arg(repo)
        .args(args)
        .env("GIT_AUTHOR_DATE", "2026-12-25T00:00:00Z")
        .env("GIT_COMMITTER_DATE", "2026-12-25T00:00:00Z")
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "git {args:?} failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8_lossy(&out.stdout).trim().to_string()
}

fn commit(repo: &Path, files: &[(&str, &str)], message: &str) -> String {
    for (path, text) in files {
        let path = repo.join(path);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    }
    git(repo, &["add", "-A"]);
    git(repo, &["commit", "-q", "-m", message, "--no-gpg-sign"]);
    git(repo, &["rev-parse", "HEAD"])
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
        replies.map(|(_, usage)| price(usage)).sum()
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
                    price(usage) as f64 / 1e6,
                ),
                Err(error) => println!("--- call {} failed: {error}", i + 1),
            }
        }
    }
}

fn price(usage: &Usage) -> u64 {
    cost_micros(
        REVIEWER_MODEL,
        usage.input_tokens,
        usage.output_tokens,
        usage.cache_creation_input_tokens,
        usage.cache_read_input_tokens,
    )
}

pub async fn review<L: LlmClient + Send + Sync>(submission: Submission<'_>, client: L) -> Reviewed {
    let dir = TempDir::new().unwrap();
    let repo = dir.path().to_path_buf();
    git(&repo, &["init", "-q", "-b", "main"]);
    git(&repo, &["config", "user.email", "test@example.com"]);
    git(&repo, &["config", "user.name", "Test"]);
    // The diff shows abbreviated blob ids, and a test pins them.
    git(&repo, &["config", "core.abbrev", "7"]);
    let base = commit(&repo, submission.base, "base");
    let head = commit(&repo, submission.head, "submission");
    let store = Store::open(&repo).await.unwrap();

    let plan = Plan::new("the saved plan".to_string());
    store.plans().create(plan.clone()).await.unwrap();

    let saved = submission.work;
    let mut work = Work::new(plan.id.clone(), saved.title);
    work.id = saved.id;
    work.files = saved.files;
    work.acceptance_criteria = saved.acceptance_criteria;
    work.brief = submission.with_brief.then_some(saved.brief);
    store.works().create(work.clone()).await.unwrap();

    let saved = submission.bundle;
    let mut bundle = Bundle::new(work.id.clone(), saved.branch_name, saved.claims);
    bundle.id = saved.id;
    bundle.paths = saved.paths;
    bundle.loc_changed = Some(saved.loc_changed);
    bundle.recorded_runs = saved.recorded_runs;
    bundle.dropped_paths = saved.dropped_paths;
    bundle.base_commit = Some(base);
    bundle.head_commit = Some(head);
    bundle.transition(BundleStatus::Triaged, Role::Reactor).unwrap();
    store.bundles().create(bundle.clone()).await.unwrap();
    let bundle = store.bundles().get(&bundle.id).await.unwrap();

    let calls = Arc::new(Mutex::new(Vec::new()));
    let deps = ReviewerDeps {
        llm: Recording {
            inner: client,
            calls: Arc::clone(&calls),
        },
        store,
        context: InlineContextBuilder::new(),
        config: ReviewerConfig {
            check_commands: saved.checks.iter().map(|c| c.command.clone()).collect(),
            model: REVIEWER_MODEL.to_string(),
            ..ReviewerConfig::default()
        },
        target: repo.clone(),
        checkout_path: repo,
        ephemeral_checkout: false,
        check_runner: Arc::new(StoredChecks(saved.checks)),
        last_attempt: false,
        path_deny_patterns: Vec::new(),
    };
    let harness = run_reviewer(&bundle, &work, &deps).await.map_err(|e| e.to_string());
    deps.store.close().await.unwrap();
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
