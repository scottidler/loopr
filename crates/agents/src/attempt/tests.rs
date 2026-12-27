#![allow(clippy::unwrap_used)]

use std::collections::VecDeque;
use std::panic::AssertUnwindSafe;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::{Arc, Mutex};

use serde_json::{Value, json};
use tempfile::TempDir;

use context::{InlineContextBuilder, StateSummary};
use domain::{Bundle, BundleId, PlanId, Work};
use llm::{
    CallContext, FatalReason, LlmClient, LlmError, Message, ToolCall, ToolSchema as LlmToolSchema, Turn, Usage, asks,
    catch_panic,
};
use telemetry::Trace;
use worktree::Worktree;

use super::{AttemptEnd, AttemptFiles, KeptAttempt, finish_attempt, grep_path, name_of};
use crate::config::ImplementerConfig;
use crate::dispatch::RealTools;
use crate::implementer::{AttemptStore, AttemptStoreError, Deps, run_implementer};

mod changed;

/// A tool that the model asks for: its name and input.
type Tool = (&'static str, Value);

/// What the model does when it is called.
enum Does {
    Ask(Vec<Tool>),
    Fail,
    Panic,
}

struct Script(Mutex<VecDeque<Does>>);

impl LlmClient for Script {
    async fn complete_with_tool(
        &self,
        _: &str,
        _: &str,
        _: LlmToolSchema,
        _: Option<&str>,
    ) -> Result<(ToolCall, Usage), LlmError> {
        unreachable!("only the decomposer makes such a call")
    }

    async fn complete_free(&self, _: &str, _: &[Message], _: Option<&str>) -> Result<(String, Usage), LlmError> {
        unreachable!("no summary is due here")
    }

    async fn converse(
        &self,
        _: &str,
        _: &[Message],
        _: &[LlmToolSchema],
        _: Option<&str>,
    ) -> Result<(Turn, Usage), LlmError> {
        let turn = self.0.lock().unwrap().pop_front().expect("the script is over");
        match turn {
            Does::Ask(tools) => Ok((asks(tools), Usage::default())),
            Does::Fail => Err(LlmError::Fatal {
                reason: FatalReason::BadRequest("no model".to_string()),
            }),
            Does::Panic => panic!("the model fell over"),
        }
    }
}

#[derive(Clone, Default)]
struct Saved(Arc<Mutex<Vec<Bundle>>>);

impl AttemptStore for Saved {
    async fn persist(&self, bundle: Bundle) -> Result<BundleId, AttemptStoreError> {
        let id = bundle.id.clone();
        self.0.lock().unwrap().push(bundle);
        Ok(id)
    }

    async fn current_work(&self, _: &domain::WorkId) -> Result<Work, AttemptStoreError> {
        unreachable!("no attempt here asks for a file")
    }

    async fn save_work(&self, _: Work, _: i64) -> Result<i64, store::WorkUpdateError> {
        unreachable!("no attempt here asks for a file")
    }
}

fn write(path: &str, content: &str) -> Tool {
    ("write", json!({ "path": path, "content": content }))
}

fn bash(command: &str) -> Tool {
    ("bash", json!({ "command": command }))
}

fn propose() -> Tool {
    ("propose_bundle", json!({ "claims": ["done"] }))
}

fn git(path: &Path, args: &[&str]) -> String {
    let out = Command::new("git").arg("-C").arg(path).args(args).output().unwrap();
    assert!(
        out.status.success(),
        "git {args:?}: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8_lossy(&out.stdout).trim().to_string()
}

struct Rig {
    dir: TempDir,
    work: Work,
    worktree: Worktree,
    base: String,
    saved: Saved,
}

impl Rig {
    /// A worktree of a repo that holds `src/a.txt` and `src/b.txt`.
    fn new(scope: &[&str]) -> Self {
        let dir = TempDir::new().unwrap();
        let repo = dir.path().join("repo");
        std::fs::create_dir_all(repo.join("src")).unwrap();
        git(&repo, &["init", "-q", "-b", "main"]);
        git(&repo, &["config", "user.email", "test@example.com"]);
        git(&repo, &["config", "user.name", "Test"]);
        git(&repo, &["config", "commit.gpgsign", "false"]);
        std::fs::write(repo.join("src/a.txt"), "needle one\n").unwrap();
        std::fs::write(repo.join("src/b.txt"), "needle two\n").unwrap();
        git(&repo, &["add", "-A"]);
        git(&repo, &["commit", "-q", "-m", "initial"]);
        let base = git(&repo, &["rev-parse", "HEAD"]);
        let mut work = Work::new(PlanId::new(), "w".to_string());
        work.files = scope.iter().map(|s| s.to_string()).collect();
        let worktree = Worktree::create(&repo, &dir.path().join("wts"), work.id.clone(), 1, &base).unwrap();
        Self {
            dir,
            work,
            worktree,
            base,
            saved: Saved::default(),
        }
    }

    fn file(&self, path: &str) -> PathBuf {
        self.worktree.path().join(path)
    }

    /// Run an attempt to its end, as the daemon does. The kept edits, and the
    /// lines of the trace.
    async fn attempt(&self, turns: Vec<Does>, config: ImplementerConfig) -> (Option<KeptAttempt>, Vec<Value>) {
        let trace = self.dir.path().join("trace.jsonl");
        let _ = std::fs::remove_file(&trace);
        let context = CallContext {
            work_id: Some(self.work.id.to_string()),
            attempt: Some(self.worktree.attempt()),
            trace: Some(Arc::new(Trace::new(&trace))),
            ..CallContext::default()
        };
        let deps = Deps {
            llm: Script(Mutex::new(turns.into())),
            tools: RealTools::new(
                Arc::new(tools::LaneRouter::new(tools::SandboxMode::Off).unwrap()),
                tools::SandboxMode::Off,
                Arc::new(tools::BashDenylist::with_base()),
                Vec::new(),
                Some(self.dir.path().join("output")),
            ),
            store: self.saved.clone(),
            context: InlineContextBuilder::new(),
            config,
            tool_schemas: Vec::new(),
            state: StateSummary::default(),
            run_id: Some("pc-tests".to_string()),
            path_deny_patterns: Vec::new(),
            phase: None,
        };
        let mut files = AttemptFiles::begin(context.clone(), &self.worktree).await;
        let mut work = self.work.clone();
        let agent = run_implementer(&mut work, &self.worktree, &deps, &mut files);
        let end = catch_panic(AssertUnwindSafe(CallContext::scope(context, agent))).await;
        let kept = finish_attempt(&work, &self.worktree, &deps, files, AttemptEnd::of(&end)).await;
        let lines = std::fs::read_to_string(&trace).unwrap();
        (kept, lines.lines().map(|l| serde_json::from_str(l).unwrap()).collect())
    }
}

fn of_kind<'a>(lines: &'a [Value], kind: &str) -> Vec<&'a Value> {
    lines.iter().filter(|l| l["kind"] == kind).collect()
}

/// `[changed, created, deleted]` of a `turn` or an `attempt` line.
fn lists(line: &Value) -> Value {
    json!([
        line["data"]["changed"],
        line["data"]["created"],
        line["data"]["deleted"]
    ])
}

#[tokio::test]
async fn trace_files_of_each_turn_and_of_the_attempt() {
    let rig = Rig::new(&["src/"]);
    std::fs::write(rig.file("src/carried.txt"), "from the attempt before\n").unwrap();
    std::fs::write(rig.file("src/b.txt"), "carried\n").unwrap();
    let turns = vec![
        Does::Ask(vec![
            ("read", json!({ "path": "./src/../src/a.txt" })),
            ("read", json!({ "path": "src/missing.txt" })),
        ]),
        Does::Ask(vec![bash("echo new > src/new.txt; echo x > src/a.txt; rm src/b.txt")]),
        Does::Ask(vec![
            ("grep", json!({ "pattern": "carried\\|attempt" })),
            ("glob", json!({ "pattern": "src/n*.txt" })),
        ]),
        Does::Ask(vec![write("src/a.txt", "needle one\n"), propose()]),
    ];
    let (kept, lines) = rig.attempt(turns, ImplementerConfig::default()).await;
    assert_eq!(kept, None);

    let turns = of_kind(&lines, "turn");
    let iterations: Vec<_> = turns.iter().map(|t| t["iteration"].as_u64().unwrap()).collect();
    assert_eq!(iterations, [1, 2, 3, 4]);
    assert!(
        turns
            .iter()
            .all(|t| t["work"] == rig.work.id.to_string() && t["attempt"] == 1)
    );
    assert_eq!(turns[0]["data"]["read"], json!(["src/a.txt"]));
    assert_eq!(lists(turns[0]), json!([[], [], []]));
    assert_eq!(lists(turns[1]), json!([["src/a.txt"], ["src/new.txt"], ["src/b.txt"]]));
    assert_eq!(turns[2]["data"]["matched"], json!(["src/carried.txt", "src/new.txt"]));
    assert_eq!(turns[2]["data"]["matched_partial"], false);
    assert_eq!(lists(turns[2]), json!([[], [], []]));
    assert_eq!(lists(turns[3]), json!([["src/a.txt"], [], []]));

    let attempt = of_kind(&lines, "attempt");
    assert_eq!(attempt.len(), 1);
    assert_eq!(lists(attempt[0]), json!([[], ["src/new.txt"], ["src/b.txt"]]));
    let data = &attempt[0]["data"];
    assert_eq!(data["read"], json!(["src/a.txt"]));
    assert_eq!(data["matched"], json!(["src/carried.txt", "src/new.txt"]));
    assert_eq!(data["outcome"], "bundle");
    assert_eq!(data["branch"], rig.worktree.branch());
    assert_eq!(data["base_commit"], rig.base);
    assert_eq!(data["head_commit"], git(rig.worktree.path(), &["rev-parse", "HEAD"]));
    assert!(data["patch"].as_str().unwrap().contains("+from the attempt before"));
}

#[tokio::test]
async fn trace_files_has_a_line_for_a_turn_that_ends_in_an_error() {
    for (last, outcome) in [(Does::Fail, "error"), (Does::Panic, "panic")] {
        let rig = Rig::new(&["src/"]);
        let turns = vec![Does::Ask(vec![write("src/a.txt", "x\n")]), last];
        let (_, lines) = rig.attempt(turns, ImplementerConfig::default()).await;
        let turns = of_kind(&lines, "turn");
        assert_eq!(turns.len(), 2, "{outcome}");
        assert_eq!(turns[1]["iteration"], 2);
        assert_eq!(lists(turns[1]), json!([[], [], []]));
        let attempt = of_kind(&lines, "attempt");
        assert_eq!(attempt[0]["data"]["outcome"], outcome);
        assert!(!attempt[0]["data"]["reason"].as_str().unwrap().is_empty());
    }
}

/// Git can fail under a tool. The model gets that back, and the trace keeps it.
#[tokio::test]
async fn trace_files_keeps_an_action_that_ends_in_a_dispatch_error() {
    let rig = Rig::new(&["src/"]);
    let actions = vec![write("src/a.txt", "x\n"), bash("mv .git gone"), propose()];
    let (kept, lines) = rig
        .attempt(vec![Does::Ask(actions), Does::Fail], ImplementerConfig::default())
        .await;
    let tools = of_kind(&lines, "tool");
    assert_eq!(tools.len(), 3);
    assert_eq!(tools[2]["data"]["action"]["type"], "propose_bundle");
    assert_eq!(tools[2]["data"]["result"], "dispatch_error");
    assert!(
        tools[2]["data"]["output"]
            .as_str()
            .unwrap()
            .contains("not a git repository")
    );

    // Without git nothing can be compared, and every line says so.
    for kind in ["turn", "attempt"] {
        let line = of_kind(&lines, kind)[0];
        assert_eq!(lists(line), json!([null, null, null]));
        let error = line["data"]["error"].as_str().unwrap();
        assert!(error.contains("could not be compared with the base"), "{error}");
    }
    assert!(of_kind(&lines, "attempt")[0]["data"]["patch_error"].is_string());
    let kept = kept.unwrap();
    assert!(kept.changed && !kept.equals_base);
    assert!(kept.reason.contains("no model"), "{}", kept.reason);
    assert!(kept.not_kept.is_some());
    assert_eq!(kept.head_commit, None);
    std::fs::rename(rig.file("gone"), rig.file(".git")).unwrap();
}

#[tokio::test]
async fn trace_files_tool_line_holds_the_whole_action_and_output() {
    let rig = Rig::new(&["src/"]);
    let content = "long line\n".repeat(2_000);
    let actions = vec![
        write("src/long.txt", &content),
        bash("cat src/long.txt; exit 3"),
        propose(),
    ];
    let (_, lines) = rig
        .attempt(vec![Does::Ask(actions)], ImplementerConfig::default())
        .await;
    let tools = of_kind(&lines, "tool");
    let recorded: Vec<_> = tools.iter().map(|t| t["data"]["action"].clone()).collect();
    let expected = json!([
        { "type": "run_tool", "tool": "write", "input": { "path": "src/long.txt", "content": content } },
        { "type": "run_tool", "tool": "bash", "input": { "command": "cat src/long.txt; exit 3" } },
        { "type": "propose_bundle", "claims": ["done"] },
    ]);
    assert_eq!(json!(recorded), expected);
    let results: Vec<_> = tools.iter().map(|t| t["data"]["result"].as_str().unwrap()).collect();
    assert_eq!(results, ["tool_output", "tool_output", "bundle_created"]);
    assert_eq!(tools[1]["data"]["output"]["combined_output"], content);
    assert_eq!(tools[1]["data"]["output"]["exit_code"], 3);
    assert!(tools.iter().all(|t| t["data"]["duration_ms"].is_u64()));
}

/// The round that ends the attempt gives the model no results.
#[tokio::test]
async fn trace_files_say_how_much_of_each_result_was_shown() {
    let rig = Rig::new(&["src/"]);
    let config = ImplementerConfig {
        max_iterations: 2,
        max_result_chars: 1_000,
        ..ImplementerConfig::default()
    };
    let round = || Does::Ask(vec![bash("printf '%5000s' x"), bash("printf abc")]);
    let (_, lines) = rig.attempt(vec![round(), round()], config).await;
    let shown: Vec<_> = of_kind(&lines, "turn").iter().map(|t| &t["data"]["shown"]).collect();
    let sizes = json!([{ "shown": 1000, "of": 5000 }, { "shown": 3, "of": 3 }]);
    assert_eq!(shown, [&sizes, &Value::Null]);
}

#[tokio::test]
async fn trace_files_force_propose_has_its_own_tool_line() {
    let rig = Rig::new(&["src/"]);
    let config = ImplementerConfig {
        max_iterations: 1,
        ..ImplementerConfig::default()
    };
    let (kept, lines) = rig
        .attempt(vec![Does::Ask(vec![write("src/a.txt", "x\n")])], config)
        .await;
    assert_eq!(kept, None);
    let kinds: Vec<_> = lines.iter().map(|l| l["kind"].as_str().unwrap()).collect();
    assert_eq!(kinds, ["tool", "turn", "tool", "attempt"]);
    assert_eq!(lists(&lines[1]), json!([["src/a.txt"], [], []]));
    assert_eq!(lines[2]["data"]["action"], json!({ "type": "force_propose" }));
    assert_eq!(lines[2]["data"]["result"], "bundle_created");
    assert_eq!(lines[2]["data"]["output"]["bundle"]["force_proposed"], true);
}

#[tokio::test]
async fn trace_files_says_that_a_cut_grep_output_gives_a_partial_list() {
    let rig = Rig::new(&["src/"]);
    std::fs::write(rig.file("src/many.txt"), "needle\n".repeat(5_000)).unwrap();
    let actions = vec![
        ("grep", json!({ "pattern": "needle", "path": "src/many.txt" })),
        propose(),
    ];
    let (_, lines) = rig
        .attempt(vec![Does::Ask(actions)], ImplementerConfig::default())
        .await;
    for kind in ["turn", "attempt"] {
        let line = of_kind(&lines, kind)[0];
        assert_eq!(line["data"]["matched_partial"], true);
        assert_eq!(line["data"]["matched"], json!(["src/many.txt"]));
    }
}

/// `grep` leaves the name out when it searches a single file.
#[tokio::test]
async fn trace_files_names_the_single_file_that_grep_searched() {
    let rig = Rig::new(&["src/"]);
    let search = |pattern: &str| ("grep", json!({ "pattern": pattern, "path": "src/a.txt" }));
    let turns = vec![
        Does::Ask(vec![search("absent")]),
        Does::Ask(vec![search("needle")]),
        Does::Fail,
    ];
    let (_, lines) = rig.attempt(turns, ImplementerConfig::default()).await;
    let turns = of_kind(&lines, "turn");
    assert_eq!(turns[0]["data"]["matched"], json!([]));
    assert_eq!(turns[1]["data"]["matched"], json!(["src/a.txt"]));
}

#[test]
fn trace_files_grep_path_is_read_from_the_line() {
    assert_eq!(grep_path("/w/a.rs:12:let x: u8 = 3;"), Some("/w/a.rs"));
    assert_eq!(grep_path("/w/odd:name.rs:7:x"), Some("/w/odd:name.rs"));
    assert_eq!(grep_path("/w/a.rs:3::7:"), Some("/w/a.rs"));
    assert_eq!(grep_path("grep: /w/a.bin: binary file matches"), Some("/w/a.bin"));
    assert_eq!(grep_path("... [truncated, full output at /x/y.log]"), None);
    assert_eq!(grep_path("/w/cut-off.rs:12"), None);
}

/// What the next attempt is told about the edits, for each way they can stand.
#[tokio::test]
async fn kept_attempt_says_whether_anything_changed_and_what_is_left() {
    // The agent, whether it `changed` files, and whether the end `equals_base`.
    let carried = "echo carried > src/a.txt";
    let cases = [
        ("carry, do nothing", carried, "true", false, false),
        ("carry, go on", carried, "echo more > src/b.txt", true, false),
        ("carry, undo", carried, "echo needle one > src/a.txt", true, true),
        ("start clean, do nothing", "true", "true", false, true),
        ("edit out of scope only", "true", "echo x > stray.txt", false, true),
        (
            "undo, and edit out of scope",
            carried,
            "echo needle one > src/a.txt; echo x > stray.txt",
            true,
            true,
        ),
    ];
    for (case, before, command, changed, equals_base) in cases {
        let rig = Rig::new(&["src/"]);
        let ran = Command::new("sh")
            .args(["-c", before])
            .current_dir(rig.worktree.path())
            .status()
            .unwrap();
        assert!(ran.success());
        let turns = vec![Does::Ask(vec![bash(command)]), Does::Fail];
        let (kept, _) = rig.attempt(turns, ImplementerConfig::default()).await;
        let kept = kept.unwrap();
        assert_eq!((kept.changed, kept.equals_base), (changed, equals_base), "{case}");
        assert_eq!(kept.base_commit, rig.base);
        assert_eq!(kept.not_kept, None, "{case}");
        let head = kept.head_commit.unwrap();
        assert_eq!(head, git(rig.worktree.path(), &["rev-parse", rig.worktree.branch()]));
        assert_eq!(head == rig.base, equals_base, "{case}");
        let stray = if command.contains("stray") { vec!["stray.txt"] } else { Vec::new() };
        assert_eq!(kept.left_out, stray, "{case}");
    }
}

/// The index can hold what the disk does not: `git add` refuses a path that
/// was removed with `git rm`, and `commit --only` one that git never knew.
#[tokio::test]
async fn kept_attempt_commits_deleted_and_staged_files() {
    let rig = Rig::new(&["src/"]);
    let wt = rig.worktree.path();
    git(wt, &["rm", "-q", "src/b.txt"]);
    for path in ["src/gone.txt", "src/new.txt", "stray.txt"] {
        std::fs::write(rig.file(path), "x\n").unwrap();
    }
    git(wt, &["add", "src/gone.txt", "stray.txt"]);
    std::fs::remove_file(rig.file("src/gone.txt")).unwrap();
    let (kept, _) = rig.attempt(vec![Does::Fail], ImplementerConfig::default()).await;
    let kept = kept.unwrap();
    assert_eq!(kept.not_kept, None);
    assert_eq!(kept.left_out, ["stray.txt"]);
    let range = format!("{}..{}", kept.base_commit, kept.head_commit.unwrap());
    assert_eq!(
        git(rig.worktree.path(), &["diff", "--name-status", &range]),
        "D\tsrc/b.txt\nA\tsrc/new.txt"
    );
}

#[tokio::test]
async fn kept_attempt_commit_carries_the_trailers_of_the_agent() {
    let rig = Rig::new(&["src/"]);
    let turns = vec![Does::Ask(vec![write("src/a.txt", "x\n")]), Does::Fail];
    rig.attempt(turns, ImplementerConfig::default()).await;
    let message = git(rig.worktree.path(), &["log", "-1", "--format=%B%an"]);
    assert!(message.starts_with("partial: "), "{message}");
    assert!(message.contains(&format!("Loopr-Work: {}", rig.work.id)), "{message}");
    assert!(message.contains("Loopr-Role: implementer"), "{message}");
    assert!(message.ends_with("Test"), "{message}");
}

/// A pre-commit hook that writes `paths` and adds them to every commit of the
/// agent.
fn add_to_every_commit(rig: &Rig, paths: &[&str]) {
    use std::os::unix::fs::PermissionsExt;
    let hook = rig.dir.path().join("repo/.git/hooks/pre-commit");
    let paths = paths.join(" ");
    let script = format!("#!/bin/sh\nmkdir -p .loopr\nfor f in {paths}; do echo hook > $f; done\ngit add -f {paths}\n");
    std::fs::write(&hook, script).unwrap();
    std::fs::set_permissions(&hook, std::fs::Permissions::from_mode(0o755)).unwrap();
}

fn commit() -> Tool {
    ("commit_changes", json!({ "message": "step" }))
}

#[tokio::test]
async fn kept_attempt_puts_committed_files_out_of_scope_back() {
    // What the agent does after its commit, and the files that differ then.
    let cases = [("true", "src/a.txt"), ("echo needle one > src/a.txt", "")];
    for (after, differs) in cases {
        let rig = Rig::new(&["src/a.txt"]);
        add_to_every_commit(&rig, &["gen.txt", "src/b.txt"]);
        let actions = vec![write("src/a.txt", "x\n"), commit(), bash(after)];
        let (kept, lines) = rig
            .attempt(vec![Does::Ask(actions), Does::Fail], ImplementerConfig::default())
            .await;
        let kept = kept.unwrap();
        assert_eq!(kept.not_kept, None);
        assert_eq!(kept.left_out, ["gen.txt", "src/b.txt"]);
        assert_eq!(
            (kept.changed, kept.equals_base),
            (!differs.is_empty(), differs.is_empty()),
            "{after}"
        );
        let wt = rig.worktree.path();
        let head = kept.head_commit.unwrap();
        assert_eq!(head, git(wt, &["rev-parse", rig.worktree.branch()]));
        assert_eq!(of_kind(&lines, "attempt")[0]["data"]["head_commit"], head);
        assert_eq!(git(wt, &["diff", "--name-only", &rig.base, &head]), differs);
        // The history still holds them.
        let range = format!("{}..{head}", rig.base);
        let history = git(wt, &["log", "--format=", "--name-only", &range]);
        assert!(
            history.contains("gen.txt") && history.contains("src/b.txt"),
            "{history}"
        );
        assert_eq!(std::fs::read_to_string(rig.file("gen.txt")).unwrap(), "hook\n");
    }
}

#[tokio::test]
async fn kept_attempt_with_no_scope_keeps_every_committed_file() {
    let rig = Rig::new(&[]);
    // Files of loopr are out of scope for every Work, also for one without.
    add_to_every_commit(&rig, &[".loopr/note", "gen.txt", "src/b.txt"]);
    let actions = vec![write("src/a.txt", "x\n"), commit()];
    let (kept, _) = rig
        .attempt(vec![Does::Ask(actions), Does::Fail], ImplementerConfig::default())
        .await;
    let kept = kept.unwrap();
    let head = kept.head_commit.unwrap();
    assert_eq!(
        git(rig.worktree.path(), &["diff", "--name-only", &rig.base, &head]),
        ".loopr/note\ngen.txt\nsrc/a.txt\nsrc/b.txt"
    );
}

#[tokio::test]
async fn kept_attempt_says_when_files_out_of_scope_could_not_be_put_back() {
    let rig = Rig::new(&["src/a.txt"]);
    add_to_every_commit(&rig, &["gen.txt", "src/b.txt"]);
    let lock = rig
        .dir
        .path()
        .join(format!("repo/.git/refs/heads/{}.lock", rig.worktree.branch()));
    let actions = vec![
        write("src/a.txt", "x\n"),
        commit(),
        bash(&format!("touch {}", lock.display())),
    ];
    let (kept, _) = rig
        .attempt(vec![Does::Ask(actions), Does::Fail], ImplementerConfig::default())
        .await;
    let kept = kept.unwrap();
    let why = kept.not_kept.unwrap();
    assert!(why.contains("outside the Work's scope"), "{why}");
    assert_eq!(kept.left_out, ["gen.txt", "src/b.txt"]);
    assert!(kept.changed);
}

#[tokio::test]
async fn trace_files_records_what_find_returns() {
    let rig = Rig::new(&["src/"]);
    let turns = vec![
        Does::Ask(vec![("find", json!({ "pattern": "a.*", "path": "src" }))]),
        Does::Fail,
    ];
    let (_, lines) = rig.attempt(turns, ImplementerConfig::default()).await;
    let turn = of_kind(&lines, "turn")[0];
    assert_eq!(turn["data"]["matched"], json!(["src/a.txt"]));
    assert_eq!(turn["data"]["matched_partial"], false);
}

/// A request that must not run has its line too, with the input as it came.
#[tokio::test]
async fn trace_files_has_a_line_for_a_request_that_was_refused() {
    let rig = Rig::new(&["src/"]);
    let turns = vec![Does::Ask(vec![("write", json!("{\"path\": \"src/a"))]), Does::Fail];
    let (_, lines) = rig.attempt(turns, ImplementerConfig::default()).await;
    let line = of_kind(&lines, "tool")[0];
    assert_eq!(
        line["data"]["action"],
        json!({ "type": "run_tool", "tool": "write", "input": "{\"path\": \"src/a" })
    );
    assert_eq!(line["data"]["result"], "error");
    assert!(line["data"]["output"].as_str().unwrap().contains("not a JSON object"));
}

#[test]
fn a_file_is_named_by_where_it_is_on_disk() {
    let dir = TempDir::new().unwrap();
    let real = dir.path().canonicalize().unwrap().join("real");
    std::fs::create_dir_all(real.join("sub/dir")).unwrap();
    std::fs::write(real.join("a.rs"), "one").unwrap();
    std::fs::write(real.join("sub/a.rs"), "other").unwrap();
    std::os::unix::fs::symlink(real.join("sub/dir"), real.join("link")).unwrap();
    std::os::unix::fs::symlink(real.join("a.rs"), real.join("alias.rs")).unwrap();
    let worktree = dir.path().join("wt");
    std::os::unix::fs::symlink(&real, &worktree).unwrap();

    let name = |path: &str| name_of(&worktree, &real, path);
    for path in [
        "a.rs",
        "./a.rs",
        "sub/../a.rs",
        "alias.rs",
        worktree.join("a.rs").to_str().unwrap(),
        real.join("a.rs").to_str().unwrap(),
    ] {
        assert_eq!(name(path), "a.rs", "{path}");
    }
    assert_eq!(name("link/../a.rs"), "sub/a.rs");
    assert_eq!(name("./absent.rs"), "absent.rs");
    assert_eq!(name(worktree.join("absent.rs").to_str().unwrap()), "absent.rs");
    assert_eq!(name("/"), "/");
}
