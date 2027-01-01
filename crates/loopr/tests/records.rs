//! loopr's records and git: a new repo from `loopr init` to a complete Plan, and what a
//! daemon does where git has the records. The model is scripted. Git, the store and the
//! commands are real.

#![allow(clippy::unwrap_used)]

mod common;

use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use domain::{AcceptanceCriteria, Bundle, BundleStatus, Plan, PlanId, PlanStatus, Role, Work, WorkStatus};
use ipc::{MethodName, PlanCreateResult};
use llm::{CallContext, LlmClient, LlmError, Message, MessageContent, ToolCall, ToolSchema, Turn, Usage, asks};
use loopr::config::Config;
use serde_json::json;
use store::{Store, TASKSTORE_SUBPATH};
use tempfile::TempDir;

use common::audited::{Daemon, Target, wait_until};
use common::command::{Sentinel, ask};
use common::{DaemonAutoStop, init_git_repo};

// ---------- The model ----------

/// One Work that writes `VERSION.md`. Everything is accepted.
#[derive(Clone, Default)]
struct Model {
    /// The state that each call of the Director has shown.
    directed: Arc<Mutex<Vec<String>>>,
    /// While it is set, the Implementer gets no reply.
    paused: Arc<AtomicBool>,
}

impl Model {
    fn calls_of_the_director(&self) -> Vec<String> {
        self.directed.lock().unwrap().clone()
    }
}

impl LlmClient for Model {
    async fn complete_with_tool(
        &self,
        _: &str,
        _: &str,
        tool: ToolSchema,
        _: Option<&str>,
    ) -> Result<(ToolCall, Usage), LlmError> {
        let child = json!({
            "title": "Add VERSION.md",
            "content": "Create a top-level VERSION.md file.",
            "dependencies": [],
            "acceptance_criteria": ["VERSION.md is there"],
            "files": ["VERSION.md"],
        });
        let call = ToolCall {
            tool_name: tool.name,
            input: json!({ "children": [child] }),
        };
        Ok((call, Usage::default()))
    }

    async fn complete_free(&self, _: &str, messages: &[Message], _: Option<&str>) -> Result<(String, Usage), LlmError> {
        if CallContext::current().role.as_deref() == Some("reviewer") {
            let evidence = json!([{ "criterion": 1, "sources": [{ "run": 1 }] }]);
            let accept = json!({ "kind": "accept", "summary": "fine", "evidence": evidence });
            return Ok((accept.to_string(), Usage::default()));
        }
        let Some(MessageContent::Text { text }) = messages.last().and_then(|m| m.content.first()) else {
            panic!("a message without text");
        };
        self.directed.lock().unwrap().push(text.clone());
        let reviewed = text
            .lines()
            .find(|l| l.starts_with("- **bd-") && l.contains(": Reviewed"));
        let order = match reviewed {
            Some(line) => {
                let id = line["- **".len()..].split("**").next().unwrap();
                json!({ "action": "accept_bundle", "bundle_id": id })
            }
            None => json!({ "action": "done", "summary": "waiting" }),
        };
        Ok((json!([order]).to_string(), Usage::default()))
    }

    async fn converse(
        &self,
        _: &str,
        _: &[Message],
        _: &[ToolSchema],
        _: Option<&str>,
    ) -> Result<(Turn, Usage), LlmError> {
        while self.paused.load(Ordering::Relaxed) {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        let turn = asks([
            ("write", json!({ "path": "VERSION.md", "content": "v1\n" })),
            ("bash", json!({ "command": "test -f VERSION.md" })),
            ("propose_bundle", json!({ "claims": ["added VERSION.md"] })),
        ]);
        Ok((turn, Usage::default()))
    }
}

// ---------- The target ----------

fn git(repo: &Path, args: &[&str]) -> String {
    let out = Command::new("git").arg("-C").arg(repo).args(args).output().unwrap();
    assert!(
        out.status.success(),
        "git {args:?}: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8_lossy(&out.stdout).trim().to_string()
}

/// `loopr -C <repo> <args>`. Its data is outside of the repo, so that git sees only what
/// loopr itself leaves there.
fn loopr(repo: &Path, data: &TempDir, args: &[&str]) -> Output {
    let mut command = Command::new(env!("CARGO_BIN_EXE_loopr"));
    command
        .env("XDG_DATA_HOME", data.path())
        .env("XDG_CONFIG_HOME", data.path());
    command.arg("-C").arg(repo).args(args).output().unwrap()
}

/// A repo with one commit, after `loopr init` and nothing else.
fn new_target() -> Target {
    let (dir, data) = (TempDir::new().unwrap(), TempDir::new().unwrap());
    init_git_repo(dir.path());
    let init = loopr(dir.path(), &data, &["init"]);
    assert!(init.status.success(), "{}", String::from_utf8_lossy(&init.stderr));
    Target {
        dir,
        plan_id: PlanId::new(),
    }
}

/// The Director looks again when something happens, and not because time has passed. So
/// each of its calls has a cause.
fn woken(config: &mut Config) {
    config.agents.director.poll_interval_secs = 3600;
    config.agents.director.idle_interval_secs = 3600;
    config.agents.director.reconcile_grace_secs = 0;
    config.audit.enabled = false;
}

fn records(repo: &Path, name: &str) -> PathBuf {
    repo.join(TASKSTORE_SUBPATH).join(name)
}

/// Commits old records on `branch`, without a change in the files of the target.
fn commit_records_on(repo: &Path, branch: &str) -> String {
    let elsewhere = TempDir::new().unwrap();
    let checkout = elsewhere.path().join("checkout");
    git(repo, &["worktree", "add", "-q", checkout.to_str().unwrap(), branch]);
    std::fs::create_dir_all(checkout.join(TASKSTORE_SUBPATH)).unwrap();
    for name in ["works.jsonl", "bundles.jsonl"] {
        std::fs::write(records(&checkout, name), "old\n").unwrap();
    }
    git(&checkout, &["add", "--force", TASKSTORE_SUBPATH]);
    git(&checkout, &["commit", "-q", "-m", "records"]);
    let commit = git(&checkout, &["rev-parse", "HEAD"]);
    git(repo, &["worktree", "remove", "--force", checkout.to_str().unwrap()]);
    commit
}

/// An active Plan whose only Work has an accepted Bundle, as an earlier daemon left it.
struct Accepted {
    target: Target,
    branch: String,
    work: Work,
    bundle: Bundle,
    /// `works.jsonl` and `bundles.jsonl`.
    on_disk: [Vec<u8>; 2],
}

fn on_disk(repo: &Path) -> [Vec<u8>; 2] {
    ["works.jsonl", "bundles.jsonl"].map(|name| std::fs::read(records(repo, name)).unwrap())
}

impl Accepted {
    /// `change` adds to the branch of the Plan or to the one of the Bundle, which are its
    /// arguments, and may return another commit for the Bundle.
    async fn new(change: impl FnOnce(&Path, &str, &str) -> Option<String>) -> Self {
        let mut target = new_target();
        let repo = target.dir.path();
        let mut plan = Plan::new("- add VERSION.md".to_string());
        let branch = domain::own_plan_branch(&plan.id);
        plan.branch = Some(branch.clone());
        plan.base_commit = Some(git(repo, &["rev-parse", "main"]));
        let mut work = Work::new(plan.id.clone(), "Add VERSION.md".to_string());
        work.acceptance_criteria = AcceptanceCriteria::from_texts(vec!["it is there".to_string()]);
        (work.status, work.attempt_count) = (WorkStatus::InReview, 1);
        let own = format!("loopr/wk-{}-1", work.id);
        git(repo, &["branch", &branch]);
        git(repo, &["branch", &own]);
        let mut bundle = Bundle::new(work.id.clone(), own.clone(), Vec::new());
        bundle.base_commit = plan.base_commit.clone();
        bundle.status = BundleStatus::Accepted;
        let elsewhere = TempDir::new().unwrap();
        let checkout = elsewhere.path().join("checkout");
        git(repo, &["worktree", "add", "-q", checkout.to_str().unwrap(), &own]);
        std::fs::write(checkout.join("VERSION.md"), "v1\n").unwrap();
        git(&checkout, &["add", "VERSION.md"]);
        git(&checkout, &["commit", "-q", "-m", "VERSION.md"]);
        bundle.head_commit = Some(git(&checkout, &["rev-parse", "HEAD"]));
        git(repo, &["worktree", "remove", "--force", checkout.to_str().unwrap()]);
        if let Some(commit) = change(repo, &branch, &own) {
            bundle.head_commit = Some(commit);
        }

        let store = Store::open(repo).await.unwrap();
        store.plans().create(plan.clone()).await.unwrap();
        store.works().create(work.clone()).await.unwrap();
        store.bundles().create(bundle.clone()).await.unwrap();
        store.close().await.unwrap();
        let on_disk = on_disk(repo);
        target.plan_id = plan.id;
        Self {
            target,
            branch,
            work,
            bundle,
            on_disk,
        }
    }

    /// The Plan is stalled over its records, and nothing else has happened. Returns the reason.
    async fn is_stalled(&self, daemon: &Daemon<Model>, model: &Model) -> String {
        wait_until("the Plan is stalled", async || {
            daemon.plan(&self.target.plan_id).await.status == PlanStatus::Stalled
        })
        .await;
        let store = &daemon.ctx.store;
        let bundle = store.bundles().get(&self.bundle.id).await.unwrap();
        let work = store.works().get(&self.work.id).await.unwrap();
        assert_eq!(serde_json::to_value(&bundle).unwrap(), json!(self.bundle));
        assert_eq!(serde_json::to_value(&work).unwrap(), json!(self.work));
        assert!(on_disk(self.target.dir.path()) == self.on_disk, "the records changed");
        // The Director of a daemon that starts can look once before the integrator has.
        let calls = model.calls_of_the_director();
        assert!(calls.len() <= 1, "{calls:#?}");
        daemon.plan(&self.target.plan_id).await.stalled_reason.unwrap()
    }
}

async fn revive(daemon: &Daemon<Model>, plan_id: &PlanId) {
    let params = json!({ "plan_id": plan_id.to_string(), "target_status": "active" });
    let answer = ask(daemon, MethodName::PlanOverride, params).await;
    assert!(answer.error.is_none(), "{:?}", answer.error);
}

async fn is_complete(daemon: &Daemon<Model>, plan_id: &PlanId) {
    wait_until("the Plan is complete", async || {
        let plan = daemon.plan(plan_id).await;
        assert_ne!(plan.status, PlanStatus::Stalled, "{:?}", plan.stalled_reason);
        plan.status == PlanStatus::Complete
    })
    .await;
}

async fn create_plan(daemon: &Daemon<Model>) -> PlanId {
    let answer = ask(daemon, MethodName::PlanCreate, json!({ "goal": "Add a VERSION.md" })).await;
    assert!(answer.error.is_none(), "{:?}", answer.error);
    let created: PlanCreateResult = serde_json::from_value(answer.result.unwrap()).unwrap();
    created.plan.id
}

async fn work_of(daemon: &Daemon<Model>, plan_id: &PlanId) -> Option<Work> {
    daemon.ctx.store.works().list_by_parent_id(plan_id).await.unwrap().pop()
}

// ---------- A new repo ----------

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_new_repo_goes_from_init_to_a_complete_plan_without_a_commit_by_hand() {
    let target = new_target();
    let repo = target.dir.path();
    assert_eq!(git(repo, &["status", "--porcelain"]), "");
    let config = "integrator:\n  validation-commands:\n    - \"test -f VERSION.md\"\n";
    std::fs::write(repo.join(".loopr/config.yml"), config).unwrap();
    let written: Config = serde_yaml::from_str(config).unwrap();
    assert!(written.integrator.require_validation);

    let model = Model::default();
    let daemon = target
        .start(&model, |config| {
            woken(config);
            config.integrator = written.integrator;
        })
        .await;
    let plan_id = create_plan(&daemon).await;
    is_complete(&daemon, &plan_id).await;

    let work = work_of(&daemon, &plan_id).await.unwrap();
    assert_eq!((work.status, work.attempt_count), (WorkStatus::Done, 1));
    let bundles = daemon.ctx.store.bundles().list_by_work_id(&work.id).await.unwrap();
    let runs = daemon.ctx.store.check_runs().list_by_bundle(&bundles[0].id).await;
    assert!(
        runs.unwrap()
            .iter()
            .any(|run| run.executor == Role::Integrator && run.passed())
    );
    let branch = daemon.plan(&plan_id).await.branch.unwrap();
    assert_eq!(git(repo, &["show", &format!("{branch}:VERSION.md")]), "v1");
    assert_eq!(git(repo, &["status", "--porcelain"]), "");
    assert_eq!(
        git(repo, &["rev-list", "--count", "main"]),
        "1",
        "nobody committed by hand"
    );
    daemon.stop().await;
}

// ---------- A Plan where git has the records ----------

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn records_in_the_branch_of_the_plan_stall_it_until_they_are_gone() {
    let case = Accepted::new(|repo, plan, _| {
        commit_records_on(repo, plan);
        None
    })
    .await;
    let model = Model::default();
    let daemon = case.target.start(&model, woken).await;
    let reason = case.is_stalled(&daemon, &model).await;
    assert!(
        reason.contains(&format!("The branch {} has loopr's records", case.branch)),
        "{reason}"
    );
    assert!(reason.contains("A new Plan can: first check out"), "{reason}");
    assert!(!reason.contains("plan override"), "{reason}");
    daemon.stop().await;

    // The next daemon queues the Bundle again, and so does a revival.
    let model = Model::default();
    let daemon = case.target.start(&model, woken).await;
    let before = daemon.plan(&case.target.plan_id).await.updated_at;
    revive(&daemon, &case.target.plan_id).await;
    wait_until("the Plan is stalled again", async || {
        let plan = daemon.plan(&case.target.plan_id).await;
        plan.status == PlanStatus::Stalled && plan.updated_at > before
    })
    .await;
    assert_eq!(case.is_stalled(&daemon, &model).await, reason);

    git(case.target.dir.path(), &["branch", "-f", &case.branch, "main"]);
    revive(&daemon, &case.target.plan_id).await;
    is_complete(&daemon, &case.target.plan_id).await;
    let bundle = daemon.ctx.store.bundles().get(&case.bundle.id).await.unwrap();
    assert_eq!(bundle.status, BundleStatus::Merged);
    daemon.stop().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn records_in_a_bundle_stall_the_plan() {
    let case = Accepted::new(|repo, _, own| Some(commit_records_on(repo, own))).await;
    let model = Model::default();
    let daemon = case.target.start(&model, woken).await;
    let reason = case.is_stalled(&daemon, &model).await;
    let named = format!("The branch {} changes loopr's records", case.bundle.branch_name);
    assert!(reason.contains(&named), "{reason}");
    daemon.stop().await;
}

/// The branch of the Plan moves between the check and the merge, here by a hook of the
/// target. Its new tip has no records, and the Bundle would bring them.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_bundle_that_is_refused_right_before_its_merge_is_merged_after_the_revival() {
    let case = Accepted::new(|repo, plan, own| {
        let with_records = commit_records_on(repo, plan);
        // The records leave git on the branch of the Plan. The one of the Bundle began before
        // that, so its tree has them and its change has not.
        let commit = |tree: &str, message: &str| git(repo, &["commit-tree", tree, "-p", &with_records, "-m", message]);
        let untracked = commit("main^{tree}", "no records here");
        git(repo, &["branch", "-f", plan, &untracked]);
        let entry = format!(
            "100644,{},VERSION.md",
            git(repo, &["rev-parse", &format!("{own}:VERSION.md")])
        );
        git(repo, &["read-tree", &with_records]);
        git(repo, &["update-index", "--add", "--cacheinfo", &entry]);
        let commit = commit(&git(repo, &["write-tree"]), "VERSION.md");
        git(repo, &["read-tree", "HEAD"]);
        git(repo, &["branch", "-f", own, &commit]);
        Some(commit)
    })
    .await;
    let repo = case.target.dir.path();
    let hook = repo.join(".git/hooks/post-checkout");
    std::fs::create_dir_all(hook.parent().unwrap()).unwrap();
    std::fs::write(&hook, "#!/bin/sh\nrm -- \"$0\"\ngit reset -q --hard main\n").unwrap();
    std::fs::set_permissions(&hook, std::fs::Permissions::from_mode(0o755)).unwrap();
    let tip = git(repo, &["rev-parse", &case.branch]);

    let model = Model::default();
    let daemon = case.target.start(&model, woken).await;
    wait_until("the Plan is stalled", async || {
        daemon.plan(&case.target.plan_id).await.status == PlanStatus::Stalled
    })
    .await;
    let reason = daemon.plan(&case.target.plan_id).await.stalled_reason.unwrap();
    assert!(reason.contains("changes loopr's records"), "{reason}");
    assert!(!hook.exists(), "the branch has moved");
    assert!(on_disk(repo)[0] == case.on_disk[0], "the records changed");
    let (bundles, works) = (daemon.ctx.store.bundles(), daemon.ctx.store.works());
    let bundle = bundles.get(&case.bundle.id).await.unwrap();
    assert_eq!(bundle.status, BundleStatus::Integrating);
    let work = works.get(&case.work.id).await.unwrap();
    assert_eq!(serde_json::to_value(&work).unwrap(), json!(case.work));

    git(repo, &["reset", "-q", "--hard", &tip]);
    revive(&daemon, &case.target.plan_id).await;
    is_complete(&daemon, &case.target.plan_id).await;
    let bundle = bundles.get(&case.bundle.id).await.unwrap();
    assert_eq!(bundle.status, BundleStatus::Merged);
    daemon.stop().await;
}

/// The integrator leaves the target on the branch of a Plan, where no new one can begin.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_advice_to_make_a_new_plan_holds() {
    let case = Accepted::new(|repo, _, own| Some(commit_records_on(repo, own))).await;
    let repo = case.target.dir.path();
    let model = Model::default();
    let daemon = case.target.start(&model, woken).await;
    let reason = case.is_stalled(&daemon, &model).await;
    git(repo, &["checkout", "-q", &case.branch]);
    let refused = ask(&daemon, MethodName::PlanCreate, json!({ "goal": "Add a VERSION.md" })).await;
    assert!(refused.error.is_some());

    assert!(
        reason.contains("first check out the branch that it shall start from"),
        "{reason}"
    );
    git(repo, &["checkout", "-q", "main"]);
    let plan_id = create_plan(&daemon).await;
    is_complete(&daemon, &plan_id).await;
    daemon.stop().await;
}

/// The user commits the records while the Plan runs, and then does what the reason says.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_commands_of_the_reason_let_the_plan_go_on() {
    let target = new_target();
    let repo = target.dir.path();
    let model = Model::default();
    model.paused.store(true, Ordering::Relaxed);
    let daemon = target.start(&model, woken).await;
    let plan_id = create_plan(&daemon).await;
    wait_until("the Work is begun", async || {
        let work = work_of(&daemon, &plan_id).await;
        work.is_some_and(|work| work.status == WorkStatus::InProgress)
    })
    .await;
    git(repo, &["add", "--force", TASKSTORE_SUBPATH]);
    git(repo, &["commit", "-q", "-m", "records"]);
    model.paused.store(false, Ordering::Relaxed);

    wait_until("the Plan is stalled", async || {
        daemon.plan(&plan_id).await.status == PlanStatus::Stalled
    })
    .await;
    let work = work_of(&daemon, &plan_id).await.unwrap();
    assert_eq!(
        (work.status, work.failed_attempts.len()),
        (WorkStatus::InReview, 0),
        "no attempt has failed"
    );
    let calls = model.calls_of_the_director();
    let last = calls.last().unwrap();
    assert!(
        last.contains(": Reviewed"),
        "asked after the Bundle was accepted:\n{last}"
    );

    let reason = daemon.plan(&plan_id).await.stalled_reason.unwrap();
    let commands: Vec<&str> = reason.lines().filter_map(|l| l.strip_prefix("    ")).collect();
    let (revival, in_git) = commands.split_last().unwrap();
    let on_target = format!("loopr -C {} plan override {plan_id} --to active", repo.display());
    assert_eq!(*revival, on_target);
    assert_eq!(in_git.len(), 2, "{reason}");
    for command in in_git {
        let ran = Command::new("sh").args(["-c", command]).output().unwrap();
        assert!(
            ran.status.success(),
            "{command}: {}",
            String::from_utf8_lossy(&ran.stderr)
        );
    }
    // As the user types it, in another folder.
    let sentinel = Sentinel::new(repo);
    let (elsewhere, data) = (TempDir::new().unwrap(), TempDir::new().unwrap());
    let bin = Path::new(env!("CARGO_BIN_EXE_loopr")).parent().unwrap();
    let path = format!("{}:{}", bin.display(), std::env::var("PATH").unwrap());
    let ran = Command::new("sh")
        .args(["-c", revival])
        .current_dir(elsewhere.path())
        .env("PATH", path)
        .env("XDG_DATA_HOME", data.path())
        .env("XDG_CONFIG_HOME", data.path())
        .output()
        .unwrap();
    assert!(ran.status.success(), "{}", String::from_utf8_lossy(&ran.stderr));
    drop(sentinel);
    is_complete(&daemon, &plan_id).await;
    assert_eq!(work_of(&daemon, &plan_id).await.unwrap().attempt_count, 1);
    daemon.stop().await;
}

// ---------- A daemon in the background that does not start ----------

/// A target whose daemon needs no validation command.
fn target_for_a_command() -> (TempDir, TempDir) {
    let (dir, data) = (new_target().dir, TempDir::new().unwrap());
    let config = "integrator:\n  require-validation: false\n";
    std::fs::write(dir.path().join(".loopr/config.yml"), config).unwrap();
    (dir, data)
}

fn fails(out: &Output) -> String {
    let text = String::from_utf8_lossy(&out.stderr).to_string();
    assert!(!out.status.success(), "{text}");
    text
}

#[test]
fn a_background_start_says_what_to_do_about_a_corrupt_row() {
    let (dir, data) = target_for_a_command();
    let repo = dir.path();
    let _stop = DaemonAutoStop::for_target(repo);
    let file = records(repo, "works.jsonl");
    std::fs::write(&file, "no json\n").unwrap();

    for start in [&["daemon", "start"][..], &["plan", "create", "x"]] {
        let text = fails(&loopr(repo, &data, start));
        assert!(text.contains("1 corrupt record(s)"), "{text}");
        assert!(
            text.contains("copy .loopr/taskstore/, then correct or remove"),
            "{text}"
        );
        assert!(!text.contains("checkout HEAD"), "{text}");
    }
    // The command that it names shows the file and the line.
    let log = loopr(repo, &data, &["logs", "tail"]);
    let log = String::from_utf8_lossy(&log.stdout).to_string();
    let row = log.lines().find(|l| l.contains("corrupt record skipped")).expect(&log);
    assert!(row.contains("works.jsonl") && row.contains("line"), "{row}");

    std::fs::write(&file, "").unwrap();
    let started = loopr(repo, &data, &["daemon", "start"]);
    assert!(started.status.success(), "{}", String::from_utf8_lossy(&started.stderr));
}

/// An older loopr has set the target up, and somebody has committed the records. Its
/// `pre-commit` needs `taskstore` on the PATH, or no commit is possible.
#[test]
fn a_background_start_refuses_tracked_records_and_its_commands_help() {
    let (dir, data) = target_for_a_command();
    let repo = dir.path();
    let _stop = DaemonAutoStop::for_target(repo);
    git(repo, &["add", "--force", TASKSTORE_SUBPATH]);
    git(repo, &["commit", "-q", "-m", "records"]);
    let old = taskstore::Store::open_at(repo.join(TASKSTORE_SUBPATH)).unwrap();
    old.install_git_hooks().unwrap();
    drop(old);

    let text = fails(&loopr(repo, &data, &["plan", "create", "x"]));
    assert!(text.contains("so loopr does not start."), "{text}");
    let commands: Vec<&str> = text.lines().filter(|l| l.starts_with("    git -C ")).collect();
    assert_eq!(commands.len(), 2, "{text}");
    for command in commands {
        let ran = Command::new("sh").args(["-c", command]).output().unwrap();
        assert!(
            ran.status.success(),
            "{command}: {}",
            String::from_utf8_lossy(&ran.stderr)
        );
    }
    let started = loopr(repo, &data, &["daemon", "start"]);
    assert!(started.status.success(), "{}", String::from_utf8_lossy(&started.stderr));
    assert!(!repo.join(".gitattributes").exists());
    assert_eq!(git(repo, &["status", "--porcelain"]), "");
}

/// What an older loopr left, in a target where only the daemon of this one runs.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_start_of_a_daemon_takes_the_old_setup_away_and_hides_the_records() {
    let dir = TempDir::new().unwrap();
    init_git_repo(dir.path());
    let old = taskstore::Store::open_at(dir.path().join(TASKSTORE_SUBPATH)).unwrap();
    old.install_git_hooks().unwrap();
    drop(old);
    let plan_id = PlanId::new();
    let target = Target { dir, plan_id };
    let daemon = target.start(&Model::default(), woken).await;
    let repo = target.dir.path();
    assert!(!repo.join(".git/hooks/pre-commit").exists());
    assert_eq!(git(repo, &["status", "--porcelain"]), "");
    daemon.stop().await;
}

/// For `loopr init` it is an error, and the daemon works all the same.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_setup_that_cannot_be_removed_stops_init_and_not_the_daemon() {
    let target = new_target();
    let repo = target.dir.path();
    // Nobody can read it, so it cannot be told whether it is ours.
    let hook = repo.join(".git/hooks/pre-commit");
    std::fs::create_dir_all(hook.parent().unwrap()).unwrap();
    std::fs::write(&hook, "taskstore sync").unwrap();
    std::fs::set_permissions(&hook, std::fs::Permissions::from_mode(0o000)).unwrap();
    let text = fails(&loopr(repo, &TempDir::new().unwrap(), &["init"]));
    assert!(text.contains("the old taskstore setup could not be removed"), "{text}");
    let daemon = target.start(&Model::default(), woken).await;
    daemon.stop().await;
}

/// An older daemon wrote the exclude file there, although there is no repo.
#[test]
fn a_target_without_a_repo_starts_also_after_an_older_daemon() {
    let (dir, data) = (TempDir::new().unwrap(), TempDir::new().unwrap());
    let repo = dir.path();
    let _stop = DaemonAutoStop::for_target(repo);
    std::fs::create_dir_all(repo.join(".loopr")).unwrap();
    std::fs::write(
        repo.join(".loopr/config.yml"),
        "integrator:\n  require-validation: false\n",
    )
    .unwrap();
    std::fs::create_dir_all(repo.join(".git/info")).unwrap();
    std::fs::write(repo.join(".git/info/exclude"), "# loopr-managed\n.loopr/worktrees/\n").unwrap();
    for args in [&["init"][..], &["daemon", "start"]] {
        let out = loopr(repo, &data, args);
        assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    }
}

#[test]
fn a_pattern_of_the_user_that_shows_the_records_is_a_warning() {
    let (dir, data) = target_for_a_command();
    let repo = dir.path();
    let _stop = DaemonAutoStop::for_target(repo);
    std::fs::write(repo.join(".gitignore"), "!.loopr/taskstore/\n").unwrap();
    let init = loopr(repo, &data, &["init"]);
    let text = String::from_utf8_lossy(&init.stdout);
    assert!(
        init.status.success() && text.contains("[warning] git-excludes: git does not ignore"),
        "{text}"
    );
    assert!(loopr(repo, &data, &["daemon", "start"]).status.success());
    let log = loopr(repo, &data, &["logs", "tail"]);
    let log = String::from_utf8_lossy(&log.stdout);
    assert!(log.contains("git does not ignore .loopr/taskstore/"), "{log}");
}
