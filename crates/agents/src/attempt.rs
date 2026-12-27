//! What one attempt of the implementer does to files: the `tool`, `turn` and
//! `attempt` lines of the trace, and the commit that keeps the edits of an
//! attempt that ends without a Bundle.

mod keep;
pub(crate) mod log;

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::time::Duration;

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tracing::{instrument, warn};

use context::ContextBuilder;
use domain::{Bundle, ChangedFiles, FileRequest, Work};
use llm::{CallContext, LlmClient, PanicPayload, panic_message};
use worktree::Worktree;

use crate::action::AgentAction;
use crate::changes::counted;
use crate::changes::patch::Patch;
use crate::changes::{FileLists, Snapshot};
use crate::conversation::Shown;
use crate::dispatch::{ActionResult, DispatchError, ToolExecutor};
use crate::implementer::{AttemptStore, Deps, ImplementerError, commit_context};

const TOOL_KIND: &str = "tool";
const TURN_KIND: &str = "turn";
const ATTEMPT_KIND: &str = "attempt";

/// The files that one attempt reads and changes. Its lines go to the trace of
/// the context it was created with, so it also works outside of the agent's
/// scope, after a panic.
pub struct AttemptFiles {
    context: CallContext,
    worktree: PathBuf,
    /// `worktree` with its symlinks resolved.
    root: PathBuf,
    base: String,
    start: Result<Snapshot, String>,
    /// The end of the last turn. A snapshot that fails does not replace one
    /// that worked, so the next turn lists what both changed.
    last: Result<Snapshot, String>,
    /// `Some` while a turn is open.
    turn: Option<Touched>,
    /// How much of each result of the open turn the model gets. `None` when it
    /// gets none, because the attempt ends first.
    shown: Option<Vec<Shown>>,
    attempt: Touched,
}

/// Paths that the agent's own tools opened or found.
#[derive(Debug, Default, Clone, Serialize)]
struct Touched {
    read: BTreeSet<String>,
    matched: BTreeSet<String>,
    /// A `grep` output or a `find` result was cut, so `matched` lacks paths.
    matched_partial: bool,
}

/// The files of one turn or attempt. The lists are missing when a snapshot
/// failed, and `error` says why.
#[derive(Serialize)]
struct Files<'a> {
    #[serde(flatten)]
    touched: &'a Touched,
    #[serde(flatten)]
    lists: Option<&'a FileLists>,
    error: Option<&'a str>,
}

/// The fields of the results of `grep`, `glob` and `find` that name files. Results
/// cross the `ToolExecutor` seam as JSON text.
#[derive(Default, Deserialize)]
#[serde(default)]
struct Found {
    /// `grep`: `<path>:<line>:<text>`, or `<line>:<text>` for a single file.
    matches: Vec<String>,
    truncated: bool,
    /// `glob` and `find`.
    paths: Vec<String>,
}

impl AttemptFiles {
    /// Call it when the worktree is ready for the agent, after a carry: what
    /// differs from the base by now does not count as the agent's.
    pub async fn begin(context: CallContext, worktree: &Worktree) -> Self {
        let start = snapshot(worktree.path().to_path_buf(), worktree.sha()).await;
        Self {
            context,
            worktree: worktree.path().to_path_buf(),
            root: worktree
                .path()
                .canonicalize()
                .unwrap_or_else(|_| worktree.path().to_path_buf()),
            base: worktree.sha().to_string(),
            last: start.clone(),
            start,
            turn: None,
            shown: None,
            attempt: Touched::default(),
        }
    }

    pub(crate) fn begin_turn(&mut self) {
        self.turn = Some(Touched::default());
        self.shown = None;
    }

    /// The results of the open turn go to the model, in the order of its tools.
    pub(crate) fn showed(&mut self, shown: Vec<Shown>) {
        self.shown = Some(shown);
    }

    /// Write the line of the open turn, if there is one. It carries the turn
    /// number of the context, so call it before that changes.
    pub(crate) async fn end_turn(&mut self) {
        let Some(touched) = self.turn.take() else {
            return;
        };
        let now = snapshot(self.worktree.clone(), &self.base).await;
        let lists = lists(&self.last, &now);
        let mut data = files(&touched, &lists);
        data["shown"] = json!(self.shown.take());
        self.context.record(TURN_KIND, data);
        if now.is_ok() || self.last.is_err() {
            self.last = now;
        }
    }

    /// What the attempt did to the Work's files, up to now.
    pub(crate) async fn changed_files(&self, scope_files: &[String]) -> ChangedFiles {
        let now = snapshot(self.worktree.clone(), &self.base).await;
        self.changed_files_at(&now, scope_files).await
    }

    async fn changed_files_at(&self, now: &Result<Snapshot, String>, scope_files: &[String]) -> ChangedFiles {
        match (&self.start, now) {
            (Ok(start), Ok(now)) => counted::changed_files(&self.worktree, &self.base, scope_files, start, now).await,
            (Err(e), _) | (_, Err(e)) => {
                warn!(error = %e, "it is not known what the attempt changed");
                ChangedFiles::Unknown
            }
        }
    }

    /// Record one action that was dispatched.
    pub(crate) fn ran(&mut self, action: &AgentAction, result: &Result<ActionResult, DispatchError>, took: Duration) {
        let (kind, output) = describe(result);
        self.tool_line(json!(action), kind, output, took);
        if let (AgentAction::RunTool { tool, input }, Ok(ActionResult::ToolOutput(output))) = (action, result) {
            self.touch(tool, input, output);
        }
    }

    /// Record a request that was not dispatched, and why.
    pub(crate) fn refused(&self, action: &AgentAction, why: &str) {
        self.tool_line(json!(action), "error", json!(why), Duration::ZERO);
    }

    /// Record a request for files, with the entries that were saved. `ended` is why the
    /// attempt ends with it: a question for the operator, or a call that failed.
    pub(crate) fn asked_for_files(
        &self,
        action: &AgentAction,
        saved: &[FileRequest],
        ended: Option<&ImplementerError>,
        took: Duration,
    ) {
        let (result, output) = match ended {
            Some(error) if saved.is_empty() => ("error", json!(error.to_string())),
            _ => ("files_answered", json!({ "requests": saved })),
        };
        self.tool_line(json!(action), result, output, took);
    }

    /// Record the Bundle that loopr proposes when the model did not end the
    /// attempt. No action of the agent stands behind it.
    pub(crate) fn force_proposed(&self, result: &Result<Bundle, ImplementerError>, took: Duration) {
        let (kind, output) = match result {
            Ok(bundle) => ("bundle_created", json!({ "bundle": bundle })),
            Err(e) => ("error", json!(e.to_string())),
        };
        self.tool_line(json!({ "type": "force_propose" }), kind, output, took);
    }

    fn tool_line(&self, action: Value, result: &str, output: Value, took: Duration) {
        self.context.record(
            TOOL_KIND,
            json!({
                "action": action,
                "result": result,
                "output": output,
                "duration_ms": took.as_millis() as u64,
            }),
        );
    }

    fn touch(&mut self, tool: &str, input: &Value, output: &str) {
        let mut touched = Touched::default();
        match tool {
            "read" => {
                if let Some(path) = input.get("path").and_then(Value::as_str) {
                    touched.read.insert(name_of(&self.worktree, &self.root, path));
                }
            }
            "grep" | "glob" | "find" => {
                let found: Found = serde_json::from_str(output).unwrap_or_default();
                touched.matched_partial = found.truncated;
                let searched = input.get("path").and_then(Value::as_str).map(|p| self.worktree.join(p));
                touched.matched = match searched {
                    // `grep` does not name the file when it searches just one.
                    Some(file) if file.is_file() && !found.matches.is_empty() => {
                        BTreeSet::from([name_of(&self.worktree, &self.root, &file.to_string_lossy())])
                    }
                    _ => found
                        .matches
                        .iter()
                        .filter_map(|line| grep_path(line))
                        .map(|path| self.relative(path))
                        .chain(found.paths)
                        .collect(),
                };
            }
            _ => return,
        }
        self.attempt.add(&touched);
        if let Some(turn) = &mut self.turn {
            turn.add(&touched);
        }
    }

    fn relative(&self, path: &str) -> String {
        let path = Path::new(path);
        let inside = path
            .strip_prefix(&self.worktree)
            .or_else(|_| path.strip_prefix(&self.root));
        inside.unwrap_or(path).to_string_lossy().into_owned()
    }
}

impl Touched {
    fn add(&mut self, other: &Self) {
        self.read.extend(other.read.iter().cloned());
        self.matched.extend(other.matched.iter().cloned());
        self.matched_partial |= other.matched_partial;
    }
}

/// The name in the trace of the file that the tools open for `path`: relative to
/// the worktree, or absolute outside of it. Symlinks and `..` are followed on
/// disk, as the tools do. A path that does not exist keeps its spelling. `root`
/// is `worktree` with its symlinks resolved.
fn name_of(worktree: &Path, root: &Path, path: &str) -> String {
    let asked = worktree.join(path);
    let file = asked.canonicalize().unwrap_or(asked);
    let inside = file
        .strip_prefix(root)
        .or_else(|_| file.strip_prefix(worktree))
        .unwrap_or(&file);
    inside.components().collect::<PathBuf>().to_string_lossy().into_owned()
}

/// The path of a line of `grep -rn`: before the first `:<number>:`, or in the
/// notice about a binary file.
fn grep_path(line: &str) -> Option<&str> {
    // Where an output was cut. What follows on the line is not a whole line.
    if line.starts_with(tools::CUT_MARKER) {
        return None;
    }
    if let Some(path) = line
        .strip_prefix("grep: ")
        .and_then(|l| l.strip_suffix(": binary file matches"))
    {
        return Some(path);
    }
    line.match_indices(':').map(|(at, _)| at).find_map(|at| {
        let (number, _) = line[at + 1..].split_once(':')?;
        (!number.is_empty() && number.bytes().all(|b| b.is_ascii_digit())).then(|| &line[..at])
    })
}

/// The kind of a result, and all of its output.
fn describe(result: &Result<ActionResult, DispatchError>) -> (&'static str, Value) {
    match result {
        Ok(ActionResult::ToolOutput(output)) => (
            "tool_output",
            serde_json::from_str(output).unwrap_or_else(|_| json!(output)),
        ),
        Ok(ActionResult::Committed { sha, dropped }) => ("committed", json!({ "sha": sha, "dropped": dropped })),
        Ok(ActionResult::NothingToCommit { dropped }) => ("nothing_to_commit", json!({ "dropped": dropped })),
        Ok(ActionResult::BundleCreated { bundle, dropped }) => {
            ("bundle_created", json!({ "bundle": bundle, "dropped": dropped }))
        }
        Ok(ActionResult::Done(bundle)) => ("done", json!({ "bundle": bundle })),
        Ok(ActionResult::NeedHelp(reason)) => ("need_help", json!(reason)),
        Ok(ActionResult::Error(error)) => ("error", json!(error)),
        Err(e) => ("dispatch_error", json!(e.to_string())),
    }
}

async fn snapshot(worktree: PathBuf, base: &str) -> Result<Snapshot, String> {
    Snapshot::take(&worktree, base)
        .await
        .map_err(|e| format!("the files could not be compared with the base: {e}"))
}

fn lists(earlier: &Result<Snapshot, String>, now: &Result<Snapshot, String>) -> Result<FileLists, String> {
    match (earlier, now) {
        (Ok(earlier), Ok(now)) => Ok(now.since(earlier)),
        (Err(e), _) | (_, Err(e)) => Err(e.clone()),
    }
}

fn files(touched: &Touched, lists: &Result<FileLists, String>) -> Value {
    json!(Files {
        touched,
        lists: lists.as_ref().ok(),
        error: lists.as_ref().err().map(String::as_str),
    })
}

/// How an attempt ended.
#[derive(Debug)]
pub enum AttemptEnd {
    Bundle,
    Error(String),
    Panic(String),
}

impl AttemptEnd {
    pub fn of(result: &Result<Result<Bundle, ImplementerError>, PanicPayload>) -> Self {
        match result {
            Ok(Ok(_)) => Self::Bundle,
            Ok(Err(e)) => Self::Error(e.to_string()),
            Err(panic) => Self::Panic(panic_message(&**panic)),
        }
    }
}

/// What is left of an attempt that ended without a Bundle. The next attempt
/// can start from `base_commit..head_commit`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KeptAttempt {
    pub branch: String,
    /// The error or the panic that ended it.
    pub reason: String,
    pub base_commit: String,
    /// The worktree's HEAD at the end. It includes commits that the agent made
    /// itself. `None` when git could not tell.
    pub head_commit: Option<String>,
    /// Changed paths out of the Work's scope. They are not in `head_commit`,
    /// also when the agent or a hook had committed them.
    pub left_out: Vec<String>,
    /// The attempt changed a file. Paths in `left_out` do not count. `true`
    /// when that could not be found out.
    pub changed: bool,
    /// Nothing differs from the base. Paths in `left_out` do not count. With
    /// `changed`, the attempt undid what was carried into it.
    pub equals_base: bool,
    /// Why `head_commit` is not what the next attempt can start from: the
    /// commit at the end failed or would go over a limit, or files out of the
    /// scope could not be put back. The patch in the trace is then the only
    /// copy of the edits that were not committed.
    pub not_kept: Option<String>,
    /// The same for the records, without the files out of scope.
    pub changed_files: ChangedFiles,
}

/// End an attempt: write its `attempt` line, and when it ended without a
/// Bundle, first commit its edits to its branch. Call it on every way out,
/// also after a panic, and before the worktree is removed.
#[instrument(level = "info", skip_all, fields(work_id = %work.id, branch = worktree.branch()))]
pub async fn finish_attempt<L, T, S, C>(
    work: &Work,
    worktree: &Worktree,
    deps: &Deps<L, T, S, C>,
    mut files: AttemptFiles,
    end: AttemptEnd,
) -> Option<KeptAttempt>
where
    L: LlmClient,
    T: ToolExecutor,
    S: AttemptStore,
    C: ContextBuilder,
{
    // Still open after a panic.
    files.end_turn().await;
    let now = snapshot(files.worktree.clone(), &files.base).await;
    let lists = lists(&files.start, &now);
    // Before the commit, which must not decide what these show.
    let changed_files = match &end {
        // The Bundle has them.
        AttemptEnd::Bundle => ChangedFiles::Unknown,
        AttemptEnd::Error(_) | AttemptEnd::Panic(_) => files.changed_files_at(&now, &work.files).await,
    };
    let patch = match &now {
        Ok(now) => Patch::take(&files.worktree, &files.base, now)
            .await
            .map_err(|e| e.to_string()),
        Err(e) => Err(e.clone()),
    };

    let (outcome, reason) = match end {
        AttemptEnd::Bundle => ("bundle", None),
        AttemptEnd::Error(e) => ("error", Some(e)),
        AttemptEnd::Panic(message) => ("panic", Some(message)),
    };
    let commit = if reason.is_some() {
        let commit_ctx = commit_context(work, deps);
        keep::commit_edits(worktree.path(), &files.base, &work.files, &deps.config, &commit_ctx).await
    } else {
        keep::present(worktree.path(), &work.files).await
    };
    if let Some(reason) = &commit.not_kept {
        warn!(%reason, "edits of a failed attempt not kept; the trace holds their patch, and names the files that it lacks");
    }

    let mut data = self::files(&files.attempt, &lists);
    data["outcome"] = json!(outcome);
    data["reason"] = json!(reason);
    data["branch"] = json!(worktree.branch());
    data["base_commit"] = json!(files.base);
    data["head_commit"] = json!(commit.head);
    data["left_out"] = json!(commit.left_out);
    data["not_kept"] = json!(commit.not_kept);
    data["patch"] = json!(patch.as_ref().ok().map(|p| &p.text));
    data["large_files"] = json!(patch.as_ref().ok().map(|p| &p.large_files));
    data["not_utf8"] = json!(patch.as_ref().ok().map(|p| &p.not_utf8));
    data["patch_error"] = json!(patch.as_ref().err());
    files.context.record(ATTEMPT_KIND, data);

    let reason = reason?;
    let counts = |path: &String| !commit.left_out.contains(path);
    let changed = lists.as_ref().map_or(true, |l| l.all().any(counts));
    let equals_base = now.is_ok_and(|now| !now.paths().any(|p| counts(&p)));
    Some(KeptAttempt {
        branch: worktree.branch().to_string(),
        reason,
        base_commit: files.base,
        head_commit: commit.head,
        left_out: commit.left_out,
        changed,
        equals_base,
        not_kept: commit.not_kept,
        changed_files,
    })
}

#[cfg(test)]
mod tests;
