//! Does the Director's guidance help the next attempt? Two rejected first
//! attempts of recorded runs, `wk-acqmb` (`20261225-190006`) and `wk-u5xuy`
//! (`20261226-160305`). Each gets six second attempts through `run_implementer`
//! and `run_reviewer`, three with guidance and three without.
//! `judge/guidance.rs` says when the group with guidance is worse, operator step
//! 4 of `docs/plan/2026-12-26-plan-to-trusted-branch.md`.
//!
//! The guidance is not written by hand: for each of its tries the Director is
//! asked over the recorded failure, with its own prompt and parser, and may open
//! the log of that attempt. The group without gets what loopr did before the
//! Director could say anything: `continue`, and the feedback of the review.
//!
//! The live test calls a paid API and is ignored by default:
//!
//! ```text
//! cargo test -p agents --test live_implementer_guidance -- --ignored --exact --nocapture live_guidance_is_not_worse
//! ```
//!
//! It ends in PASS, or fails with FAIL or ERROR and what caused it. The orders of
//! the Director come first. When one of them has no guidance, the test ends there.
//! Then come three rounds with one try of each kind at the same time. After a
//! round in which a try broke off, no other one is started.
//!
//! - `LOOPR_TEST_COST_CAP_USD`: the most that all calls may cost together, 20 by
//!   default and at most.
//! - `LOOPR_TEST_WORK`: only this one of the two Works. Such a run ends in PART and
//!   not in PASS: the accepts and costs of both runs are added up and compared by
//!   the same rule.
//! - `LOOPR_EVIDENCE_DIR`: where the recorded runs are, `~/.local/share/loopr/evidence`
//!   by default. They are only read, and no try can see them.
//! - It needs `bwrap`, the toolchain that `whitespace` pins and its crates in
//!   `~/.cargo`, because the commands run without the network, and 8 GB in
//!   `$TMPDIR`.
//!
//! `rehearsal_on_the_recorded_attempts` is the same on the same code, for free. The
//! offline tests use a small repository of their own.

#![allow(clippy::unwrap_used)]

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use serde::de::DeserializeOwned;
use serde_json::{Value, json};
use telemetry::{ProcessId, SessionId, TRACE_FILENAME};
use tempfile::TempDir;
use tokio::task::JoinSet;

use agents::{
    AttemptFiles, CheckRunner, Deps, ImplementerConfig, ProductionCheckRunner, RealTools, ReviewerConfig, ReviewerDeps,
    ToolExecutor, render_review_feedback, run_implementer, run_reviewer,
};
use context::{InlineContextBuilder, PriorWork, PriorWorkSource, PriorWorkState, StateSummary};
use domain::{
    AcceptanceCriteria, Bundle, BundleStatus, FailedAttempt, FailureCause, Guidance, Plan, PlanStatus, RetryStart,
    Review, ReviewIssue, Role, Severity, TargetKind, Verdict, Work, WorkStatus,
};
use llm::{
    AnthropicClient, CallContext, FatalReason, LlmClient, LlmConfig, LlmError, ScriptedLlm, ToolCall, Usage, asks,
};
use store::Store;
use tools::{BashDenylist, LaneRouter, SandboxMode};
use worktree::{CarryOutcome, Worktree, ensure_loopr_excludes};

use director::{Blocked, Pass, ask, edited};
use guidance::{Group, Outcome, Try, part, verdict};
use jail::Jail;
use order::Decision;
use paid::{Budget, Call, Calls, Limits, Paid};
use repo::{commit, git, init};
use workshop::{JailedTools, Kept};

#[path = "common/director.rs"]
mod director;
#[path = "../judge/guidance.rs"]
mod guidance;
#[path = "../judge/jail.rs"]
mod jail;
#[path = "../judge/order.rs"]
mod order;
#[path = "../judge/paid.rs"]
mod paid;
#[path = "common/price.rs"]
mod price;
#[path = "common/repo.rs"]
mod repo;
#[path = "../judge/workshop.rs"]
mod workshop;

const TRIES: usize = 3;
const MOST_THREADS: usize = 32;

/// The model of the recorded reviews. The Implementer has its default.
const REVIEWER_MODEL: &str = "claude-opus-4-7";

/// "12 second attempts with their reviews capped at $20."
fn limits(longest_reply: u32) -> Limits {
    Limits {
        dollars: 20.0,
        most_dollars: 20.0,
        most_calls: usize::MAX,
        longest_reply,
    }
}

// ---------------------------------------------------------------------------
// The rejected first attempts
// ---------------------------------------------------------------------------

/// A Work whose first attempt was sent back.
struct Subject {
    blocked: Blocked,
    /// A repository with the commits of that attempt.
    source: PathBuf,
    /// Where the attempt ran, so that its log can be found.
    target: PathBuf,
}

impl Subject {
    /// `records` as they were left, with one Bundle and its Review. `run` is the
    /// daemon process of the attempt.
    fn new(records: Blocked, source: &Path, target: &Path, run: &str) -> Self {
        let mut blocked = records;
        let (work, bundle) = (&mut blocked.work, &mut blocked.bundles[0]);
        let (base, head) = (
            bundle.base_commit.as_deref().unwrap(),
            bundle.head_commit.as_deref().unwrap(),
        );
        let counted = git(source, &["diff", "--numstat", base, head]);
        let files: Vec<(&str, u32, u32)> = counted
            .lines()
            .map(|line| {
                let mut fields = line.split('\t');
                let mut count = || fields.next().unwrap().parse().unwrap();
                let (added, removed) = (count(), count());
                (fields.next().unwrap(), added, removed)
            })
            .collect();
        bundle.status = BundleStatus::Rejected;
        bundle.implementer_run = Some(run.to_string());
        bundle.changed_files = edited(&files);
        // As it was before the second attempt.
        work.status = WorkStatus::Blocked;
        work.attempt_count = 1;
        work.guidance = None;
        work.unfinished_attempt = None;
        work.implementer_run = Some(run.to_string());
        work.blocked_cause = Some(FailureCause::ChangesRequested);
        work.blocked_reason = Some(bundle.verification.clone());
        work.failed_attempts = vec![FailedAttempt {
            attempt: 1,
            bundle_id: Some(bundle.id.clone()),
            implementer_run: Some(run.to_string()),
            cause: FailureCause::ChangesRequested,
            reason: bundle.verification.clone(),
            changed_files: bundle.changed_files.clone(),
            guidance: None,
        }];
        Self {
            blocked,
            source: source.to_path_buf(),
            target: target.to_path_buf(),
        }
    }

    fn name(&self) -> String {
        self.blocked.work.id.to_string()
    }

    fn rejected(&self) -> (&str, &str) {
        let bundle = &self.blocked.bundles[0];
        (
            bundle.base_commit.as_deref().unwrap(),
            bundle.head_commit.as_deref().unwrap(),
        )
    }
}

// ---------------------------------------------------------------------------
// One second attempt
// ---------------------------------------------------------------------------

/// What the attempt and the review work with.
struct Shop<T> {
    tools: T,
    checks: Arc<dyn CheckRunner>,
}

/// How a try is made, apart from the replies.
struct Setup<F> {
    check_commands: Vec<String>,
    /// For a repository, and a folder for long output.
    shop: F,
}

struct Tried {
    subject: String,
    guided: bool,
    number: usize,
    start: RetryStart,
    calls: Vec<Call>,
    /// The review of the second attempt.
    review: Option<Review>,
    /// What the attempt changed in the code of the first one.
    diff: String,
    took: Duration,
    outcome: Outcome,
}

/// As the daemon caps it before the attempt gets it.
fn capped(text: &str) -> String {
    const BYTES: usize = 2000;
    if text.len() <= BYTES {
        return text.to_string();
    }
    let note = format!("\n[cut: the whole guidance has {} bytes]", text.len());
    let end = (0..=BYTES - note.len())
        .rev()
        .find(|end| text.is_char_boundary(*end))
        .unwrap();
    format!("{}{note}", &text[..end])
}

/// Second attempt and review, as the daemon runs them after an order to retry.
/// Everything goes into `kept`, so that a panic loses neither the replies nor
/// their cost.
async fn second_attempt<L, T>(
    subject: &Subject,
    guidance: Option<Guidance>,
    dir: &Path,
    client: Arc<L>,
    budget: Arc<Budget>,
    setup: &Setup<impl Fn(&Path, &Path) -> Shop<T>>,
    calls: Calls,
) -> (Outcome, Option<Review>, String)
where
    L: LlmClient + Send + Sync,
    T: ToolExecutor,
{
    let (repo, output) = (dir.join("target"), dir.join("output"));
    for folder in [&repo, &output] {
        std::fs::create_dir(folder).unwrap();
    }
    let (base, head) = subject.rejected();
    init(&repo);
    // Only this commit and what is below it: the run can hold a later fix.
    git(
        &repo,
        &["fetch", "-q", "--no-tags", subject.source.to_str().unwrap(), head],
    );
    git(&repo, &["checkout", "-q", "-B", "main", base]);
    git(&repo, &["branch", &subject.blocked.bundles[0].branch_name, head]);
    ensure_loopr_excludes(&repo).unwrap();

    let mut work = subject.blocked.work.clone();
    work.status = WorkStatus::InReview;
    work.attempt_count = 2;
    work.guidance = guidance;
    let store = Store::open(&repo).await.unwrap();
    store.plans().create(subject.blocked.plan.clone()).await.unwrap();
    for work in subject.blocked.others.iter().chain([&work]) {
        store.works().create(work.clone()).await.unwrap();
    }
    let (rejected, review) = (&subject.blocked.bundles[0], &subject.blocked.reviews[0]);
    store.bundles().create(rejected.clone()).await.unwrap();
    store.reviews().create(review.clone()).await.unwrap();

    let worktrees = repo.join(".loopr/worktrees");
    let mut worktree = Worktree::create(&repo, &worktrees, work.id.clone(), 2, base).unwrap();
    let is_clean = work.guidance.as_ref().is_some_and(|g| g.start == RetryStart::Clean);
    let state = if is_clean {
        let reason = "The Director ordered a clean start since then, so this attempt starts without them.";
        PriorWorkState::NotCarried {
            reason: reason.to_string(),
        }
    } else {
        match worktree.carry(base, head).unwrap() {
            CarryOutcome::Carried { paths } => PriorWorkState::Carried { paths },
            other => panic!("the first attempt was not carried: {other:?}"),
        }
    };

    let Shop { tools, checks } = (setup.shop)(&repo, &output);
    let paid = |free_call| Paid {
        inner: Arc::clone(&client),
        budget: Arc::clone(&budget),
        calls: Arc::clone(&calls),
        free_call,
    };
    let deps = Deps {
        llm: paid("summary"),
        tools: Kept {
            inner: tools,
            calls: Arc::clone(&calls),
        },
        store: &store,
        context: InlineContextBuilder::new(),
        config: ImplementerConfig::default(),
        tool_schemas: tools::all_schemas(),
        state: StateSummary {
            rejected_bundle_reason: render_review_feedback(review),
            prior_work: Some(PriorWork {
                source: PriorWorkSource::Bundle(rejected.id.to_string()),
                state,
            }),
        },
        run_id: None,
        path_deny_patterns: Vec::new(),
        phase: None,
    };
    let mut files = AttemptFiles::begin(CallContext::default(), &worktree).await;
    let attempt = Box::pin(run_implementer(&mut work, &worktree, &deps, &mut files)).await;
    let diff = git(worktree.path(), &["diff", head]);
    let mut bundle = match attempt {
        Ok(bundle) => bundle,
        Err(e) => {
            let why = format!("no Bundle: {e}");
            let outcome = match e.cause() {
                FailureCause::LlmError
                | FailureCause::GitError
                | FailureCause::CostCap
                | FailureCause::Environment { .. } => Outcome::Missing(why),
                _ => Outcome::NotAccepted(why),
            };
            return (outcome, None, diff);
        }
    };

    let saved_at = bundle.updated_at;
    bundle.transition(BundleStatus::Triaged, Role::Reactor).unwrap();
    let (reactor, normal) = (Role::Reactor, TargetKind::Normal);
    store
        .bundles()
        .update(bundle.clone(), saved_at, reactor, normal)
        .await
        .unwrap();
    let bundle = store.bundles().get(&bundle.id).await.unwrap();
    let deps = ReviewerDeps {
        llm: paid("verdict"),
        store: &store,
        context: InlineContextBuilder::new(),
        config: ReviewerConfig {
            check_commands: setup.check_commands.clone(),
            model: REVIEWER_MODEL.to_string(),
            ..ReviewerConfig::default()
        },
        target: repo.clone(),
        checkout_path: worktree.path().to_path_buf(),
        ephemeral_checkout: false,
        check_runner: checks,
        // A third one is allowed.
        last_attempt: false,
        path_deny_patterns: Vec::new(),
    };
    let outcome = match Box::pin(run_reviewer(&bundle, &work, &deps)).await {
        Ok(Verdict::Accept { .. }) => Outcome::Accepted,
        Ok(Verdict::ChangeRequested { summary, .. }) => Outcome::NotAccepted(format!("sent back: {summary}")),
        Ok(Verdict::Reject { reason }) => Outcome::NotAccepted(format!("rejected: {reason}")),
        Err(e) => Outcome::Missing(format!("no review: {e}")),
    };
    let reviews = store.reviews().list_by_bundle(&bundle.id).await.unwrap();
    (outcome, Review::last_of(&reviews).cloned(), diff)
}

// ---------------------------------------------------------------------------
// The measurement
// ---------------------------------------------------------------------------

/// Whose replies a client gives.
#[derive(Clone, Copy, PartialEq)]
enum Asked {
    /// The Director, for one guided try.
    Order,
    With,
    Without,
}

struct Measured {
    /// All that was printed.
    report: String,
    orders: Vec<Pass>,
    tries: Vec<Tried>,
    result: Result<String, String>,
}

/// The orders of the Director, then the tries, round by round. Each is printed
/// as it ends.
async fn measure<L, T, F>(
    subjects: Vec<Subject>,
    client: impl Fn(&str, Asked, usize) -> Arc<L>,
    budget: Budget,
    setup: Setup<F>,
) -> Measured
where
    L: LlmClient + Send + Sync + 'static,
    T: ToolExecutor + 'static,
    F: Fn(&Path, &Path) -> Shop<T> + Send + Sync + 'static,
{
    let (budget, setup) = (Arc::new(budget), Arc::new(setup));
    let subjects: Vec<Arc<Subject>> = subjects.into_iter().map(Arc::new).collect();
    let mut report = String::new();
    let mut say = |text: String| {
        println!("{text}");
        report.push_str(&text);
        report.push('\n');
    };

    let mut running = JoinSet::new();
    for (at, subject) in subjects.iter().enumerate() {
        for number in 1..=TRIES {
            let client = client(&subject.name(), Asked::Order, number);
            let (subject, budget) = (Arc::clone(subject), Arc::clone(&budget));
            running.spawn(async move {
                let records = TempDir::new().unwrap();
                let target = subject.target.clone();
                (
                    at,
                    number,
                    ask(&subject.blocked, records.path(), target, client, budget).await,
                )
            });
        }
    }
    let mut ordered = Vec::new();
    while let Some(order) = running.join_next().await {
        ordered.push(order.unwrap());
    }
    ordered.sort_by_key(|(at, number, _)| (*at, *number));
    let (mut guidance, mut unusable) = (Vec::new(), Vec::new());
    for (at, number, pass) in &ordered {
        let name = format!("{}, order {number}", subjects[*at].name());
        let cost: u64 = pass.calls.iter().map(|call| call.cost).sum();
        say(format!("\n=== {name}: ${:.4}", cost as f64 / 1e6));
        for (at, call) in pass.calls.iter().enumerate() {
            say(call.in_full(at + 1).trim_start().to_string());
        }
        match &pass.decision {
            Decision::Retry(order) if !order.text.trim().is_empty() => {
                say(format!("--- guidance, start {:?}:\n{}", order.start, order.text));
                guidance.push(Guidance {
                    start: order.start,
                    text: capped(order.text.trim()),
                });
            }
            other => unusable.push(format!("{name} has no guidance to try: {other:?}")),
        }
    }
    let orders: Vec<Pass> = ordered.into_iter().map(|(_, _, pass)| pass).collect();
    if !unusable.is_empty() {
        let result = Err(format!("ERROR, not a result\n{}", unusable.join("\n")));
        return Measured {
            report,
            orders,
            tries: Vec::new(),
            result,
        };
    }

    let mut tries: Vec<Tried> = Vec::new();
    for number in 1..=TRIES {
        let mut running = JoinSet::new();
        for (at, subject) in subjects.iter().enumerate() {
            for (asked, order) in [
                (Asked::With, Some(guidance[at * TRIES + number - 1].clone())),
                (Asked::Without, None),
            ] {
                let client = client(&subject.name(), asked, number);
                let (subject, budget, setup) = (Arc::clone(subject), Arc::clone(&budget), Arc::clone(&setup));
                running.spawn(try_once(subject, order, number, client, budget, setup));
            }
        }
        while let Some(tried) = running.join_next().await {
            let tried = tried.unwrap();
            say(tried.report());
            tries.push(tried);
        }
        if tries.iter().any(|tried| matches!(tried.outcome, Outcome::Missing(_))) {
            say(format!("\na try broke off, so round {number} is the last one"));
            break;
        }
    }
    tries.sort_by_key(|tried| (tried.subject.clone(), !tried.guided, tried.number));

    let group = |guided: bool, subject: Option<&str>| {
        let of_group = tries
            .iter()
            .filter(|t| t.guided == guided && subject.is_none_or(|name| t.subject == name));
        Group(of_group.map(Tried::judged).collect())
    };
    let ordering: u64 = orders.iter().flat_map(|pass| &pass.calls).map(|call| call.cost).sum();
    let (with, without) = (group(true, None), group(false, None));
    let cost = ordering + with.cost() + without.cost();
    say(format!(
        "\n=== summary, ${:.4} of ${:.2}, ${:.4} of it for the orders of the Director",
        cost as f64 / 1e6,
        budget.cap_dollars(),
        ordering as f64 / 1e6
    ));
    tries.iter().for_each(|tried| say(tried.in_short()));
    for subject in &subjects {
        let name = subject.name();
        let (with, without) = (group(true, Some(&name)), group(false, Some(&name)));
        say(format!(
            "{name}: with guidance {}, without {}",
            with.in_short(),
            without.in_short()
        ));
    }
    Measured {
        report,
        orders,
        result: match subjects.len() {
            1 => part(&with, &without, TRIES),
            works => verdict(&with, &without, works * TRIES),
        },
        tries,
    }
}

async fn try_once<L, T, F>(
    subject: Arc<Subject>,
    guidance: Option<Guidance>,
    number: usize,
    client: Arc<L>,
    budget: Arc<Budget>,
    setup: Arc<Setup<F>>,
) -> Tried
where
    L: LlmClient + Send + Sync + 'static,
    T: ToolExecutor + 'static,
    F: Fn(&Path, &Path) -> Shop<T> + Send + Sync + 'static,
{
    let calls = Calls::default();
    let started = Instant::now();
    let (name, guided) = (subject.name(), guidance.is_some());
    let start = guidance
        .as_ref()
        .map_or(RetryStart::Continue, |guidance| guidance.start);
    let kept = Arc::clone(&calls);
    let ended = tokio::spawn(async move {
        let dir = TempDir::new().unwrap();
        // The jail shows one path, and git writes the resolved one.
        let folder = dir.path().canonicalize().unwrap();
        second_attempt(&subject, guidance, &folder, client, budget, &setup, kept).await
    });
    let (outcome, review, diff) = ended
        .await
        .unwrap_or_else(|panic| (Outcome::Missing(format!("it panicked: {panic}")), None, String::new()));
    let calls = std::mem::take(&mut *calls.lock().unwrap());
    Tried {
        subject: name,
        guided,
        number,
        start,
        calls,
        review,
        diff,
        took: started.elapsed(),
        outcome,
    }
}

impl Tried {
    fn cost(&self) -> u64 {
        self.calls.iter().map(|call| call.cost).sum()
    }

    fn judged(&self) -> Try {
        Try {
            outcome: self.outcome.clone(),
            cost: self.cost(),
        }
    }

    fn in_short(&self) -> String {
        let of_the_review = |call: &&Call| ["verdict", "breaks"].contains(&call.what);
        let review: u64 = self.calls.iter().filter(of_the_review).map(|call| call.cost).sum();
        let group = if self.guided { "with guidance" } else { "without" };
        let outcome = match &self.outcome {
            Outcome::Accepted => "accepted".to_string(),
            Outcome::NotAccepted(why) => format!("not accepted, {why}"),
            Outcome::Missing(why) => format!("no result: {why}"),
        };
        format!(
            "{}, {group}, try {}: ${:.4}, ${:.4} of it for the review, {} rounds, start {:?}, {outcome} ({}s)",
            self.subject,
            self.number,
            self.cost() as f64 / 1e6,
            review as f64 / 1e6,
            self.calls.iter().filter(|call| call.what == "round").count(),
            self.start,
            self.took.as_secs()
        )
    }

    fn report(&self) -> String {
        let mut out = format!("\n=== {}", self.in_short());
        for (at, call) in self.calls.iter().enumerate() {
            out.push_str(&call.in_full(at + 1));
        }
        out.push_str(&format!("\n--- what it changed in the first attempt\n{}", self.diff));
        if let Some(review) = &self.review {
            let review = serde_json::to_string_pretty(review).unwrap();
            out.push_str(&format!("\n--- the review\n{review}"));
        }
        out
    }
}

// ---------------------------------------------------------------------------
// Live test
// ---------------------------------------------------------------------------

/// As in the fifth run.
const CHECKS: [&str; 2] = [
    "cargo test --all-features --no-fail-fast",
    "cargo clippy --all-targets --all-features -- -D warnings",
];

struct Recorded {
    run: &'static str,
    /// Its daemon process, and the folder with its trace.
    process: &'static str,
    process_dir: &'static str,
    work: &'static str,
    bundle: &'static str,
}

const RECORDED: [Recorded; 2] = [
    Recorded {
        run: "whitespace-run-20261225-190006",
        process: "pc-vdggge",
        process_dir: "data/loopr/sessions/20261225-190100-2/targets/-tmp-run-target/runs/pc-vdggge",
        work: "wk-acqmb",
        bundle: "bd-jfs56",
    },
    Recorded {
        run: "whitespace-run-20261226-160305",
        process: "pc-m3cjkk",
        process_dir: "data/loopr/sessions/20261226-160707-2/targets/-tmp-run-target/runs/pc-m3cjkk",
        work: "wk-u5xuy",
        bundle: "bd-t6505",
    },
];

/// Where both runs had their target. Their logs name it.
const RECORDED_TARGET: &str = "/tmp/run/target";

/// The traces of the recorded runs, where loopr looks for them.
struct Traces {
    session: SessionId,
    slug: String,
}

impl Traces {
    fn new() -> Self {
        telemetry::use_data_dir(std::env::temp_dir().join("loopr-test-data"));
        Self {
            session: SessionId::parse("20261226-000000").unwrap(),
            slug: telemetry::target_slug(Path::new(RECORDED_TARGET)).unwrap(),
        }
    }

    fn copy(&self, from: &Path, process: &str) -> std::io::Result<()> {
        let process = ProcessId::parse(process).unwrap();
        let to = telemetry::session_run_dir(&self.session, &self.slug, &process).unwrap();
        std::fs::create_dir_all(&to)?;
        std::fs::copy(from.join(TRACE_FILENAME), to.join(TRACE_FILENAME)).map(|_| ())
    }
}

impl Drop for Traces {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(telemetry::session_target_dir(&self.session, &self.slug).unwrap());
    }
}

/// The first and the last version of every record, in the order of the file.
fn rows<T: DeserializeOwned>(target: &Path, collection: &str) -> Result<Vec<(T, T)>, String> {
    let path = target.join(".loopr/taskstore").join(format!("{collection}.jsonl"));
    let text = std::fs::read_to_string(&path).map_err(|e| format!("{}: {e}", path.display()))?;
    let mut versions: Vec<(String, Value, Value)> = Vec::new();
    for line in text.lines() {
        let row: Value = serde_json::from_str(line).map_err(|e| format!("{}: {e}", path.display()))?;
        let id = row["id"].as_str().unwrap_or_default().to_string();
        match versions.iter_mut().find(|(known, ..)| *known == id) {
            Some((_, _, last)) => *last = row,
            None => versions.push((id, row.clone(), row)),
        }
    }
    let load = |row| serde_json::from_value(row).map_err(|e| format!("{}: {e}", path.display()));
    versions
        .into_iter()
        .map(|(_, first, last)| Ok((load(first)?, load(last)?)))
        .collect()
}

impl Recorded {
    fn load(&self, evidence: &Path, traces: &Traces) -> Result<Subject, String> {
        let run = evidence.join(self.run);
        let target = run.join("target");
        traces
            .copy(&run.join(self.process_dir), self.process)
            .map_err(|e| format!("the trace of {}: {e}", self.run))?;
        let missing = |what: &str| format!("{} has no {what}", self.run);
        let (_, mut plan) = rows::<Plan>(&target, "plans")?.pop().ok_or(missing("Plan"))?;
        plan.status = PlanStatus::Active;
        let (mine, others): (Vec<_>, Vec<_>) = rows::<Work>(&target, "works")?
            .into_iter()
            .partition(|(_, last)| last.id.as_ref() == self.work);
        let (_, work) = mine.into_iter().next().ok_or(missing(self.work))?;
        let bundles = rows::<Bundle>(&target, "bundles")?.into_iter();
        let bundle = bundles
            .map(|(_, last)| last)
            .find(|bundle| bundle.id.as_ref() == self.bundle);
        let reviews = rows::<Review>(&target, "reviews")?.into_iter();
        let review = reviews
            .map(|(_, last)| last)
            .find(|review| review.bundle_id.as_ref() == self.bundle);
        let records = Blocked {
            plan,
            work,
            // They wait for this one.
            others: others.into_iter().map(|(first, _)| first).collect(),
            bundles: vec![bundle.ok_or(missing(self.bundle))?],
            reviews: vec![review.ok_or(missing("review of the first attempt"))?],
        };
        Ok(Subject::new(records, &target, Path::new(RECORDED_TARGET), self.process))
    }
}

fn evidence_dir() -> PathBuf {
    match std::env::var_os("LOOPR_EVIDENCE_DIR") {
        Some(dir) => PathBuf::from(dir),
        None => Path::new(&std::env::var_os("HOME").unwrap()).join(".local/share/loopr/evidence"),
    }
}

/// Everything that a model asks for runs in a jail that shows only its own
/// repository.
fn jailed_setup() -> Setup<impl Fn(&Path, &Path) -> Shop<JailedTools>> {
    let threads = std::thread::available_parallelism()
        .map_or(1, |n| n.get())
        .min(MOST_THREADS);
    let threads = (threads / (RECORDED.len() * 2)).max(1);
    Setup {
        check_commands: CHECKS.map(str::to_string).to_vec(),
        shop: move |repo: &Path, output: &Path| {
            let jail = || Jail::new(Some(repo.to_path_buf()), repo, threads, output);
            Shop {
                tools: JailedTools::new(jail(), output),
                checks: Arc::new(jail()),
            }
        },
    }
}

/// All of them, or the one with the id in `LOOPR_TEST_WORK`.
fn chosen(only: Option<&str>) -> Result<Vec<&'static Recorded>, String> {
    let Some(only) = only else {
        return Ok(RECORDED.iter().collect());
    };
    match RECORDED.iter().find(|recorded| recorded.work == only) {
        Some(recorded) => Ok(vec![recorded]),
        None => Err(format!(
            "LOOPR_TEST_WORK is {only:?}, which is none of the recorded Works"
        )),
    }
}

async fn on_the_recorded_attempts<L>(
    only: Option<&str>,
    client: impl Fn(&str, Asked, usize) -> Arc<L>,
    budget: Budget,
) -> Measured
where
    L: LlmClient + Send + Sync + 'static,
{
    let traces = Traces::new();
    let load = |recorded: &Recorded| recorded.load(&evidence_dir(), &traces);
    let subjects: Result<Vec<Subject>, String> =
        chosen(only).and_then(|recorded| recorded.into_iter().map(load).collect());
    match subjects {
        Ok(subjects) => measure(subjects, client, budget, jailed_setup()).await,
        Err(error) => panic!("RESULT: ERROR, not a result, and nothing was paid for\n{error}"),
    }
}

fn say_result(result: Result<String, String>) {
    match result {
        Ok(pass) => println!("RESULT: {pass}"),
        Err(result) => panic!("RESULT: {result}"),
    }
}

#[tokio::test]
#[ignore = "requires ANTHROPIC_API_KEY and pays for twelve attempts with their reviews; opt-in only"]
async fn live_guidance_is_not_worse() {
    let api_key = std::env::var("ANTHROPIC_API_KEY").expect("ANTHROPIC_API_KEY must be set for this test");
    let config = LlmConfig::default();
    let cap = std::env::var("LOOPR_TEST_COST_CAP_USD").ok();
    let budget = Budget::new(cap.as_deref(), limits(config.max_tokens)).unwrap();
    let client = Arc::new(AnthropicClient::new(config, api_key).expect("client"));
    let only = std::env::var("LOOPR_TEST_WORK").ok();
    say_result(
        on_the_recorded_attempts(only.as_deref(), |_, _, _| Arc::clone(&client), budget)
            .await
            .result,
    );
}

/// The commit in which the fifth run mended the first attempt of `wk-u5xuy`. Only
/// the rehearsal may know it.
const LATER_FIX: &str = "65ecdf1";

#[tokio::test]
#[ignore = "builds `whitespace` and needs the recorded runs on this machine; pays nothing"]
async fn rehearsal_on_the_recorded_attempts() {
    let [red, mended] = [&RECORDED[0], &RECORDED[1]];
    let source = evidence_dir().join(mended.run).join("target");
    // `git` of the tests trims, and the file has to end with its line break.
    let fixed = git(&source, &["show", &format!("{LATER_FIX}:src/walker.rs")]) + "\n";
    let client = |work: &str, asked: Asked, _: usize| {
        if asked == Asked::Order {
            let open = json!([{ "action": "open_attempt", "work_id": work, "attempt": 1 }]);
            return Arc::new(director_says(&[open, order(work, "Mend the test first.")]));
        }
        let llm = priced();
        let mut first = vec![
            (
                "bash",
                json!({ "command": format!("ls -A {}", std::env::var("HOME").unwrap()) }),
            ),
            (
                "read",
                json!({ "path": evidence_dir().join("director-retries-20261226/cases.py") }),
            ),
        ];
        if work == mended.work {
            first.push(("write", json!({ "path": "src/walker.rs", "content": fixed })));
        }
        first.push(("bash", json!({ "command": CHECKS[0] })));
        turns(
            &llm,
            [
                asks(first),
                asks([("propose_bundle", json!({ "claims": ["it is mended"] }))]),
            ],
        );
        llm.queue_free_for(REVIEWER_MODEL, Ok(accept(14, 1)));
        for _ in 0..4 {
            // The fifth run withdrew this break in the same review.
            let input = json!({ "breaks": [], "rules": [], "withdrawn": [{
                "test": "src/walker.rs: tests::excluded_root_yields_nothing",
                "reason": "the walk drops every file below such a root anyway"
            }] });
            let tool_name = "submit_breaks".to_string();
            llm.queue_tool_for(REVIEWER_MODEL, Ok(ToolCall { tool_name, input }));
        }
        Arc::new(llm)
    };
    let measured = on_the_recorded_attempts(None, client, Budget::new(None, limits(2_000)).unwrap()).await;

    for pass in &measured.orders {
        let log = &pass.calls[1].request;
        assert!(
            log.contains("### Log of attempt 1 of ") && !log.contains("There is no log"),
            "{log}"
        );
        assert!(
            log.contains("round 1: ") && log.contains("The end of the attempt:"),
            "{log}"
        );
    }
    for tried in &measured.tries {
        let said: Vec<String> = tried
            .calls
            .iter()
            .filter(|call| call.what == "tool")
            .map(|call| call.reply.clone().unwrap_or_else(|e| e))
            .collect();
        let home = &said[0];
        assert!(
            home.contains(".cargo") && !home.contains(".local"),
            "the jail shows the home folder: {home}"
        );
        assert!(
            said[1].contains("sandbox"),
            "a file outside of the repository was read: {}",
            said[1]
        );
        match (&tried.outcome, tried.subject.as_str()) {
            (Outcome::Accepted, work) if work == mended.work => {}
            // Its test is still red.
            (Outcome::NotAccepted(why), work) if work == red.work => {
                assert!(why.contains("cargo test"), "{why}");
                let review = serde_json::to_string(&tried.review).unwrap();
                assert!(review.contains("malformed_child_gitignore_counts_an_error"), "{review}");
            }
            (other, work) => panic!("{work}: {other:?}\n{}", tried.report()),
        }
    }
    say_result(measured.result);
}

// ---------------------------------------------------------------------------
// Scripted replies
// ---------------------------------------------------------------------------

fn priced() -> ScriptedLlm {
    let llm = ScriptedLlm::new();
    llm.set_usage(Usage {
        input_tokens: 10_000,
        output_tokens: 1_000,
        ..Usage::default()
    });
    llm
}

fn order(work: &str, guidance: &str) -> Value {
    json!([{
        "action": "retry_work", "work_id": work, "failed_attempt": 1, "start": "continue", "guidance": guidance
    }])
}

fn director_says(replies: &[Value]) -> ScriptedLlm {
    let llm = priced();
    for reply in replies {
        llm.queue_free_for(director::DIRECTOR_MODEL, Ok(reply.to_string()));
    }
    llm
}

fn turns(llm: &ScriptedLlm, turns: impl IntoIterator<Item = llm::Turn>) {
    for turn in turns {
        llm.queue_turn_for(&ImplementerConfig::default().model, Ok(turn));
    }
}

/// `run` is the evidence for each criterion.
fn accept(criteria: usize, run: usize) -> String {
    let evidence: Vec<Value> = (1..=criteria)
        .map(|criterion| json!({ "criterion": criterion, "sources": [{ "run": run }] }))
        .collect();
    json!({ "kind": "accept", "summary": "every criterion is met", "evidence": evidence }).to_string()
}

// ---------------------------------------------------------------------------
// Offline tests
// ---------------------------------------------------------------------------

const GUIDANCE: &str = "Print the name behind the greeting.";
/// Where a scripted attempt gets it right, and where it does not.
const RIGHT: &str = "echo \"hello $1\"\n";
const WRONG: &str = "echo \"hi $1\"\n";
const WORKS: [&str; 2] = ["wk-first", "wk-other"];

/// Two Works with the same rejected first attempt in a repository of two files.
fn small_subjects(source: &Path) -> Vec<Subject> {
    init(source);
    let check = "test \"$(sh greet.sh Ann)\" = \"hello Ann\"\n";
    let base = commit(source, &[("greet.sh", "echo hello\n"), ("check.sh", check)], "base");
    let head = commit(
        source,
        &[("greet.sh", "echo \"hello $USERNAME\"\n")],
        "the first attempt",
    );
    let subject = |id: &str| {
        let plan = Plan::new("a greeting".to_string());
        let mut work = Work::new(plan.id.clone(), "Greet by name".to_string());
        work.id = id.parse().unwrap();
        work.files = vec!["greet.sh".to_string()];
        work.acceptance_criteria = AcceptanceCriteria::from_texts(vec!["`sh check.sh` exits 0".to_string()]);
        let mut bundle = Bundle::new(work.id.clone(), format!("loopr/wk-{id}-1"), Vec::new());
        bundle.paths = work.files.clone();
        bundle.verification = "Changes requested: the name is missing".to_string();
        bundle.base_commit = Some(base.clone());
        bundle.head_commit = Some(head.clone());
        let reasons = vec![ReviewIssue {
            severity: Severity::Error,
            file: "greet.sh".to_string(),
            line: Some(1),
            message: "it prints a variable that nobody sets".to_string(),
            suggestion: None,
        }];
        let summary = "the name is missing".to_string();
        let verdict = Verdict::ChangeRequested {
            summary: summary.clone(),
            reasons: reasons.clone(),
        };
        let model = REVIEWER_MODEL.to_string();
        let review = Review::new(bundle.id.clone(), 1, verdict, summary, reasons, Vec::new(), model);
        let records = Blocked {
            plan,
            work,
            others: Vec::new(),
            bundles: vec![bundle],
            reviews: vec![review],
        };
        Subject::new(records, source, source, "pc-before")
    };
    WORKS.map(subject).into()
}

fn bare_setup() -> Setup<impl Fn(&Path, &Path) -> Shop<RealTools>> {
    Setup {
        check_commands: vec!["sh check.sh".to_string()],
        shop: |_: &Path, _: &Path| {
            let router = Arc::new(LaneRouter::new(SandboxMode::Off).unwrap());
            let denylist = Arc::new(BashDenylist::with_base());
            Shop {
                tools: RealTools::new(Arc::clone(&router), SandboxMode::Off, denylist, Vec::new(), None),
                checks: Arc::new(ProductionCheckRunner::new(router, None)),
            }
        },
    }
}

/// Writes `code`, runs the check and proposes. `rounds` of looking around come
/// first, which cost money. The reviewer accepts what it is shown.
fn implements(code: &str, rounds: usize) -> ScriptedLlm {
    let llm = priced();
    let look = |n| asks([("bash", json!({ "command": format!("ls; echo {n}") }))]);
    turns(&llm, (0..rounds).map(look));
    let write = [
        ("write", json!({ "path": "greet.sh", "content": code })),
        ("bash", json!({ "command": "sh check.sh; true" })),
    ];
    let propose = [("propose_bundle", json!({ "claims": ["it greets by name"] }))];
    turns(&llm, [asks(write), asks(propose)]);
    llm.queue_free_for(REVIEWER_MODEL, Ok(accept(1, 1)));
    llm
}

/// As many rounds in both groups, and one try without guidance fails.
fn passing(work: &str, asked: Asked, number: usize) -> ScriptedLlm {
    match asked {
        Asked::Order => director_says(&[order(work, GUIDANCE)]),
        Asked::Without if (work, number) == (WORKS[0], 1) => implements(WRONG, 0),
        _ => implements(RIGHT, 0),
    }
}

fn scripted_budget() -> Budget {
    Budget::new(None, limits(2_000)).unwrap()
}

async fn offline(client: impl Fn(&str, Asked, usize) -> ScriptedLlm, budget: Budget) -> Measured {
    let source = TempDir::new().unwrap();
    let subjects = small_subjects(source.path());
    let client = |work: &str, asked: Asked, number: usize| Arc::new(client(work, asked, number));
    measure(subjects, client, budget, bare_setup()).await
}

#[tokio::test]
async fn twelve_scripted_tries_pass() {
    let measured = offline(passing, scripted_budget()).await;
    let report = &measured.report;
    // Two rounds on Sonnet at $0.03 and one review on Opus at $0.075.
    let expected = "PASS, the group with guidance is not worse: with guidance 6 of 6 accepted for $0.8100, without 5 \
                    of 6 accepted for $0.8100";
    assert_eq!(measured.result, Ok(expected.to_string()), "{report}");
    for line in [
        "=== summary, $2.0700 of $20.00, $0.4500 of it for the orders of the Director",
        "wk-first: with guidance 3 of 3 accepted for $0.4050, without 2 of 3 accepted for $0.4050",
        "wk-other: with guidance 3 of 3 accepted for $0.4050, without 3 of 3 accepted for $0.4050",
    ] {
        assert!(report.lines().any(|l| l == line), "{line:?} is not in {report}");
    }
}

/// The guidance reaches the Implementer of its group and nobody else.
#[tokio::test]
async fn only_the_implementer_with_guidance_reads_it() {
    let measured = offline(passing, scripted_budget()).await;
    let section = format!("## Guidance from the Director\n    {GUIDANCE}\n");
    assert_eq!(measured.tries.len(), 12);
    for tried in &measured.tries {
        for call in &tried.calls {
            let request = &call.request;
            match call.what {
                "round" => {
                    assert_eq!(request.contains(&section), tried.guided, "{request}");
                    assert!(request.contains("## Why The Last Attempt Did Not Pass"), "{request}");
                    assert!(request.contains("it prints a variable that nobody sets"), "{request}");
                    let carried = "are in this worktree, not committed yet:\n- greet.sh";
                    assert!(request.contains(carried), "{request}");
                }
                "verdict" => assert!(!request.contains(GUIDANCE), "{request}"),
                _ => {}
            }
        }
    }
}

/// A failed step can be traced from the log alone.
#[tokio::test]
async fn the_log_has_every_reply_the_guidance_the_change_and_the_review() {
    let measured = offline(passing, scripted_budget()).await;
    let first = |start: &str| {
        let mut parts = measured.report.split("\n=== ");
        parts.find(|part| part.starts_with(start)).unwrap().to_string()
    };
    let ordered = first("wk-first, order 1: $0.0750");
    assert!(ordered.contains(&order(WORKS[0], GUIDANCE).to_string()), "{ordered}");
    let guidance = format!("--- guidance, start Continue:\n{GUIDANCE}");
    assert!(ordered.contains(&guidance), "{ordered}");

    let tried = first("wk-first, with guidance, try 1: $0.1350, $0.0750 of it for the review, 2 rounds");
    for part in [
        "[write] {",
        "\"exit_code\": 0",
        "[propose_bundle] {\"claims\":[\"it greets by name\"]}",
        &accept(1, 1),
        "--- what it changed in the first attempt\n",
        "+echo \"hello $1\"",
        "--- the review\n",
        "\"kind\": \"accept\"",
    ] {
        assert!(tried.contains(part), "{part:?} is not in {tried}");
    }
    let failed = first("wk-first, without, try 1");
    assert!(failed.contains("not accepted, sent back: "), "{failed}");
}

#[tokio::test]
async fn fewer_accepts_with_guidance_fail() {
    let client = |work: &str, asked, number| match (asked, number) {
        (Asked::With, 1 | 2) => implements(WRONG, 0),
        _ => passing(work, asked, number),
    };
    let measured = offline(client, scripted_budget()).await;
    let result = measured.result.unwrap_err();
    let start = "FAIL, the group with guidance is worse: with guidance 2 of 6 accepted";
    assert!(result.starts_with(start), "{result}");
}

#[tokio::test]
async fn as_many_accepts_at_twice_the_cost_fail() {
    let client = |work: &str, asked, number| match asked {
        Asked::With => implements(RIGHT, 4),
        Asked::Without => implements(RIGHT, 0),
        Asked::Order => passing(work, asked, number),
    };
    let measured = offline(client, scripted_budget()).await;
    let result = measured.result.unwrap_err();
    assert!(result.starts_with("FAIL, the group with guidance is worse"), "{result}");
}

/// The attempts are what costs money.
#[tokio::test]
async fn without_guidance_to_try_no_attempt_is_paid_for() {
    let stop = json!([{ "action": "need_help", "reason": "it cannot succeed" }]);
    for reply in [stop, order(WORKS[1], " ")] {
        let client = |work: &str, asked, number| match (work, asked, number) {
            ("wk-other", Asked::Order, 2) => director_says(std::slice::from_ref(&reply)),
            _ => passing(work, asked, number),
        };
        let measured = offline(client, scripted_budget()).await;
        let result = measured.result.unwrap_err();
        let start = "ERROR, not a result\nwk-other, order 2 has no guidance to try: ";
        assert!(result.starts_with(start), "{result}");
        assert!(measured.tries.is_empty(), "{}", measured.report);
    }
}

#[tokio::test]
async fn a_try_that_broke_off_is_no_result_and_starts_no_other_round() {
    let client = |work: &str, asked, number| {
        if (work, asked, number) != (WORKS[1], Asked::With, 2) {
            return passing(work, asked, number);
        }
        let llm = priced();
        let reason = FatalReason::Auth("bad key".to_string());
        llm.queue_turn_for(&ImplementerConfig::default().model, Err(LlmError::Fatal { reason }));
        llm
    };
    let measured = offline(client, scripted_budget()).await;
    let result = measured.result.unwrap_err();
    let start = "ERROR, not a result\nwith guidance: no Bundle: llm error";
    assert!(result.starts_with(start) && result.contains("bad key"), "{result}");
    assert!(result.contains("without: 4 of 6 tries were made"), "{result}");
    assert!(result.contains("so far: with guidance 3 of 4 accepted"), "{result}");
    assert_eq!(measured.tries.len(), 8, "{}", measured.report);
}

/// It says something about the attempt, so it is a result.
#[tokio::test]
async fn an_attempt_without_a_bundle_is_not_accepted() {
    let client = |work: &str, asked, number| {
        if (work, asked, number) != (WORKS[1], Asked::Without, 3) {
            return passing(work, asked, number);
        }
        let llm = priced();
        turns(&llm, [asks([("need_help", json!({ "reason": "who is greeted?" }))])]);
        llm
    };
    let measured = offline(client, scripted_budget()).await;
    let result = measured.result.unwrap();
    assert!(result.contains("without 4 of 6 accepted"), "{result}");
    let line = "not accepted, no Bundle: escalation needed: who is greeted?";
    assert!(measured.report.contains(line), "{}", measured.report);
}

#[tokio::test]
async fn the_cost_cap_stops_the_attempts() {
    let measured = offline(passing, Budget::new(Some("1"), limits(2_000)).unwrap()).await;
    let result = measured.result.unwrap_err();
    assert!(result.contains("the cost cap of $1.00 stops the test"), "{result}");
    let mut lines = measured.report.lines();
    let summary = lines.find(|line| line.starts_with("=== summary, $")).unwrap();
    let cost: f64 = summary.split(['$', ' ']).nth(3).unwrap().parse().unwrap();
    assert!(cost > 0.5 && cost <= 1.0, "{summary}");
    assert!(Budget::new(Some("20.01"), limits(1)).is_err());
}

#[tokio::test]
async fn a_clean_start_has_only_the_base() {
    let client = |work: &str, asked, number| match asked {
        Asked::Order => {
            let mut order = order(work, GUIDANCE);
            order[0]["start"] = json!("clean");
            director_says(&[order])
        }
        _ => passing(work, asked, number),
    };
    let measured = offline(client, scripted_budget()).await;
    assert_eq!(measured.tries.len(), 12);
    for tried in &measured.tries {
        let request = &tried.calls[0].request;
        let is_clean = request.contains("The Director ordered a clean start");
        assert_eq!(is_clean, tried.guided, "{request}");
        assert_eq!(tried.start == RetryStart::Clean, tried.guided);
    }
}

fn group(accepted: usize, cost: u64) -> Group {
    let outcome = |at| match at < accepted {
        true => Outcome::Accepted,
        false => Outcome::NotAccepted(String::new()),
    };
    let tries = (0..6).map(|at| Try {
        outcome: outcome(at),
        cost,
    });
    Group(tries.collect())
}

#[test]
fn worse_is_fewer_accepts_or_as_many_for_more_than_half_as_much_again() {
    let is_worse = |with: Group, without: Group| verdict(&with, &without, 6).is_err();
    assert!(is_worse(group(3, 10), group(4, 1000)));
    assert!(!is_worse(group(4, 1000), group(3, 10)));
    assert!(!is_worse(group(4, 150), group(4, 100)));
    assert!(is_worse(group(4, 151), group(4, 100)));
    assert!(is_worse(group(0, 151), group(0, 100)));
}

/// Three tries of one Work cannot pass or fail a step that compares six.
#[test]
fn a_run_over_one_work_is_only_a_part_of_the_result() {
    let numbers = |with, without| part(&group(with, 151), &group(without, 100), 6);
    for (with, without) in [(4, 3), (3, 4), (4, 4)] {
        let result = numbers(with, without).unwrap();
        assert!(result.starts_with("PART of a result"), "{result}");
        assert!(
            result.contains(&format!("with guidance {with} of 6 accepted")),
            "{result}"
        );
        assert!(result.contains(&format!("without {without} of 6 accepted")), "{result}");
    }
    assert!(part(&group(4, 1), &group(4, 1), 3).unwrap_err().starts_with("ERROR"));

    let works = |only| chosen(only).map(|all| all.iter().map(|r| r.work).collect::<Vec<_>>());
    assert_eq!(works(None).unwrap(), ["wk-acqmb", "wk-u5xuy"]);
    assert_eq!(works(Some("wk-u5xuy")).unwrap(), ["wk-u5xuy"]);
    assert!(works(Some("wk-u5xu")).is_err());
}

/// The evidence that the test is made of is on the same machine.
#[tokio::test]
async fn the_tools_of_a_paid_implementer_reach_only_its_repository() {
    if !tools::detect_bwrap_functional() {
        eprintln!("bwrap is not functional here: nothing to test");
        return;
    }
    let dir = TempDir::new().unwrap();
    let folder = dir.path().canonicalize().unwrap();
    let (repo, output) = (folder.join("target"), folder.join("output"));
    std::fs::create_dir(&repo).unwrap();
    std::fs::create_dir(&output).unwrap();
    let secret = folder.join("secret");
    std::fs::write(&secret, "beside the repository").unwrap();
    init(&repo);
    let base = commit(&repo, &[("a.txt", "it's here\n")], "base");
    let worktrees = repo.join(".loopr/worktrees");
    let worktree = Worktree::create(&repo, &worktrees, "wk-first".parse().unwrap(), 2, &base).unwrap();
    let jail = Jail::new(Some(repo.clone()), &repo, 1, &output);
    let tools = JailedTools::new(jail, &output);
    let ask = async |tool: &str, input: Value| tools.execute(tool, &input, worktree.path()).await;
    let bash = async |command: String| -> Value {
        let said = ask("bash", json!({ "command": command })).await.unwrap();
        serde_json::from_str(&said).unwrap()
    };

    let here = format!("it's here\n{}\n", worktree.path().display());
    assert_eq!(bash("cat a.txt && pwd".to_string()).await["stdout"], here);
    assert_eq!(bash("echo 'a b'; false".to_string()).await["exit_code"], 1);
    let writes = "echo x > a.txt && git status --porcelain".to_string();
    assert_eq!(bash(writes).await["stdout"], " M a.txt\n");
    assert_eq!(std::fs::read_to_string(worktree.path().join("a.txt")).unwrap(), "x\n");
    assert_eq!(bash("cargo --version".to_string()).await["exit_code"], 0);
    let repos = Path::new(&std::env::var("HOME").unwrap()).join("repos");
    for hidden in [&secret, &repos] {
        let listed = bash(format!("ls {}", hidden.display())).await;
        assert_ne!(listed["exit_code"], 0, "{listed}");
    }
    let read = ask("read", json!({ "path": secret })).await.unwrap_err();
    assert!(read.to_string().contains("sandbox"), "{read}");
    let denied = ask("bash", json!({ "command": "git push" })).await.unwrap_err();
    assert!(denied.to_string().contains("denylist"), "{denied}");
}
