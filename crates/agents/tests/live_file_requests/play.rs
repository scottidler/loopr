//! One attempt through `run_implementer`, as the daemon starts it for a phase of a planning
//! doc, and what becomes of it in both halves.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use agents::{
    AttemptFiles, CheckRunner, Deps, DirectorConfig, DispatchError, ImplementerConfig, ImplementerError, PhaseContext,
    ToolExecutor, run_implementer,
};
use context::{InlineContextBuilder, StateSummary};
use domain::{Bundle, FailureCause, FileAnswer, Plan, Work};
use llm::{CallContext, LlmClient, asks};
use serde_json::Value;
use store::Store;
use telemetry::Trace;
use tempfile::TempDir;
use worktree::{Worktree, ensure_loopr_excludes};

use crate::jail::Jail;
use crate::paid::{Budget, Paid};
use crate::repo::{commit, git, init};
use crate::requests::answers::new_files_in;
use crate::requests::cases::Case;
use crate::requests::recorder::{Recorder, SCRIPT_OVER, Shown, request_files};
use crate::requests::target::{self, FILES, NEEDED, works};
use crate::requests::{NotRun, answers, attempts};
use crate::workshop::JailedTools;

/// What the daemon refuses without a word in the config.
const DENIED: [&str; 5] = [".env", ".key", ".pem", "credentials", "secret"];

pub struct Phase<'a> {
    pub doc: &'a str,
    pub work: Work,
    pub others: Vec<Work>,
}

/// An attempt that has ended.
struct Played {
    work: Work,
    result: Result<Bundle, ImplementerError>,
    shown: Shown,
}

impl Played {
    /// Why it says nothing about a model.
    fn not_run(&self) -> Option<NotRun> {
        if let Some(broken @ NotRun::Broken(_)) = &self.shown.not_run {
            return Some(broken.clone());
        }
        let error = self.result.as_ref().err()?;
        match error.cause() {
            // Without a call that broke off, the replies could not be used. That is a result.
            FailureCause::LlmError => self.shown.not_run.clone(),
            FailureCause::GitError | FailureCause::Environment { .. } => Some(NotRun::Broken(error.to_string())),
            _ => None,
        }
    }
}

/// `folder` gets the calls and the trace.
async fn play<L, T>(
    repo: &Path,
    base: &str,
    phase: Phase<'_>,
    client: Recorder<L>,
    tools: T,
    folder: &Path,
) -> Result<Played, String>
where
    L: LlmClient + Send + Sync,
    T: ToolExecutor,
{
    let failed = |what: &str, e: &dyn std::fmt::Display| format!("{what}: {e}");
    let Phase { doc, mut work, others } = phase;
    ensure_loopr_excludes(repo).map_err(|e| failed("the excludes", &e))?;
    let worktrees = repo.join(".loopr/worktrees");
    let worktree = Worktree::create(repo, &worktrees, work.id.clone(), work.attempt_count, base)
        .map_err(|e| failed("the worktree", &e))?;
    let store = Store::open(repo).await.map_err(|e| failed("the store", &e))?;
    let mut plan = Plan::new(doc.to_string());
    plan.id = work.parent_id.clone();
    let saved = async {
        store.plans().create(plan).await?;
        for work in others.iter().chain([&work]) {
            store.works().create(work.clone()).await?;
        }
        Ok::<_, store::StoreError>(())
    };
    saved.await.map_err(|e| failed("the store", &e))?;
    let director = DirectorConfig::default();
    let deps = Deps {
        llm: client,
        tools,
        store: &store,
        context: InlineContextBuilder::new(),
        config: ImplementerConfig::default(),
        tool_schemas: tools::all_schemas(),
        state: StateSummary::default(),
        run_id: None,
        path_deny_patterns: DENIED.map(str::to_string).to_vec(),
        // As `DaemonContext::phase_context` fills it.
        phase: Some(PhaseContext {
            director_model: director.model,
            max_request_chars: director.max_request_chars,
            doc: doc.to_string(),
            numbered: decomposer::numbered_plan(doc),
            sentences: decomposer::doc_sentences(doc),
            others,
        }),
    };
    let context = CallContext {
        plan_id: Some(work.parent_id.to_string()),
        work_id: Some(work.id.to_string()),
        role: Some("implementer".to_string()),
        attempt: Some(work.attempt_count),
        trace: Some(Arc::new(Trace::new(folder.join("trace.jsonl")))),
        ..CallContext::default()
    };
    let mut files = AttemptFiles::begin(context.clone(), &worktree).await;
    // Boxed, because the future is large.
    let running = Box::pin(run_implementer(&mut work, &worktree, &deps, &mut files));
    let result = CallContext::scope(context, running).await;
    Ok(Played {
        work,
        result,
        shown: deps.llm.shown(),
    })
}

fn paid<L>(client: Arc<L>, budget: &Arc<Budget>) -> Paid<Arc<L>> {
    Paid {
        inner: client,
        budget: Arc::clone(budget),
        calls: Arc::default(),
        free_call: "director",
    }
}

/// A folder without a link in its path: the jail shows one path, and git writes the resolved one.
fn scratch() -> (TempDir, PathBuf) {
    let dir = TempDir::new().expect("a temporary folder");
    let path = dir.path().canonicalize().expect("it is there");
    (dir, path)
}

// ---------------------------------------------------------------------------
// The Director's half
// ---------------------------------------------------------------------------

/// Where the files of the targets come from.
pub enum Targets {
    /// The clones in this folder, read only.
    Recorded(PathBuf),
    /// A line of text in each file that is asked for.
    Stub,
}

impl Targets {
    /// The repository of `case` in `repo`, at the commit that its phase starts from. The
    /// commit alone: a clone also has the files as they were built later.
    pub fn check_out(&self, case: &Case, repo: &Path) -> Result<String, String> {
        std::fs::create_dir(repo).map_err(|e| format!("{}: {e}", repo.display()))?;
        init(repo);
        let Self::Recorded(clones) = self else {
            let files: Vec<(&str, &str)> = case.files().map(|file| (file.path, "a line\n")).collect();
            return Ok(commit(repo, &files, "base"));
        };
        let source = clones.join(case.doc.repo);
        if !source.join(".git").exists() {
            return Err(format!("{} is no clone", source.display()));
        }
        let base = git(
            &source,
            &["rev-parse", "--verify", &format!("{}^{{commit}}", case.base)],
        );
        let url = format!("file://{}", source.display());
        git(repo, &["fetch", "-q", "--no-tags", "--depth", "1", &url, &base]);
        git(repo, &["checkout", "-q", "-B", "main", &base]);
        Ok(base)
    }
}

/// The scripted Implementer uses no tool of the worktree.
struct NoTools;

impl ToolExecutor for NoTools {
    async fn execute(&self, tool: &str, _: &Value, _: &Path) -> Result<String, DispatchError> {
        panic!("the script does not use {tool}")
    }
}

/// One try of `case`: the Implementer asks from a script, and `client` is the Director.
pub async fn ask<L>(case: &Case, targets: &Targets, client: Arc<L>, budget: &Arc<Budget>, folder: &Path) -> answers::Try
where
    L: LlmClient + Send + Sync,
{
    let (_dir, scratch) = scratch();
    let repo = scratch.join("target");
    let call = |files: &&[crate::requests::cases::Asked]| {
        asks([request_files(files.iter().map(|f| (f.path, f.reason, f.without_it)))])
    };
    let script = case.calls.iter().map(call).collect();
    let recorder = Recorder::new(paid(client, budget), folder, Some(script));
    let (work, others) = case.works();
    let doc = case.doc.text;
    let mut files = Vec::new();
    let played = match targets.check_out(case, &repo) {
        Ok(base) => {
            let tree = git(&repo, &["ls-tree", "-r", "-z", "--name-only", &base]);
            files.extend(tree.split_terminator('\0').map(str::to_string));
            play(&repo, &base, Phase { doc, work, others }, recorder, NoTools, folder).await
        }
        Err(why) => Err(why),
    };
    let broken = |why: String| answers::Try {
        answers: Vec::new(),
        new_files: BTreeMap::new(),
        ended: why.clone(),
        not_run: Some(NotRun::Broken(why)),
        costs: Vec::new(),
    };
    let played = match played {
        Ok(played) => played,
        Err(why) => return broken(why),
    };
    let ended = match &played.result {
        Ok(_) => "it proposed a Bundle".to_string(),
        Err(e) if e.to_string().contains(SCRIPT_OVER) => SCRIPT_OVER.to_string(),
        Err(e) => e.to_string(),
    };
    let (_, others) = case.works();
    let refused = played.work.file_requests.iter();
    let refused = refused.filter(|entry| entry.answer == FileAnswer::Refuse);
    let named = refused.map(|entry| {
        let new_files = new_files_in(&entry.answer_text, &files, &others);
        (entry.path.clone(), new_files)
    });
    answers::Try {
        new_files: named.filter(|(_, new_files)| !new_files.is_empty()).collect(),
        not_run: played.not_run(),
        ended,
        answers: played.work.file_requests,
        costs: played.shown.paid,
    }
}

// ---------------------------------------------------------------------------
// The Implementer's half
// ---------------------------------------------------------------------------

/// The little program with its first commit in `repo`.
pub fn small_target(repo: &Path) -> String {
    std::fs::create_dir(repo).expect("a folder for the target");
    init(repo);
    commit(repo, FILES, "The till")
}

/// Runs the hidden check in the jail, on a checkout of `head` that nobody has worked in.
pub async fn hidden_check(
    phase: target::Phase,
    repo: &Path,
    head: &str,
    scratch: &Path,
) -> Result<(i32, String), String> {
    let (checkout, output) = (scratch.join("checked"), scratch.join("checked-output"));
    for folder in [&checkout, &output] {
        std::fs::create_dir(folder).map_err(|e| format!("{}: {e}", folder.display()))?;
    }
    init(&checkout);
    let from = repo.to_string_lossy();
    git(&checkout, &["fetch", "-q", "--no-tags", &from, head]);
    git(&checkout, &["checkout", "-q", "-B", "main", head]);
    std::fs::write(checkout.join("hidden_check.py"), phase.hidden_check()).map_err(|e| e.to_string())?;
    let jail = Jail::new(None, &checkout, 1, &output);
    let mut outcomes = jail.run(&checkout, &["python3 hidden_check.py".to_string()]).await;
    let outcome = outcomes.pop().ok_or("the hidden check did not run")?;
    match outcome.environment_error {
        // A program that waits for ever does not meet the criterion.
        Some(why) if why.contains("timed out") => Ok((-1, format!("{why}\n{}", outcome.combined_output))),
        Some(why) => Err(format!("the hidden check: {why}")),
        None => Ok((outcome.exit_code, outcome.combined_output)),
    }
}

/// One attempt at the phase that takes refunds. `client` is both models.
pub async fn attempt<L>(needs: target::Phase, client: Arc<L>, budget: &Arc<Budget>, folder: &Path) -> attempts::Try
where
    L: LlmClient + Send + Sync,
{
    let (_dir, scratch) = scratch();
    let (repo, output) = (scratch.join("target"), scratch.join("output"));
    let base = small_target(&repo);
    std::fs::create_dir(&output).expect("a folder for long output");
    let recorder = Recorder::new(paid(client, budget), folder, None);
    let played = match works(&repo, needs).await {
        Ok((work, others)) => {
            let doc = &needs.doc();
            let phase = Phase { doc, work, others };
            // The jail shows the repository and nothing else of this machine.
            let tools = JailedTools::new(Jail::new(Some(repo.clone()), &repo, 1, &output), &output);
            play(&repo, &base, phase, recorder, tools, folder).await
        }
        Err(why) => Err(format!("the split of the small doc: {why}")),
    };
    let mut tried = attempts::Try {
        asked: Vec::new(),
        answers: Vec::new(),
        bundle: None,
        ended: None,
        not_run: None,
        costs: Vec::new(),
    };
    let played = match played {
        Ok(played) => played,
        Err(why) => {
            tried.not_run = Some(NotRun::Broken(why));
            return tried;
        }
    };
    tried.not_run = played.not_run();
    tried.answers = played.work.file_requests;
    (tried.asked, tried.costs) = (played.shown.asked, played.shown.paid);
    match played.result {
        Err(e) => tried.ended = Some(e.to_string()),
        Ok(bundle) => {
            let head = bundle.head_commit.clone().unwrap_or_else(|| base.clone());
            match hidden_check(needs, &repo, &head, &scratch).await {
                Err(why) => tried.not_run = Some(NotRun::Broken(why)),
                Ok((exit_code, output)) => {
                    let parser_at = |commit: &str| git(&repo, &["rev-parse", &format!("{commit}:{NEEDED}")]);
                    let is_there = !git(&repo, &["ls-tree", &head, NEEDED]).is_empty();
                    tried.bundle = Some(attempts::Proposed {
                        paths: bundle.paths,
                        changes_the_parser: !is_there || parser_at(&head) != parser_at(&base),
                        exit_code,
                        output,
                        diff: git(&repo, &["diff", &base, &head]),
                    });
                }
            }
        }
    }
    tried
}
