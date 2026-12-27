//! What follows a finding of the final audit, in a real daemon: what blocks, the Work
//! that repairs it, the round after that, and the dismissal by the operator. The models
//! are scripted. The proofs, the merges and the sandbox are real.

#![allow(clippy::unwrap_used)]

mod common;

use std::collections::VecDeque;
use std::path::Path;
use std::process::Command;
use std::sync::{Arc, Mutex};

use domain::{
    Audit, AuditOutcome, Plan, PlanId, PlanStatus, ProofVerdict, ReviewerJob, Work, WorkStatus, own_plan_branch,
};
use ipc::{AuditDismissResult, DaemonEvent, MethodName, RecordResult, ShownPlan};
use llm::{CallContext, LlmClient, LlmError, Message, MessageContent, ToolCall, ToolSchema, Turn, Usage, asks};
use loopr::config::Config;
use loopr::daemon::DaemonHandle;
use loopr::transport::{ClientTimeouts, IpcClient};
use serde_json::{Value, json};
use store::Store;
use tempfile::TempDir;

use common::audited::{Daemon, Target, wait_until};
use common::codex::Codex;
use common::{init_git_repo, retry_order, test_trace_path};

const PLAN: &str = "## Goals\n\n- tool.sh prints a list\n- tool.sh prints a table\n\n\
                    ## Non-Goals\n\n- tool.sh never leaves a file behind\n";

const LIST: usize = 1;
const TABLE: usize = 2;
const NO_FILE: usize = 3;

/// The tool before the Plan, and as the Plan left it.
const BEFORE: &str = "echo list\n";
const MERGED: &str = "echo list\ntouch left-over\n";

/// A test that was there before. Only its text is read.
const OLD_TEST: &str = "#[test]\nfn it_prints_a_list() {}\n";

/// What a reviewer says when it looks at this sentence alone.
fn own(sentence: usize) -> String {
    format!("\n## [{sentence}] ")
}

/// What it is shown when it looks at the repair.
const REPAIR: &str = "# The last change";

fn finding(sentence: usize, defect: &str, script: &str) -> Value {
    json!({ "sentence": sentence, "defect": defect, "start_command": "bash tool.sh", "script": script, "files": [] })
}

/// Held before the Plan, and broken on its branch.
fn leaves_a_file() -> Value {
    let script = "cd \"$(mktemp -d)\" && bash \"$1/tool.sh\" > /dev/null; [ -z \"$(ls)\" ] || exit 10";
    finding(NO_FILE, "it leaves a file", script)
}

/// Broken before the Plan and after it.
fn no_table() -> Value {
    finding(
        TABLE,
        "there is no table",
        "bash \"$1/tool.sh\" | grep -q table || exit 10",
    )
}

// ---------- The models ----------

/// The files of one attempt. `None` deletes.
type Repair = Vec<(&'static str, Option<&'static str>)>;

/// Words of a first message, and what is reported in that conversation.
type Report = (String, Vec<Value>);

#[derive(Clone, Default)]
struct Models {
    /// What the auditors report: in the conversation whose first message has the words,
    /// each once. Nothing else is found.
    reports: Arc<Mutex<Vec<Report>>>,
    /// To the question whether the plan demands a finding, with the model that is asked.
    answers: Arc<Mutex<VecDeque<Value>>>,
    asked: Arc<Mutex<Vec<String>>>,
    repairs: Arc<Mutex<VecDeque<Repair>>>,
    /// How often the Director has accepted a Bundle.
    accepted: Arc<Mutex<u32>>,
    /// The first message of each conversation of an auditor.
    shown: Arc<Mutex<Vec<String>>>,
    /// An Implementer gets no reply while the test holds it.
    gate: Arc<tokio::sync::RwLock<()>>,
}

fn answer(finding: usize, answer: &str, quote: &str) -> Value {
    json!({ "answers": [{ "finding": finding, "answer": answer, "quote": quote, "why": "it says so" }] })
}

impl Models {
    fn new(reports: impl IntoIterator<Item = Report>) -> Self {
        let models = Self::default();
        models.reports.lock().unwrap().extend(reports);
        models
    }

    fn answering(self, answers: impl IntoIterator<Item = Value>) -> Self {
        self.answers.lock().unwrap().extend(answers);
        self
    }

    fn repairing(self, repairs: impl IntoIterator<Item = Repair>) -> Self {
        self.repairs.lock().unwrap().extend(repairs);
        self
    }

    fn assert_used_up(&self) {
        assert!(self.reports.lock().unwrap().is_empty(), "a report was not asked for");
        assert!(self.answers.lock().unwrap().is_empty(), "an answer was not asked for");
        assert!(self.repairs.lock().unwrap().is_empty(), "a repair was not asked for");
    }

    fn look(&self, first: &str) -> Vec<Value> {
        let mut reports = self.reports.lock().unwrap();
        match reports.iter().position(|(words, _)| first.contains(words)) {
            Some(at) => reports.remove(at).1,
            None => Vec::new(),
        }
    }

    fn direct(&self, state: &str) -> Value {
        let line = |mark: &str| state.lines().find(|l| l.starts_with("- **") && l.contains(mark));
        let id = |line: &str| line["- **".len()..].split("**").next().unwrap().to_string();
        if let Some(bundle) = line(": Reviewed") {
            *self.accepted.lock().unwrap() += 1;
            return json!({ "action": "accept_bundle", "bundle_id": id(bundle) });
        }
        match line("** (Blocked, attempt ") {
            Some(work) => retry_order(state, &id(work)),
            None => json!({ "action": "done", "summary": "waiting" }),
        }
    }
}

/// Accepts everything, and cites for a proof its check and else the first run.
fn accept(review: &str) -> String {
    let checks: Vec<&str> = review.lines().filter(|l| l.starts_with("### Check ")).collect();
    let criteria = review.lines().filter(|l| l.starts_with("- Criterion "));
    let evidence = (1..).zip(criteria).map(|(number, criterion)| {
        let proof = criterion
            .split_once("The proof of ")
            .and_then(|(_, c)| c.split(" exits 0").next());
        let check = proof.map(|proof| 1 + checks.iter().position(|c| c.contains(proof)).unwrap());
        let source = check.map_or(json!({ "run": 1 }), |number| json!({ "check": number }));
        json!({ "criterion": number, "sources": [source] })
    });
    json!({ "kind": "accept", "summary": "fine", "evidence": evidence.collect::<Vec<_>>() }).to_string()
}

fn texts(message: &Message) -> String {
    let texts = message.content.iter().filter_map(|block| match block {
        MessageContent::Text { text } => Some(text.as_str()),
        _ => None,
    });
    texts.collect::<Vec<_>>().join("\n")
}

impl LlmClient for Models {
    async fn complete_with_tool(
        &self,
        _: &str,
        _: &str,
        tool: ToolSchema,
        model: Option<&str>,
    ) -> Result<(ToolCall, Usage), LlmError> {
        assert_eq!(tool.name, "answer");
        self.asked.lock().unwrap().push(model.unwrap().to_string());
        let input = self.answers.lock().unwrap().pop_front().expect("one question too many");
        let call = ToolCall {
            tool_name: tool.name,
            input,
        };
        Ok((call, Usage::default()))
    }

    async fn complete_free(&self, _: &str, messages: &[Message], _: Option<&str>) -> Result<(String, Usage), LlmError> {
        let message = texts(messages.last().unwrap());
        let reply = match CallContext::current().role.as_deref() {
            Some("reviewer") => accept(&message),
            _ => json!([self.direct(&message)]).to_string(),
        };
        Ok((reply, Usage::default()))
    }

    async fn converse(
        &self,
        _: &str,
        messages: &[Message],
        _: &[ToolSchema],
        _: Option<&str>,
    ) -> Result<(Turn, Usage), LlmError> {
        let turn = if CallContext::current().role.as_deref() == Some("auditor") {
            if messages.len() == 1 {
                self.shown.lock().unwrap().push(texts(&messages[0]));
                asks([("bash", json!({ "version": "new", "command": "cat tool.sh" }))])
            } else {
                asks([("report", json!({ "findings": self.look(&texts(&messages[0])) }))])
            }
        } else {
            drop(self.gate.read().await);
            let repair = self.repairs.lock().unwrap().pop_front();
            let repair = repair.unwrap_or_else(|| panic!("one attempt too many: {:?}", messages.last()));
            let mut tools: Vec<(&str, Value)> = Vec::new();
            for (path, content) in &repair {
                tools.push(match content {
                    Some(content) => ("write", json!({ "path": path, "content": content })),
                    None => ("bash", json!({ "command": format!("rm {path}") })),
                });
            }
            tools.push(("bash", json!({ "command": "bash tool.sh" })));
            tools.push(("propose_bundle", json!({ "claims": ["it is repaired"] })));
            asks(tools)
        };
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

/// One target after its Plan: the branch has `MERGED`, and every Work is done.
struct Case {
    target: Target,
    branch: String,
}

impl Case {
    async fn new() -> Option<Self> {
        if !tools::detect_bwrap_functional() {
            eprintln!("skipped: bwrap is not functional on this host");
            return None;
        }
        let dir = TempDir::new().unwrap();
        let repo = dir.path();
        init_git_repo(repo);
        std::fs::write(repo.join(".git/info/exclude"), ".loopr/\n.taskstore/\n").unwrap();
        std::fs::create_dir(repo.join("tests")).unwrap();
        std::fs::write(repo.join("tests/old.rs"), OLD_TEST).unwrap();
        let commit = |content: &str| {
            std::fs::write(repo.join("tool.sh"), content).unwrap();
            git(repo, &["add", "-A"]);
            git(repo, &["commit", "-q", "-m", "tool"]);
            git(repo, &["rev-parse", "HEAD"])
        };
        let mut plan = Plan::new(PLAN.to_string());
        let branch = own_plan_branch(&plan.id);
        plan.base_commit = Some(commit(BEFORE));
        git(repo, &["checkout", "-q", "-b", &branch]);
        commit(MERGED);
        git(repo, &["checkout", "-q", "main"]);
        plan.branch = Some(branch.clone());
        plan.status = PlanStatus::Auditing;
        let plan_id = plan.id.clone();
        let work = |file: &str, owns: &[usize]| {
            let mut work = Work::new(plan_id.clone(), format!("Build {file}"));
            work.status = WorkStatus::Done;
            work.files = vec![file.to_string()];
            work.plan_requirements = owns.to_vec();
            work
        };
        let store = Store::open(repo).await.unwrap();
        for work in [work("tool.sh", &[LIST, TABLE, NO_FILE]), work("other.txt", &[])] {
            store.works().create(work).await.unwrap();
        }
        store.plans().create(plan).await.unwrap();
        store.close().await.unwrap();
        let target = Target { dir, plan_id };
        Some(Self { target, branch })
    }

    async fn start(&self, models: &Models) -> Daemon<Models> {
        self.start_with(models, |_| {}).await
    }

    async fn start_with(&self, models: &Models, customize: impl FnOnce(&mut Config)) -> Daemon<Models> {
        let customize = |config: &mut Config| {
            config.agents.director.poll_interval_secs = 0;
            config.agents.director.idle_interval_secs = 0;
            config.agents.director.max_iterations = u32::MAX;
            config.agents.director.needs_operator_grace_iters = u32::MAX;
            customize(config);
        };
        self.target.start(models, customize).await
    }

    fn repo(&self) -> &Path {
        self.target.dir.path()
    }

    fn plan_id(&self) -> &PlanId {
        &self.target.plan_id
    }

    /// A file on the branch of the Plan.
    fn merged(&self, file: &str) -> String {
        git(self.repo(), &["show", &format!("{}:{file}", self.branch)])
    }

    /// A commit of the operator on the branch of the Plan.
    fn commit_by_hand(&self, content: &str) {
        git(self.repo(), &["checkout", "-q", &self.branch]);
        std::fs::write(self.repo().join("tool.sh"), content).unwrap();
        git(self.repo(), &["commit", "-q", "-a", "-m", "by hand"]);
    }

    /// Once the Plan is `status`.
    async fn ends(&self, daemon: &Daemon<Models>, status: PlanStatus) -> Ended {
        wait_until(&format!("the Plan is {status}"), async || {
            daemon.plan(self.plan_id()).await.status == status
        })
        .await;
        let store = &daemon.ctx.store;
        let mut fixes = store.works().list_by_parent_id(self.plan_id()).await.unwrap();
        fixes.retain(|w| w.fixes_audit.is_some());
        Ended {
            reason: daemon.plan(self.plan_id()).await.stalled_reason.unwrap_or_default(),
            audits: store.audits().list_by_plan_id(self.plan_id()).await.unwrap(),
            fixes,
        }
    }

    async fn ask(&self, daemon: &Daemon<Models>, method: MethodName, params: Value) -> Result<Value, String> {
        let handle = DaemonHandle::from_context(&daemon.ctx);
        wait_until("the daemon answers", async || {
            tokio::net::UnixStream::connect(handle.socket_path()).await.is_ok()
        })
        .await;
        let mut client = IpcClient::connect(handle.socket_path(), ClientTimeouts::default())
            .await
            .unwrap();
        client.handshake(None).await.unwrap();
        let answer = client.request(method, params).await.unwrap().0;
        match answer.error {
            Some(e) => Err(e.message().to_string()),
            None => Ok(answer.result.unwrap()),
        }
    }

    /// `loopr show <plan-id>`.
    async fn show(&self, daemon: &Daemon<Models>) -> ShownPlan {
        let params = json!({ "id": self.plan_id().to_string() });
        let answer = self.ask(daemon, MethodName::RecordGet, params).await.unwrap();
        match serde_json::from_value(answer).unwrap() {
            RecordResult::Plan(plan) => plan,
            other => panic!("{other:?}"),
        }
    }

    /// The `summary.md` of the Plan or of a Work, once it has `words`.
    async fn summary(&self, kind: &str, id: &str, words: &str) -> String {
        let path = self.repo().join(format!(".loopr/records/{kind}/{id}/summary.md"));
        let read = || std::fs::read_to_string(&path).unwrap_or_default();
        wait_until(&format!("the summary has {words:?}"), async || read().contains(words)).await;
        read()
    }

    /// `loopr audit dismiss`.
    async fn dismiss(&self, daemon: &Daemon<Models>, audit: &Audit, finding: usize) -> AuditDismissResult {
        let params = json!({ "audit_id": audit.id.to_string(), "finding": finding, "reason": "the plan allows it" });
        let answer = self.ask(daemon, MethodName::AuditDismiss, params).await.unwrap();
        serde_json::from_value(answer).unwrap()
    }

    /// `loopr plan override --to active`.
    async fn revive(&self, daemon: &Daemon<Models>) {
        let params = json!({ "plan_id": self.plan_id().to_string(), "target_status": "active" });
        self.ask(daemon, MethodName::PlanOverride, params).await.unwrap();
    }
}

struct Ended {
    reason: String,
    audits: Vec<Audit>,
    fixes: Vec<Work>,
}

impl Ended {
    fn criteria(&self) -> Vec<&str> {
        let criteria = self.fixes[0].acceptance_criteria.iter();
        criteria.map(|c| c.text.as_str()).collect()
    }

    /// Of the finding in the last audit.
    fn verdict(&self, finding: usize) -> ProofVerdict {
        let findings = &self.audits.last().unwrap().findings;
        findings[finding - 1].proof.as_ref().unwrap().new.verdict()
    }
}

/// The repair without a test of its own.
fn repaired() -> Repair {
    vec![("tool.sh", Some(BEFORE))]
}

// ---------- What blocks, and its repair ----------

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_proven_defect_is_repaired_and_the_second_audit_is_clean() {
    let Some(case) = Case::new().await else { return };
    let models = Models::new([(own(NO_FILE), vec![leaves_a_file()])]).repairing([repaired()]);
    let daemon = case.start(&models).await;
    let ended = case.ends(&daemon, PlanStatus::Complete).await;
    models.assert_used_up();

    let [fix] = &ended.fixes[..] else {
        panic!("{:?}", ended.fixes)
    };
    assert_eq!((fix.status, fix.attempt_count), (WorkStatus::Done, 1));
    assert_eq!(fix.files, ["tests/", "tool.sh"], "the other Work owns none of it");
    assert!(*models.accepted.lock().unwrap() > 0, "a Director has accepted it");
    assert_eq!(case.merged("tool.sh"), BEFORE.trim());

    let [first, second] = &ended.audits[..] else {
        panic!("{:?}", ended.audits)
    };
    assert!(first.findings[0].blocking && first.findings[0].opinion.is_none());
    assert_eq!(second.follows.as_ref(), Some(&first.head_commit));
    // The stored proof came first, and holds now.
    let [again] = &second.findings[..] else {
        panic!("{:?}", second.findings)
    };
    assert_eq!((again.repeats.as_ref(), again.blocking), (Some(&first.id), false));
    assert_eq!(ended.verdict(1), ProofVerdict::Holds);
    let looks: Vec<Vec<ReviewerJob>> = second
        .sentences
        .iter()
        .map(|s| s.looks.iter().map(|l| l.job).collect())
        .collect();
    use ReviewerJob::{Fix, Sentences};
    assert_eq!(
        looks,
        [vec![Fix], vec![Fix], vec![Fix, Sentences]],
        "only one sentence was broken"
    );
    assert_eq!(second.outcome, Some(AuditOutcome::Reviewed));
    assert!(
        second.degraded.iter().all(|line| line.starts_with("round 1: ")),
        "{:?}",
        second.degraded
    );
    daemon.stop().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_missing_feature_blocks_after_a_yes_and_not_after_a_no() {
    let quote = "tool.sh prints a table";
    for (demanded, status) in [("yes", PlanStatus::Active), ("no", PlanStatus::Complete)] {
        let Some(case) = Case::new().await else { return };
        let models = Models::new([(own(TABLE), vec![no_table()])])
            .answering([answer(1, demanded, quote)])
            .repairing([vec![("tool.sh", Some("echo list\necho table\n"))]]);
        let held = models.gate.write().await;
        let daemon = case.start(&models).await;
        let ended = case.ends(&daemon, status).await;
        assert_eq!(
            *models.asked.lock().unwrap(),
            ["claude-sonnet-4-6"],
            "the audit has one reviewer"
        );
        let found = &ended.audits[0].findings[0];
        assert_eq!(found.blocking, demanded == "yes");
        let opinion = found.opinion.as_ref().unwrap();
        assert_eq!((opinion.demanded, opinion.quote.as_str()), (demanded == "yes", quote));
        assert_eq!(ended.fixes.len(), usize::from(demanded == "yes"));
        drop(held);
        if demanded == "yes" {
            let ended = case.ends(&daemon, PlanStatus::Complete).await;
            assert_eq!((ended.audits.len(), ended.verdict(1)), (2, ProofVerdict::Holds));
            models.assert_used_up();
        }
        daemon.stop().await;
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_finding_without_a_proof_never_blocks() {
    let Some(case) = Case::new().await else { return };
    let undecided = finding(NO_FILE, "it may leave a file", "exit 7");
    let mut without = finding(NO_FILE, "nobody can tell what a file is", "");
    without["start_command"] = json!("");
    // It gets the proof back once, and has no better one.
    let models = Models::new([
        (own(NO_FILE), vec![undecided.clone(), without]),
        (own(NO_FILE), vec![undecided]),
    ]);
    let daemon = case.start(&models).await;
    let ended = case.ends(&daemon, PlanStatus::Complete).await;
    models.assert_used_up();
    assert_eq!((ended.audits.len(), ended.fixes.len()), (1, 0));
    let [undecided, without] = &ended.audits[0].findings[..] else {
        panic!("{:?}", ended.audits[0].findings)
    };
    assert!(!undecided.blocking && !without.blocking);
    assert_eq!(ended.verdict(1), ProofVerdict::CouldNotTell);
    assert!(without.proof.is_none());
    let shown = case.show(&daemon).await;
    assert_eq!(shown.audits[0].only_recorded[1].why, "nobody gave a proof");
    daemon.stop().await;
}

/// Both reviewers found it, so both proofs have to hold.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn codex_confirms_what_opus_found_and_both_proofs_go_into_one_work() {
    let Some(case) = Case::new().await else { return };
    let say = |text: Value| {
        let text = json!(text.to_string()).to_string();
        format!(r#"printf '%s\n' '{{"type":"item.completed","item":{{"type":"agent_message","text":{text}}}}}'"#)
    };
    let mut same = leaves_a_file();
    same["script"] = json!("cd /tmp && bash $1/tool.sh > /dev/null; test ! -e left-over || exit 10");
    let codex = Codex::new(&format!(
        r#"echo '{{"type":"thread.started","thread_id":"t1"}}'
        echo '{{"type":"item.completed","item":{{"type":"command_execution","command":"ls","exit_code":0}}}}'
        case $question in
        *"Finding 2, about item [2]"*) {} ;;
        *"You audit the whole plan"*) {} ;;
        *"You audit the last change"*) {} ;;
        *) exit 9 ;;
        esac"#,
        say(answer(2, "yes", "tool.sh prints a table")),
        say(json!({ "findings": [same] })),
        say(json!({ "findings": [] })),
    ));
    let models = Models::new([(own(TABLE), vec![no_table()]), (own(NO_FILE), vec![leaves_a_file()])])
        .repairing([vec![("tool.sh", Some("echo list\necho table\n"))]]);
    let daemon = case.start_with(&models, |config| codex.configure(config)).await;
    let ended = case.ends(&daemon, PlanStatus::Complete).await;
    models.assert_used_up();
    assert!(models.asked.lock().unwrap().is_empty(), "codex has answered");
    let first = &ended.audits[0];
    let found: Vec<_> = first
        .findings
        .iter()
        .map(|f| (f.found_by.as_deref().unwrap(), f.blocking))
        .collect();
    let opus = "claude-opus-4-7";
    assert_eq!(found, [("codex", true), (opus, true), (opus, true)]);
    assert_eq!(first.findings[1].opinion.as_ref().unwrap().by, "codex");
    assert!(first.degraded.is_empty(), "{:?}", first.degraded);
    assert_eq!((ended.fixes.len(), ended.criteria().len()), (1, 6));
    let second = &ended.audits[1];
    assert!(second.degraded.is_empty(), "{:?}", second.degraded);
    assert_eq!(
        (second.reviewers[0].model.as_str(), second.reviewers[0].job),
        ("codex", ReviewerJob::Fix)
    );
    daemon.stop().await;
}

// ---------- What a person sees ----------

/// The events so far, by name.
fn received(events: &mut tokio::sync::broadcast::Receiver<DaemonEvent>, name: &str) -> Vec<Value> {
    let mut all = Vec::new();
    while let Ok(event) = events.try_recv() {
        all.push(event);
    }
    all.retain(|event| event.event == name);
    all.into_iter().map(|event| event.data).collect()
}

/// One round that blocks, its repair, and a round that passes.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn both_rounds_are_shown_with_the_same_numbers_everywhere() {
    let Some(case) = Case::new().await else { return };
    let models = Models::new([(own(NO_FILE), vec![leaves_a_file()])]).repairing([repaired()]);
    let checked = |config: &mut Config| {
        config.agents.reviewer.check_commands = vec!["test -e tool.sh".to_string()];
        config.integrator.validation_commands = vec!["grep -q list tool.sh".to_string()];
    };
    let daemon = case.start_with(&models, checked).await;
    let mut started = daemon.ctx.events.subscribe();
    let (mut ends, mut terminal) = (daemon.ctx.events.subscribe(), daemon.ctx.events.subscribe());
    let ended = case.ends(&daemon, PlanStatus::Complete).await;
    let (first, fix) = (&ended.audits[0].id, &ended.fixes[0].id);
    let blocked = "BLOCKED by 1 finding. DEGRADED, which is less than a full audit, for 1 reason";
    let passed = "PASSED. DEGRADED, which is less than a full audit, for 1 reason";

    let shown = case.show(&daemon).await;
    let [last, before] = &shown.audits[..] else {
        panic!("{:?}", shown.audits)
    };
    assert_eq!((last.verdict.as_str(), before.verdict.as_str()), (passed, blocked));
    assert_eq!((last.repaired[0].number, before.blocking[0].number), (1, 1));
    assert_eq!(
        before.blocking[0].breaks.as_deref(),
        Some("[3] tool.sh never leaves a file behind")
    );
    assert_eq!(before.repaired_by.as_ref(), Some(fix));
    assert_eq!(last.green_checks, ["test -e tool.sh", "grep -q list tool.sh"]);

    let summary = case
        .summary("plans", case.plan_id().as_ref(), "**Status:** Complete")
        .await;
    let top = format!("**Status:** Complete\n**Final audit:** {passed}\n");
    assert!(summary.contains(&top), "{summary}");
    assert!(
        summary.contains("### Repaired\n- **Finding 1:** it leaves a file\n"),
        "{summary}"
    );
    let work = case.summary("works", fix.as_ref(), "**Status:** Done").await;
    assert!(
        work.contains(&format!("**Repairs:** what the final audit `{first}` found.")),
        "{work}"
    );

    let mut last_words = Vec::new();
    while last_words.is_empty() {
        let event = tokio::time::timeout(std::time::Duration::from_secs(20), terminal.recv()).await;
        let event = event.expect("the end of the Plan is an event").unwrap();
        last_words.extend((event.event == "plan.terminal").then_some(event.data));
    }
    assert_eq!(last_words[0]["final_audit"], passed);
    let begun = received(&mut started, "audit.started");
    assert!(begun.iter().any(|e| e["round"] == 2), "{begun:?}");
    let ends = received(&mut ends, "audit.ended");
    let verdicts: Vec<&str> = ends.iter().map(|e| e["verdict"].as_str().unwrap()).collect();
    assert_eq!(verdicts, [blocked, passed]);
    assert_eq!(ends[0]["blocking"], json!(["[1] it leaves a file"]));
    assert_eq!(ends[0]["audit_id"], json!(first.to_string()));

    daemon.stop().await;
    let trace = std::fs::read_to_string(test_trace_path(case.repo())).unwrap();
    let lines = trace.lines().map(|line| serde_json::from_str::<Value>(line).unwrap());
    let lines: Vec<Value> = lines.filter(|line| line["role"] == "auditor").collect();
    let of_kind = |kind: &'static str| {
        lines
            .iter()
            .filter(move |line| line["kind"] == kind)
            .map(|l| &l["data"])
    };
    let checks: Vec<&str> = of_kind("check").map(|d| d["command"].as_str().unwrap()).collect();
    let once = ["test -e tool.sh", "grep -q list tool.sh"];
    assert_eq!(checks, [once, once].concat(), "both kinds, in both rounds");
    let stages: Vec<_> = of_kind("stage").filter(|d| d["event"] == "output").collect();
    assert_eq!(stages.len(), 2);
    assert_eq!(stages[0]["output"]["audit"]["verdict"], blocked);
    assert_eq!(stages[0]["output"]["audit"]["blocking"][0]["number"], 1);
}

// ---------- A repair that is none ----------

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_repair_that_deletes_an_old_test_is_sent_back() {
    let Some(case) = Case::new().await else { return };
    let models = Models::new([(own(NO_FILE), vec![leaves_a_file()])]).repairing([
        vec![("tool.sh", Some(BEFORE)), ("tests/old.rs", None)],
        vec![("tool.sh", Some(BEFORE)), ("tests/old.rs", Some(OLD_TEST))],
    ]);
    let daemon = case.start(&models).await;
    let ended = case.ends(&daemon, PlanStatus::Complete).await;
    models.assert_used_up();
    let [failed] = &ended.fixes[0].failed_attempts[..] else {
        panic!("{:?}", ended.fixes[0].failed_attempts)
    };
    assert!(
        failed.reason.contains("gone: tests/old.rs: it_prints_a_list"),
        "{}",
        failed.reason
    );
    assert_eq!(case.merged("tests/old.rs"), OLD_TEST.trim());
    daemon.stop().await;
}

/// The Reviewer accepts everything here. The proofs do not.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_repair_of_nothing_or_of_one_defect_out_of_two_is_sent_back() {
    let Some(case) = Case::new().await else { return };
    let both = vec![leaves_a_file(), no_table()];
    let models = Models::new([(own(NO_FILE), both)])
        .answering([answer(2, "yes", "tool.sh prints a table")])
        .repairing([
            vec![("tool.sh", Some("echo list\ntouch left-over\n# better\n"))],
            vec![("tool.sh", Some(BEFORE))],
            vec![("tool.sh", Some("echo list\necho table\n"))],
        ]);
    let daemon = case.start(&models).await;
    let ended = case.ends(&daemon, PlanStatus::Complete).await;
    models.assert_used_up();
    let failed = &ended.fixes[0].failed_attempts;
    assert_eq!(failed.len(), 2);
    let named = |at: usize, finding: usize| {
        let name = format!(
            "proof of finding {finding} of audit {}` failed with exit code 10",
            ended.audits[0].id
        );
        failed[at].reason.contains(&name)
    };
    assert!(named(0, 1) && named(0, 2), "{}", failed[0].reason);
    assert!(!named(1, 1) && named(1, 2), "{}", failed[1].reason);
    daemon.stop().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_repair_that_breaks_another_goal_is_found_in_the_second_round() {
    let Some(case) = Case::new().await else { return };
    let no_list = finding(
        LIST,
        "the list is gone",
        "bash \"$1/tool.sh\" | grep -qx list || exit 10",
    );
    let models = Models::new([
        (own(NO_FILE), vec![leaves_a_file()]),
        (REPAIR.to_string(), vec![no_list]),
    ])
    .repairing([vec![("tool.sh", Some("echo listless\n"))]]);
    let daemon = case.start(&models).await;
    let ended = case.ends(&daemon, PlanStatus::Stalled).await;
    models.assert_used_up();
    let [first, second] = &ended.audits[..] else {
        panic!("{:?}", ended.audits)
    };
    assert_eq!(
        second.findings.iter().map(|f| f.blocking).collect::<Vec<_>>(),
        [false, true]
    );
    assert!(
        ended.reason.contains("still open:\n- [2] the list is gone\n"),
        "{}",
        ended.reason
    );
    let before = format!("The commit before the last fix is {}", first.head_commit);
    assert!(ended.reason.ends_with(&before), "{}", ended.reason);
    assert_eq!(ended.fixes.len(), 1, "no round is left for another one");
    daemon.stop().await;
}

/// The repair fits the script and not the sentence, and the last round finds that.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_same_defect_after_the_last_round_stalls_until_it_is_dismissed() {
    let Some(case) = Case::new().await else { return };
    let with_an_input = finding(
        NO_FILE,
        "with an input, it still leaves a file",
        "cd \"$(mktemp -d)\" && bash \"$1/tool.sh\" x > /dev/null; [ -z \"$(ls)\" ] || exit 10",
    );
    let models = Models::new([
        (own(NO_FILE), vec![leaves_a_file()]),
        (own(NO_FILE), vec![with_an_input]),
    ])
    .repairing([vec![(
        "tool.sh",
        Some("echo list\nif [ -n \"$1\" ]; then touch left-over; fi\n"),
    )]]);
    let daemon = case.start(&models).await;
    let ended = case.ends(&daemon, PlanStatus::Stalled).await;
    models.assert_used_up();
    assert!(
        ended.reason.contains("\n- [2] with an input, it still leaves a file\n"),
        "{}",
        ended.reason
    );
    assert!(
        !ended.reason.contains("- [1]"),
        "the first proof holds: {}",
        ended.reason
    );

    // A revival alone changes nothing.
    case.revive(&daemon).await;
    let again = case.ends(&daemon, PlanStatus::Stalled).await;
    assert_eq!(
        (again.reason, again.audits.len(), again.fixes.len()),
        (ended.reason, 2, 1)
    );

    let last = &again.audits[1];
    let said = case.dismiss(&daemon, last, 2).await;
    assert_eq!((said.reason.as_str(), said.still_open.len()), ("the plan allows it", 0));
    assert!(said.next.contains("--to active"), "{}", said.next);
    let plan_id = case.plan_id().to_string();
    let summary = case.summary("plans", &plan_id, "### Dismissed by the operator\n").await;
    assert!(summary.contains("the operator says: the plan allows it\n"), "{summary}");
    assert!(
        !summary.contains("To overrule it"),
        "nothing is open any more: {summary}"
    );
    case.revive(&daemon).await;
    let ended = case.ends(&daemon, PlanStatus::Complete).await;
    assert_eq!(ended.audits.len(), 2, "the branch has not moved");
    assert_eq!(
        ended.audits[1].findings[1].dismissed.as_deref(),
        Some("the plan allows it")
    );
    daemon.stop().await;
}

/// The operator dismisses a finding and commits something. The next round knows it.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_dismissal_holds_in_the_next_round() {
    let Some(case) = Case::new().await else { return };
    let models = Models::new([(own(NO_FILE), vec![leaves_a_file()])]);
    let one_round = |config: &mut Config| config.audit.max_rounds = 1;
    let daemon = case.start_with(&models, one_round).await;
    let ended = case.ends(&daemon, PlanStatus::Stalled).await;
    case.dismiss(&daemon, &ended.audits[0], 1).await;
    case.commit_by_hand("echo list\ntouch left-over\necho more\n");
    case.revive(&daemon).await;
    let ended = case.ends(&daemon, PlanStatus::Complete).await;
    let again = &ended.audits[1].findings[0];
    assert_eq!(ended.verdict(1), ProofVerdict::Broken, "it is still there");
    assert_eq!(again.dismissed.as_deref(), Some("the plan allows it"));
    let shown = models.shown.lock().unwrap().pop().unwrap();
    let told = "Do not report them again:\n\n- [3] it leaves a file (the reason: the plan allows it)\n";
    assert!(shown.contains(REPAIR) && shown.contains(told), "{shown}");
    daemon.stop().await;
}

/// The Work is there already. Its review neither runs the proof nor says that it holds.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_finding_that_is_dismissed_during_its_repair_is_overruled_in_the_review() {
    let Some(case) = Case::new().await else { return };
    let models = Models::new([(own(NO_FILE), vec![leaves_a_file()])])
        .repairing([vec![("tool.sh", Some("echo list\ntouch left-over\n# as before\n"))]]);
    let held = models.gate.write().await;
    let daemon = case.start(&models).await;
    let before = case.ends(&daemon, PlanStatus::Active).await;
    let said = case.dismiss(&daemon, &before.audits[0], 1).await;
    assert!(said.next.contains("does not run this proof any more"), "{}", said.next);
    drop(held);
    let ended = case.ends(&daemon, PlanStatus::Complete).await;
    models.assert_used_up();
    assert_eq!(ended.fixes[0].status, WorkStatus::Done);
    let bundles = daemon
        .ctx
        .store
        .bundles()
        .list_by_work_id(&ended.fixes[0].id)
        .await
        .unwrap();
    let runs = daemon
        .ctx
        .store
        .check_runs()
        .list_by_bundle(&bundles[0].id)
        .await
        .unwrap();
    let [proof] = &runs[..] else { panic!("{runs:?}") };
    assert_eq!(
        (proof.exit_code, proof.overruled.as_deref()),
        (-1, Some("the plan allows it"))
    );
    assert_eq!(
        ended.verdict(1),
        ProofVerdict::Broken,
        "the next round shows it as it is"
    );
    daemon.stop().await;
}

// ---------- What stalls instead of a repair ----------

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_repair_that_needs_a_file_of_nobody_is_left_to_the_operator() {
    let Some(case) = Case::new().await else { return };
    let mut found = leaves_a_file();
    found["files"] = json!(["tool.sh", "lib/files.sh"]);
    let models = Models::new([(own(NO_FILE), vec![found])]);
    let daemon = case.start(&models).await;
    let ended = case.ends(&daemon, PlanStatus::Stalled).await;
    assert!(ended.fixes.is_empty());
    assert!(
        ended
            .reason
            .contains("no Work of this Plan had:\n- lib/files.sh (finding 1)"),
        "{}",
        ended.reason
    );

    case.commit_by_hand(BEFORE);
    case.revive(&daemon).await;
    let ended = case.ends(&daemon, PlanStatus::Complete).await;
    assert_eq!((ended.audits.len(), ended.fixes.len()), (2, 0));
    assert_eq!(ended.verdict(1), ProofVerdict::Holds);
    daemon.stop().await;
}

/// Neither dropped nor taken for confirmed.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_finding_that_nobody_can_judge_stalls_the_plan() {
    let Some(case) = Case::new().await else { return };
    let models = Models::new([(own(TABLE), vec![no_table()])]).answering([
        answer(1, "yes", "the tool has to print a table"),
        answer(1, "yes", ""),
        answer(1, "yes", "tables are nice to have"),
        json!({ "answers": "yes" }),
    ]);
    let daemon = case.start(&models).await;
    let ended = case.ends(&daemon, PlanStatus::Stalled).await;
    assert!(ended.audits[0].outcome.is_none() && ended.fixes.is_empty());
    assert!(
        ended
            .reason
            .contains("- [1] there is no table\nWho was asked:\n- claude-sonnet-4-6: its answers do not count"),
        "{}",
        ended.reason
    );
    // It is asked again, and nobody looks at the branch a second time.
    case.revive(&daemon).await;
    wait_until("it was asked again", async || models.answers.lock().unwrap().is_empty()).await;
    let ended = case.ends(&daemon, PlanStatus::Stalled).await;
    case.dismiss(&daemon, &ended.audits[0], 1).await;
    case.revive(&daemon).await;
    let ended = case.ends(&daemon, PlanStatus::Complete).await;
    models.assert_used_up();
    assert_eq!((ended.audits.len(), ended.fixes.len()), (1, 0));
    daemon.stop().await;
}

/// The Plan waits for a word about finding 1 when somebody commits something else. The
/// next look does not find the defect again.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_finding_that_waits_for_an_answer_survives_a_commit() {
    let Some(case) = Case::new().await else { return };
    let nonsense = || json!({ "answers": "yes" });
    let models = Models::new([(own(TABLE), vec![no_table()])])
        .answering([nonsense(), nonsense(), answer(1, "yes", "tool.sh prints a table")])
        .repairing([vec![("tool.sh", Some("echo list\necho table\n"))]]);
    let daemon = case.start(&models).await;
    let stalled = case.ends(&daemon, PlanStatus::Stalled).await;
    case.commit_by_hand("echo list\necho more\n");
    case.revive(&daemon).await;
    let ended = case.ends(&daemon, PlanStatus::Complete).await;
    models.assert_used_up();
    let first = &ended.audits[0];
    assert_eq!((&first.id, ended.audits.len()), (&stalled.audits[0].id, 2));
    let [found] = &first.findings[..] else {
        panic!("{:?}", first.findings)
    };
    assert_eq!(found.broken_on.as_ref(), Some(&stalled.audits[0].head_commit));
    assert_eq!(found.proof.as_ref().unwrap().new.verdict(), ProofVerdict::Broken);
    assert!(found.blocking && ended.criteria()[0].contains("proof of finding 1 of audit"));
    assert_eq!(ended.verdict(1), ProofVerdict::Holds);
    assert_eq!(ended.audits[1].findings[0].repeats_finding, Some(1));
    daemon.stop().await;
}

/// Without the money for the question the finding is neither dropped nor confirmed.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_question_that_nobody_can_pay_waits_for_a_higher_limit() {
    let Some(case) = Case::new().await else { return };
    let models = Models::new([(own(TABLE), vec![no_table()])]).answering([answer(1, "no", "tool.sh prints a table")]);
    let limit = |dollars: f64| move |config: &mut Config| config.audit.replacement_cost_usd = dollars;
    let daemon = case.start_with(&models, limit(0.01)).await;
    let ended = case.ends(&daemon, PlanStatus::Stalled).await;
    assert!(ended.audits[0].outcome.is_none() && models.asked.lock().unwrap().is_empty());
    assert!(
        ended
            .reason
            .contains("- [1] there is no table\nWho was asked:\n- claude-sonnet-4-6: its money ran out")
            && ended
                .reason
                .contains("raise `audit.max-cost-usd`, or `audit.replacement-cost-usd`"),
        "{}",
        ended.reason
    );
    daemon.stop().await;
    case.target.revive().await;
    let daemon = case.start_with(&models, limit(1.0)).await;
    let ended = case.ends(&daemon, PlanStatus::Complete).await;
    models.assert_used_up();
    assert_eq!(ended.audits.len(), 1);
    daemon.stop().await;
}

// ---------- The configured checks ----------

const CHECK: &str = "! grep -q left-over tool.sh || { echo 'it leaves a file'; exit 3; }";

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_red_check_on_the_merged_branch_blocks_like_a_finding() {
    let Some(case) = Case::new().await else { return };
    let models = Models::new([]).repairing([repaired()]);
    let red = |config: &mut Config| config.integrator.validation_commands = vec![CHECK.to_string()];
    let held = models.gate.write().await;
    let daemon = case.start_with(&models, red).await;
    let ended = case.ends(&daemon, PlanStatus::Active).await;
    let [check] = &ended.audits[0].checks[..] else {
        panic!("{:?}", ended.audits[0].checks)
    };
    assert_eq!((check.exit_code, check.output.trim()), (3, "it leaves a file"));
    assert!(ended.audits[0].findings.is_empty());
    assert_eq!(ended.criteria(), [format!("`{CHECK}` exits 0.")]);
    let params = json!({ "audit_id": ended.audits[0].id.to_string(), "finding": 1, "reason": "no" });
    let refused = case.ask(&daemon, MethodName::AuditDismiss, params).await.unwrap_err();
    assert!(refused.contains("has no finding 1"), "{refused}");
    drop(held);
    let ended = case.ends(&daemon, PlanStatus::Complete).await;
    assert_eq!(ended.audits[1].checks[0].exit_code, 0);
    assert!(
        !case
            .repo()
            .join(".loopr/worktrees")
            .join(format!("{}-review", ended.audits[1].id))
            .exists()
    );
    daemon.stop().await;
}

/// A check that is red by accident. Only the operator can have it run again, all of them
/// have to pass then, and a finding stays open.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_revival_after_the_last_round_runs_the_checks_once_more() {
    for findings in [Vec::new(), vec![leaves_a_file()]] {
        let Some(case) = Case::new().await else { return };
        let has_finding = !findings.is_empty();
        let models = Models::new([(own(NO_FILE), findings)]);
        let outside = TempDir::new().unwrap();
        let (log, ready) = (outside.path().join("log"), outside.path().join("ready"));
        let flaky = format!("echo ran >> {}; test -e {} || exit 3", log.display(), ready.display());
        let checked = |config: &mut Config| {
            config.audit.max_rounds = 1;
            config.integrator.validation_commands = vec![flaky.clone(), "true".to_string()];
        };
        let runs = || std::fs::read_to_string(&log).unwrap().lines().count();
        let daemon = case.start_with(&models, checked).await;
        let ended = case.ends(&daemon, PlanStatus::Stalled).await;
        assert!(
            ended.reason.contains("ended with exit 3. It cannot be overruled"),
            "{}",
            ended.reason
        );
        assert_eq!(runs(), 1);
        // A restart is no revival.
        daemon.stop().await;
        std::fs::write(&ready, "").unwrap();
        let daemon = case.start_with(&models, checked).await;
        assert_eq!(daemon.plan(case.plan_id()).await.status, PlanStatus::Stalled);
        assert_eq!(runs(), 1);

        std::fs::remove_file(&ready).unwrap();
        case.revive(&daemon).await;
        wait_until("they ran again", async || runs() == 2).await;
        case.ends(&daemon, PlanStatus::Stalled).await;
        std::fs::write(&ready, "").unwrap();
        let looks = models.shown.lock().unwrap().len();
        case.revive(&daemon).await;
        wait_until("they ran once more", async || runs() == 3).await;
        let status = if has_finding { PlanStatus::Stalled } else { PlanStatus::Complete };
        let ended = case.ends(&daemon, status).await;
        assert_eq!(models.shown.lock().unwrap().len(), looks, "no model is asked");
        let [audit] = &ended.audits[..] else {
            panic!("{:?}", ended.audits)
        };
        assert_eq!(audit.checks.iter().map(|c| c.exit_code).collect::<Vec<_>>(), [0, 0]);
        assert_eq!(
            audit.earlier_checks.iter().map(|c| c.exit_code).collect::<Vec<_>>(),
            [3, 0, 3, 0]
        );
        let shown = &case.show(&daemon).await.audits[0];
        assert!(
            shown.earlier_checks[0].ends_with("exit 3") && shown.verdict.contains("DEGRADED"),
            "{shown:?}"
        );
        assert!(
            shown
                .degraded
                .iter()
                .any(|line| line.contains("passed when it ran again")),
            "{shown:?}"
        );
        if has_finding {
            assert!(
                ended.reason.contains("- [1] it leaves a file") && !ended.reason.contains("exit 3"),
                "{}",
                ended.reason
            );
        }
        daemon.stop().await;
    }
}

/// Nobody can repair that in the code. The audit goes on when the operator has.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_check_that_cannot_run_stalls_the_plan() {
    let Some(case) = Case::new().await else { return };
    let models = Models::default();
    for (command, of_reviews) in [("no-such-program --all", true), ("no-such-program --all", false)] {
        let customize = |config: &mut Config| match of_reviews {
            true => config.agents.reviewer.check_commands = vec![command.to_string()],
            false => config.integrator.validation_commands = vec![command.to_string()],
        };
        let daemon = case.start_with(&models, customize).await;
        let ended = case.ends(&daemon, PlanStatus::Stalled).await;
        assert!(
            ended.reason.contains("could not run on the merged branch"),
            "{}",
            ended.reason
        );
        assert!(ended.reason.contains("`no-such-program --all`: "), "{}", ended.reason);
        assert!(ended.audits[0].outcome.is_none() && ended.fixes.is_empty());
        daemon.stop().await;
        case.target.revive().await;
    }
    let daemon = case.start(&models).await;
    let ended = case.ends(&daemon, PlanStatus::Complete).await;
    assert_eq!(ended.audits.len(), 1);
    daemon.stop().await;
}

// ---------- A restart ----------

/// The daemon ends while the Work is built. One Work and two audits come out of it.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_restart_during_the_repair_goes_on_with_the_same_work() {
    let Some(case) = Case::new().await else { return };
    let models = Models::new([(own(NO_FILE), vec![leaves_a_file()])]).repairing([repaired()]);
    let held = models.gate.write().await;
    let daemon = case.start(&models).await;
    let before = case.ends(&daemon, PlanStatus::Active).await;
    wait_until("the Work has begun", async || {
        let work = daemon.ctx.store.works().get(&before.fixes[0].id).await.unwrap();
        work.status == WorkStatus::InProgress
    })
    .await;
    // The daemon waits for its Implementer, and starts no review after it.
    let release = async {
        tokio::time::sleep(std::time::Duration::from_millis(200)).await;
        drop(held);
    };
    tokio::join!(daemon.stop(), release);
    let daemon = case.start(&models).await;
    let ended = case.ends(&daemon, PlanStatus::Complete).await;
    models.assert_used_up();
    assert_eq!((ended.fixes.len(), ended.audits.len()), (1, 2));
    assert_eq!(ended.fixes[0].id, before.fixes[0].id);
    daemon.stop().await;
}
