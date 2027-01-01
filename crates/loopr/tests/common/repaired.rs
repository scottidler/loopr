//! One target after its Plan, a daemon that audits and repairs it, and its scripted
//! models. The proofs, the merges and the sandbox are real.

use std::collections::VecDeque;
use std::path::Path;
use std::process::Command;
use std::sync::{Arc, Mutex};

use domain::{Audit, Plan, PlanId, PlanStatus, ProofVerdict, Work, WorkStatus, own_plan_branch};
use ipc::{AuditDismissResult, MethodName, RecordResult, ShownPlan};
use llm::{CallContext, LlmClient, LlmError, Message, MessageContent, ToolCall, ToolSchema, Turn, Usage, asks};
use loopr::config::Config;
use loopr::daemon::DaemonHandle;
use loopr::transport::{ClientTimeouts, IpcClient};
use serde_json::{Value, json};
use store::Store;
use tempfile::TempDir;

use super::audited::{Daemon, Target, wait_until};
use super::{init_git_repo, retry_order};

pub const PLAN: &str = "## Goals\n\n- tool.sh prints a list\n- tool.sh prints a table\n\n\
                    ## Non-Goals\n\n- tool.sh never leaves a file behind\n";

pub const LIST: usize = 1;
pub const TABLE: usize = 2;
pub const NO_FILE: usize = 3;

/// The tool before the Plan, and as the Plan left it.
pub const BEFORE: &str = "echo list\n";
pub const MERGED: &str = "echo list\ntouch left-over\n";

/// A test that was there before. Only its text is read.
pub const OLD_TEST: &str = "#[test]\nfn it_prints_a_list() {}\n";

/// What a reviewer says when it looks at this sentence alone.
pub fn own(sentence: usize) -> String {
    format!("\n## [{sentence}] ")
}

/// What it is shown when it looks at the repair.
pub const REPAIR: &str = "# The last change";

pub fn finding(sentence: usize, defect: &str, script: &str) -> Value {
    json!({ "sentence": sentence, "defect": defect, "start_command": "bash tool.sh", "script": script, "files": [] })
}

/// Held before the Plan, and broken on its branch.
pub fn leaves_a_file() -> Value {
    let script = "cd \"$(mktemp -d)\" && bash \"$1/tool.sh\" > /dev/null; [ -z \"$(ls)\" ] || exit 10";
    finding(NO_FILE, "it leaves a file", script)
}

/// Broken before the Plan and after it.
pub fn no_table() -> Value {
    finding(
        TABLE,
        "there is no table",
        "bash \"$1/tool.sh\" | grep -q table || exit 10",
    )
}

// ---------- The models ----------

/// The files of one attempt. `None` deletes.
pub type Repair = Vec<(&'static str, Option<&'static str>)>;

pub enum Attempt {
    Proposes(Repair),
    /// It calls `need_help`.
    AsksForHelp,
}

impl From<Repair> for Attempt {
    fn from(repair: Repair) -> Self {
        Self::Proposes(repair)
    }
}

/// Output tokens of each answer of the Director about a failed repair, and what they cost
/// with Opus 5.6 in millionths of a dollar.
pub const DIRECTION_TOKENS: u64 = 4_000;
pub const DIRECTION_MICROS: u64 = 80_000;

pub type Meanwhile = Box<dyn FnOnce() + Send>;

/// Words of a first message, and what is reported in that conversation.
pub type Report = (String, Vec<Value>);

#[derive(Clone, Default)]
pub struct Models {
    /// What the auditors report: in the conversation whose first message has the words,
    /// each once. Nothing else is found.
    pub reports: Arc<Mutex<Vec<Report>>>,
    /// To the question whether the plan demands a finding, with the model that is asked.
    pub answers: Arc<Mutex<VecDeque<Value>>>,
    pub asked: Arc<Mutex<Vec<String>>>,
    pub repairs: Arc<Mutex<VecDeque<Attempt>>>,
    /// What the Director says after a repair that failed.
    pub directions: Arc<Mutex<VecDeque<Value>>>,
    /// What it was told, once per question.
    pub directed: Arc<Mutex<Vec<String>>>,
    /// Happens while it thinks about the first question.
    pub meanwhile: Arc<Mutex<Option<Meanwhile>>>,
    /// The running Director asks for help with these words when a Work is Blocked.
    pub needs_help: Arc<Mutex<Option<String>>>,
    /// What whoever checks a change to the plan says.
    pub checks: Arc<Mutex<VecDeque<Value>>>,
    /// What it was told, once per call.
    pub checked: Arc<Mutex<Vec<String>>>,
    /// Output tokens of each of these answers.
    pub check_tokens: Arc<Mutex<u64>>,
    /// Happens while it thinks about the first change.
    pub during_the_check: Arc<Mutex<Option<Meanwhile>>>,
    /// Output tokens of the report of whoever looks at everything at once.
    pub report_tokens: Arc<Mutex<u64>>,
    /// How often the Director has accepted a Bundle.
    pub accepted: Arc<Mutex<u32>>,
    /// The first message of each conversation of an auditor.
    pub shown: Arc<Mutex<Vec<String>>>,
    /// An Implementer gets no reply while the test holds it.
    pub gate: Arc<tokio::sync::RwLock<()>>,
}

pub fn answer(finding: usize, answer: &str, quote: &str) -> Value {
    json!({ "answers": [{ "finding": finding, "answer": answer, "quote": quote, "why": "it says so" }] })
}

impl Models {
    pub fn new(reports: impl IntoIterator<Item = Report>) -> Self {
        let models = Self::default();
        models.reports.lock().unwrap().extend(reports);
        models
    }

    pub fn answering(self, answers: impl IntoIterator<Item = Value>) -> Self {
        self.answers.lock().unwrap().extend(answers);
        self
    }

    pub fn repairing(self, repairs: impl IntoIterator<Item = impl Into<Attempt>>) -> Self {
        self.repairs.lock().unwrap().extend(repairs.into_iter().map(Into::into));
        self
    }

    pub fn directing(self, directions: impl IntoIterator<Item = Value>) -> Self {
        self.directions.lock().unwrap().extend(directions);
        self
    }

    pub fn checking(self, checks: impl IntoIterator<Item = Value>) -> Self {
        self.checks.lock().unwrap().extend(checks);
        self
    }

    /// How often the Director was asked what follows a failed repair.
    pub fn questions(&self) -> usize {
        self.directed.lock().unwrap().len()
    }

    pub fn assert_used_up(&self) {
        assert!(self.reports.lock().unwrap().is_empty(), "a report was not asked for");
        assert!(self.answers.lock().unwrap().is_empty(), "an answer was not asked for");
        assert!(self.repairs.lock().unwrap().is_empty(), "a repair was not asked for");
        let left = self.directions.lock().unwrap().len();
        assert_eq!(left, 0, "an answer of the Director was not asked for");
        assert!(self.checks.lock().unwrap().is_empty(), "a check was not asked for");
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
            Some(_) if self.needs_help.lock().unwrap().is_some() => {
                let reason = self.needs_help.lock().unwrap().clone();
                json!({ "action": "need_help", "reason": reason })
            }
            Some(work) => retry_order(state, &id(work)),
            None => json!({ "action": "done", "summary": "waiting" }),
        }
    }
}

/// Accepts everything, and cites for a proof its check and else the first run.
pub fn accept(review: &str) -> String {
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

pub fn texts(message: &Message) -> String {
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
        message: &str,
        tool: ToolSchema,
        model: Option<&str>,
    ) -> Result<(ToolCall, Usage), LlmError> {
        if tool.name == "direct_repair" {
            assert_eq!(CallContext::current().role.as_deref(), Some("director"));
            self.directed.lock().unwrap().push(message.to_string());
            if let Some(happens) = self.meanwhile.lock().unwrap().take() {
                happens();
            }
            let input = self.directions.lock().unwrap().pop_front();
            let call = ToolCall {
                tool_name: tool.name,
                input: input.expect("one question to the Director too many"),
            };
            let usage = Usage {
                output_tokens: DIRECTION_TOKENS,
                ..Usage::default()
            };
            return Ok((call, usage));
        }
        if tool.name == "check_change" {
            assert_eq!(CallContext::current().role.as_deref(), Some("auditor"));
            assert_eq!(model, Some("claude-sonnet-5-6"));
            self.checked.lock().unwrap().push(message.to_string());
            if let Some(happens) = self.during_the_check.lock().unwrap().take() {
                happens();
            }
            let input = self.checks.lock().unwrap().pop_front();
            let call = ToolCall {
                tool_name: tool.name,
                input: input.expect("one check too many"),
            };
            let usage = Usage {
                output_tokens: *self.check_tokens.lock().unwrap(),
                ..Usage::default()
            };
            return Ok((call, usage));
        }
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
                let first = texts(&messages[0]);
                let report = asks([("report", json!({ "findings": self.look(&first) }))]);
                let is_about_sentences = first.contains("\n## [");
                let usage = Usage {
                    output_tokens: if is_about_sentences { 0 } else { *self.report_tokens.lock().unwrap() },
                    ..Usage::default()
                };
                return Ok((report, usage));
            }
        } else {
            drop(self.gate.read().await);
            let repair = self.repairs.lock().unwrap().pop_front();
            let repair = repair.unwrap_or_else(|| panic!("one attempt too many: {:?}", messages.last()));
            let Attempt::Proposes(repair) = repair else {
                return Ok((
                    asks([("need_help", json!({ "reason": "the order says nothing" }))]),
                    Usage::default(),
                ));
            };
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

pub fn git(repo: &Path, args: &[&str]) -> String {
    let out = Command::new("git").arg("-C").arg(repo).args(args).output().unwrap();
    assert!(
        out.status.success(),
        "git {args:?}: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8_lossy(&out.stdout).trim().to_string()
}

/// One target after its Plan: the branch has `MERGED`, and every Work is done.
pub struct Case {
    pub target: Target,
    pub branch: String,
}

impl Case {
    pub async fn new() -> Option<Self> {
        let work = |file: &str, owns: &[usize]| {
            let mut work = Work::new(PlanId::new(), format!("Build {file}"));
            work.files = vec![file.to_string()];
            work.plan_requirements = owns.to_vec();
            work
        };
        let works = vec![work("tool.sh", &[LIST, TABLE, NO_FILE]), work("other.txt", &[])];
        Self::of(Plan::new(PLAN.to_string()), works).await
    }

    /// The same after this Plan, whose `works` are all done.
    pub async fn of(mut plan: Plan, works: Vec<Work>) -> Option<Self> {
        if !tools::jail::required_by_a_test() {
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
        let branch = own_plan_branch(&plan.id);
        plan.base_commit = Some(commit(BEFORE));
        git(repo, &["checkout", "-q", "-b", &branch]);
        commit(MERGED);
        git(repo, &["checkout", "-q", "main"]);
        plan.branch = Some(branch.clone());
        plan.status = PlanStatus::Auditing;
        let plan_id = plan.id.clone();
        let store = Store::open(repo).await.unwrap();
        for mut work in works {
            work.parent_id = plan_id.clone();
            work.status = WorkStatus::Done;
            store.works().create(work).await.unwrap();
        }
        store.plans().create(plan).await.unwrap();
        store.close().await.unwrap();
        let target = Target { dir, plan_id };
        Some(Self { target, branch })
    }

    pub async fn start(&self, models: &Models) -> Daemon<Models> {
        self.start_with(models, |_| {}).await
    }

    pub async fn start_with(&self, models: &Models, customize: impl FnOnce(&mut Config)) -> Daemon<Models> {
        let customize = |config: &mut Config| {
            config.agents.director.poll_interval_secs = 0;
            config.agents.director.idle_interval_secs = 0;
            config.agents.director.max_iterations = u32::MAX;
            config.agents.director.needs_operator_grace_iters = u32::MAX;
            customize(config);
        };
        self.target.start(models, customize).await
    }

    pub fn repo(&self) -> &Path {
        self.target.dir.path()
    }

    pub fn plan_id(&self) -> &PlanId {
        &self.target.plan_id
    }

    /// A file on the branch of the Plan.
    pub fn merged(&self, file: &str) -> String {
        git(self.repo(), &["show", &format!("{}:{file}", self.branch)])
    }

    /// A commit of the operator on the branch of the Plan.
    pub fn commit_by_hand(&self, content: &str) {
        git(self.repo(), &["checkout", "-q", &self.branch]);
        std::fs::write(self.repo().join("tool.sh"), content).unwrap();
        git(self.repo(), &["commit", "-q", "-a", "-m", "by hand"]);
    }

    /// Once the Plan is `status`.
    pub async fn ends(&self, daemon: &Daemon<Models>, status: PlanStatus) -> Ended {
        wait_until(&format!("the Plan is {status}"), async || {
            daemon.plan(self.plan_id()).await.status == status
        })
        .await;
        let store = &daemon.ctx.store;
        let mut fixes = store.works().list_by_parent_id(self.plan_id()).await.unwrap();
        fixes.retain(|w| w.fixes_audit.is_some());
        // The store lists them by their last change.
        fixes.sort_by_key(|w| (w.created_at, w.direction));
        Ended {
            reason: daemon.plan(self.plan_id()).await.stalled_reason.unwrap_or_default(),
            audits: store.audits().list_by_plan_id(self.plan_id()).await.unwrap(),
            fixes,
        }
    }

    pub async fn ask(&self, daemon: &Daemon<Models>, method: MethodName, params: Value) -> Result<Value, String> {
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
    pub async fn show(&self, daemon: &Daemon<Models>) -> ShownPlan {
        let params = json!({ "id": self.plan_id().to_string() });
        let answer = self.ask(daemon, MethodName::RecordGet, params).await.unwrap();
        match serde_json::from_value(answer).unwrap() {
            RecordResult::Plan(plan) => plan,
            other => panic!("{other:?}"),
        }
    }

    /// The `summary.md` of the Plan or of a Work, once it has `words`.
    pub async fn summary(&self, kind: &str, id: &str, words: &str) -> String {
        let path = self.repo().join(format!(".loopr/records/{kind}/{id}/summary.md"));
        let read = || std::fs::read_to_string(&path).unwrap_or_default();
        wait_until(&format!("the summary has {words:?}"), async || read().contains(words)).await;
        read()
    }

    /// `loopr audit dismiss`.
    pub async fn dismiss(&self, daemon: &Daemon<Models>, audit: &Audit, finding: usize) -> AuditDismissResult {
        let params = json!({ "audit_id": audit.id.to_string(), "finding": finding, "reason": "the plan allows it" });
        let answer = self.ask(daemon, MethodName::AuditDismiss, params).await.unwrap();
        serde_json::from_value(answer).unwrap()
    }

    /// `loopr plan override --to active`.
    pub async fn revive(&self, daemon: &Daemon<Models>) {
        let params = json!({ "plan_id": self.plan_id().to_string(), "target_status": "active" });
        self.ask(daemon, MethodName::PlanOverride, params).await.unwrap();
    }
}

pub struct Ended {
    pub reason: String,
    pub audits: Vec<Audit>,
    /// The repairs, the oldest first.
    pub fixes: Vec<Work>,
}

impl Ended {
    pub fn criteria(&self) -> Vec<&str> {
        let criteria = self.fixes[0].acceptance_criteria.iter();
        criteria.map(|c| c.text.as_str()).collect()
    }

    /// Of the finding in the last audit.
    pub fn verdict(&self, finding: usize) -> ProofVerdict {
        let findings = &self.audits.last().unwrap().findings;
        findings[finding - 1].proof.as_ref().unwrap().new.verdict()
    }
}

/// The repair without a test of its own.
pub fn repaired() -> Repair {
    vec![("tool.sh", Some(BEFORE))]
}

pub fn one_repair(config: &mut Config) {
    config.audit.max_repairs = 1;
}

pub fn no_repair(config: &mut Config) {
    config.audit.max_repairs = 0;
}
