//! The final audit of a recorded branch, several times, with the code, the prompts and
//! the limits of the product: `run_round` and `conclude_round`, as the daemon calls
//! them for round 1. What is here is only around that: the copy of the branch, the
//! repairs that say which defect a proof shows, and the files of the tries. It is not
//! in `tests/`, because the check that a test can fail breaks no file there.
//!
//! In the folder of the results, per branch: `<n>.json` is a try, written after every
//! model call and whenever the audit is saved, `<n>.trace.jsonl` has its model calls,
//! `ledger.jsonl` what all runs have spent, and `log.txt` what was printed.
//! `verdicts.json` beside the branches has the words of a person.

use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Instant;

use agents::auditor::{
    AuditConfig, AuditDesk, AuditedPlan, AuditorEnd, Due, Permit, RoundDeps, Shortfall, conclude_round, run_round,
};
use agents::proof::{Checkouts, Version};
use context::InlineContextBuilder;
use decomposer::{binding_sentences, numbered_plan, plan_items};
use domain::{Audit, AuditOutcome, Plan, ProofVerdict};
use llm::{CallContext, LlmClient};
use telemetry::Trace;
use tempfile::TempDir;

use crate::paid::{Budget, Calls, Paid};
use crate::repo::git;

use self::known::{Branch, Edit};
use self::verdict::{Outcome, State, Try, Words, is_proven, report, summary};

#[path = "auditor/known.rs"]
pub mod known;
#[path = "auditor/verdict.rs"]
pub mod verdict;

/// What the ledger of a branch is called.
pub const LEDGER: &str = "ledger.jsonl";
const WORDS: &str = "verdicts.json";

pub struct Run<'a> {
    pub branch: &'a Branch,
    /// The recorded repository. It is only read.
    pub source: PathBuf,
    /// The folder of all branches.
    pub results: PathBuf,
    pub tries: u32,
    pub config: AuditConfig,
}

/// The two versions of a branch, and the merged one with one defect repaired.
pub struct Stage {
    target: TempDir,
    base: String,
    head: String,
    checkouts: Checkouts,
    repairs: Vec<(&'static str, Checkouts)>,
}

impl Run<'_> {
    fn folder(&self) -> PathBuf {
        self.results.join(self.branch.name)
    }

    /// The folder for the results of this branch, with the money of all its runs.
    pub fn budget(&self, budget: Budget) -> Result<Arc<Budget>, String> {
        let folder = self.folder();
        std::fs::create_dir_all(&folder).map_err(|e| format!("{}: {e}", folder.display()))?;
        budget.kept_in(&folder.join(LEDGER)).map(Arc::new)
    }

    /// Copy the branch and build everything that the tries need. All that can fail
    /// without a model fails here.
    pub async fn stage(&self) -> Result<Stage, String> {
        let source = self.source.to_str().ok_or("the path of the branch is not UTF-8")?;
        if !self.source.is_dir() {
            return Err(format!("the recorded branch is not there: {source}"));
        }
        let target = TempDir::new().map_err(|e| e.to_string())?;
        let repo = target.path();
        git(repo, &["clone", "-q", "--no-hardlinks", source, "."]);
        git(repo, &["config", "user.email", "test@example.com"]);
        git(repo, &["config", "user.name", "Test"]);
        let commit = |name: &str| git(Path::new(source), &["rev-parse", &format!("{name}^{{commit}}")]);
        let (base, head) = (commit(self.branch.base), commit(self.branch.head));
        let audit = Audit::new(domain::PlanId::new(), 1, Some(base.clone()), head.clone());
        let proofs = self.config.proof_config();
        let failed = |e: agents::proof::ProofError| e.to_string();
        let checkouts = Checkouts::make(repo, &audit, proofs.clone()).await.map_err(failed)?;
        for version in [Version::Old, Version::New] {
            checkouts.built(version).map_err(|why| format!("{version:?}: {why}"))?;
        }
        let mut repairs = Vec::new();
        for known in self.branch.known {
            git(repo, &["checkout", "-q", "--force", "--detach", &head]);
            known.repair.iter().try_for_each(|edit| apply(edit, repo))?;
            git(repo, &["commit", "-q", "-a", "--no-gpg-sign", "-m", "a repair"]);
            let repaired = git(repo, &["rev-parse", "HEAD"]);
            let checkout = Checkouts::of_head(repo, &audit.id, &repaired, proofs.clone());
            let checkout = checkout.await.map_err(failed)?;
            let built = checkout.built(Version::New);
            built.map_err(|why| format!("the repair of {}: {why}", known.name))?;
            repairs.push((known.name, checkout));
        }
        Ok(Stage {
            target,
            base,
            head,
            checkouts,
            repairs,
        })
    }

    fn file_of(&self, number: u32) -> PathBuf {
        self.folder().join(format!("{number}.json"))
    }

    /// The tries that were begun, also by an earlier run.
    pub fn saved(&self) -> Result<Vec<Try>, String> {
        let files = (1..=self.tries)
            .map(|number| self.file_of(number))
            .filter(|f| f.exists());
        let read = files.map(|file| {
            let text = std::fs::read_to_string(&file).map_err(|e| e.to_string());
            let tried: Result<Try, String> = text.and_then(|t| serde_json::from_str(&t).map_err(|e| e.to_string()));
            tried.map_err(|e| format!("{}: {e}", file.display()))
        });
        read.collect()
    }

    pub fn words(&self) -> Result<Words, String> {
        let file = self.results.join(WORDS);
        match std::fs::read_to_string(&file) {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Words::new()),
            text => {
                let text = text.map_err(|e| e.to_string());
                let words = text.and_then(|t| serde_json::from_str(&t).map_err(|e| e.to_string()));
                words.map_err(|e| format!("{}: {e}", file.display()))
            }
        }
    }

    /// All saved tries, for a person, and the result. Nothing is run.
    pub fn summary(&self) -> Result<(String, Outcome), String> {
        let (tries, words) = (self.saved()?, self.words()?);
        let mut out: String = tries.iter().map(|t| report(t, &words) + "\n").collect();
        let (counted, outcome) = summary(self.branch, &tries, self.tries, &words);
        out.push_str(&counted);
        Ok((out, outcome))
    }

    fn say(&self, text: &str) -> Result<(), String> {
        println!("{text}");
        let file = self.folder().join("log.txt");
        let log = std::fs::OpenOptions::new().append(true).create(true).open(file);
        log.and_then(|mut log| writeln!(log, "{text}"))
            .map_err(|e| e.to_string())
    }

    /// The tries that have no result yet, one after the other, and then the summary.
    /// `model` is every model of loopr. When the cap of `budget` has refused a call, no
    /// other try begins.
    pub async fn measure<L>(&self, model: L, budget: &Arc<Budget>) -> Result<Outcome, String>
    where
        L: LlmClient + Send + Sync,
    {
        let is_done = |number: &u32| {
            let saved = self.saved()?;
            Ok(saved.iter().any(|t| t.number == *number && t.state == State::Finished))
        };
        let mut open = Vec::new();
        for number in 1..=self.tries {
            if !is_done(&number).map_err(|e: String| e)? {
                open.push(number);
            }
        }
        if !open.is_empty() {
            let begun = Instant::now();
            let stage = self.stage().await?;
            self.say(&format!(
                "{} is built after {}s",
                self.branch.name,
                begun.elapsed().as_secs()
            ))?;
            let paid = Paid {
                inner: model,
                budget: Arc::clone(budget),
                calls: Calls::default(),
                free_call: "text",
            };
            for number in open {
                if budget.has_refused() {
                    self.say(&format!(
                        "try {number} does not begin: the cost cap of the run is used up"
                    ))?;
                    break;
                }
                let tried = self.one(number, &stage, &paid, budget).await?;
                paid.calls.lock().unwrap().clear();
                self.say(&report(&tried, &self.words()?))?;
                self.say(&format!(
                    "${:.2} of ${:.2} spent",
                    budget.spent_dollars(),
                    budget.cap_dollars()
                ))?;
            }
        }
        let tries = self.saved()?;
        let (counted, outcome) = summary(self.branch, &tries, self.tries, &self.words()?);
        self.say(&counted)?;
        Ok(outcome)
    }

    /// Begin a try, or go on with a saved one as the daemon does after a restart.
    async fn one<L>(&self, number: u32, stage: &Stage, model: &Paid<L>, budget: &Arc<Budget>) -> Result<Try, String>
    where
        L: LlmClient + Send + Sync,
    {
        let plan = self.branch.plan.trim_end();
        let saved = self.saved()?.into_iter().find(|t| t.number == number);
        let mut tried = saved.unwrap_or_else(|| {
            let plan = Plan::new(plan.to_string());
            let mut audit = Audit::new(plan.id, 1, Some(stage.base.clone()), stage.head.clone());
            // No Work of the recorded runs says which items it owns.
            audit.sentences = binding_sentences(&plan.goal, &[]);
            Try {
                branch: self.branch.name.to_string(),
                number,
                state: State::Unfinished,
                shortfall: None,
                seconds: 0,
                audit,
                shows: Default::default(),
            }
        });
        if (tried.audit.base_commit.as_ref(), &tried.audit.head_commit) != (Some(&stage.base), &stage.head) {
            return Err(format!(
                "try {number} was begun on another commit; give the results a new folder"
            ));
        }
        tried.state = State::Unfinished;
        tried.shortfall = None;
        tried.audit.sentences.iter_mut().for_each(|s| s.unseen = None);
        let mut audit = tried.audit.clone();
        let desk = Desk {
            file: self.file_of(number),
            begun: Instant::now(),
            before: tried.seconds,
            tried: Mutex::new(tried),
            budget: Arc::clone(budget),
        };
        desk.save(&mut audit).await?;

        let audited = AuditedPlan {
            text: plan.to_string(),
            numbered: numbered_plan(plan),
            items: plan_items(plan).into_iter().map(|item| item.text).collect(),
            // All Works of the recorded Plans ended as done.
            given_up: Vec::new(),
            dismissed: Vec::new(),
        };
        let context = InlineContextBuilder::new();
        let deps = RoundDeps {
            llm: model,
            context: &context,
            desk: &desk,
            config: &self.config,
        };
        let call = CallContext {
            plan_id: Some(audit.plan_id.to_string()),
            role: Some("auditor".to_string()),
            trace: Some(Arc::new(Trace::new(
                self.folder().join(format!("{number}.trace.jsonl")),
            ))),
            ..CallContext::default()
        };
        let due = Due::of(&audit, &self.config, 0);
        let mut stopped = None;
        if due.is_open(&audit) {
            let target = stage.target.path();
            let round = run_round(target, &audited, &mut audit, &stage.checkouts, &deps, due, 0);
            stopped = match CallContext::scope(call, Box::pin(round)).await {
                AuditorEnd::Ended => None,
                AuditorEnd::PlanLeft => Some("the Plan has left its audit".to_string()),
                AuditorEnd::Stopped(why) => Some(why),
            };
        }
        let concluded = conclude_round(&mut audit, &self.config, due, None);
        let shortfall = stopped.or(concluded.err().map(|shortfall| match shortfall {
            Shortfall::Looks(why) | Shortfall::Answers(why) => why,
        }));
        let state = match &shortfall {
            _ if budget.has_refused() => State::Capped,
            Some(_) => State::Stalled,
            None => State::Finished,
        };
        if state == State::Finished {
            audit.outcome = Some(AuditOutcome::Reviewed);
        }
        let seconds = desk.seconds();
        let mut tried = desk.tried.into_inner().unwrap();
        for (at, finding) in audit.findings.iter().enumerate().filter(|(_, f)| is_proven(f)) {
            if let std::collections::btree_map::Entry::Vacant(shows) = tried.shows.entry(at + 1) {
                let proof = finding.proof.as_ref().unwrap();
                shows.insert(stage.shows(&proof.start_command, &proof.script).await);
            }
        }
        tried.audit = audit;
        tried.seconds = seconds;
        tried.state = state;
        tried.shortfall = shortfall;
        write(&desk.file, &tried)?;
        Ok(tried)
    }
}

impl Stage {
    /// The defects whose repair makes this proof hold.
    pub async fn shows(&self, start_command: &str, script: &str) -> Vec<String> {
        let mut names = Vec::new();
        for (name, checkout) in &self.repairs {
            let runs = checkout.prove_on(Version::New, start_command, script).await;
            if runs.verdict() == ProofVerdict::Holds {
                names.push(name.to_string());
            }
        }
        names
    }

    pub fn checkouts(&self) -> &Checkouts {
        &self.checkouts
    }
}

fn apply(edit: &Edit, repo: &Path) -> Result<(), String> {
    let change = |file: &str, new: &dyn Fn(String) -> Result<String, String>| {
        let path = repo.join(file);
        let text = std::fs::read_to_string(&path).map_err(|e| format!("{file}: {e}"))?;
        std::fs::write(&path, new(text)?).map_err(|e| format!("{file}: {e}"))
    };
    match edit {
        Edit::Replace { file, old, new } => change(file, &|text| match text.matches(old).count() {
            1 => Ok(text.replace(old, new)),
            count => Err(format!("{file}: expected once, found {count} times: {old}")),
        }),
        Edit::Append { file, text: more } => change(file, &|text| Ok(text + more)),
        Edit::Write { file, text: whole } => change(file, &|_| Ok(whole.to_string())),
    }
}

/// Saves a try, and lets nobody go on after the cost cap.
struct Desk {
    file: PathBuf,
    begun: Instant,
    /// The seconds of the runs before.
    before: u64,
    tried: Mutex<Try>,
    budget: Arc<Budget>,
}

impl Desk {
    fn seconds(&self) -> u64 {
        self.before + self.begun.elapsed().as_secs()
    }
}

impl AuditDesk for Desk {
    async fn permit(&self) -> Permit {
        match self.budget.has_refused() {
            true => Permit::Refused("the cost cap of the run is used up".to_string()),
            false => Permit::Granted,
        }
    }

    async fn save(&self, audit: &mut Audit) -> Result<(), String> {
        let mut tried = self.tried.lock().unwrap();
        tried.audit = audit.clone();
        tried.seconds = self.seconds();
        write(&self.file, &tried)
    }
}

/// The whole file or the old one. Without the key, should a reviewer have come by it.
fn write(file: &Path, tried: &Try) -> Result<(), String> {
    let mut text = serde_json::to_string_pretty(tried).map_err(|e| e.to_string())?;
    if let Ok(key) = std::env::var("ANTHROPIC_API_KEY")
        && !key.is_empty()
    {
        text = text.replace(&key, "[key]");
    }
    let new = file.with_extension("json.new");
    let written = std::fs::write(&new, text).and_then(|()| std::fs::rename(&new, file));
    written.map_err(|e| format!("{}: {e}", file.display()))
}
