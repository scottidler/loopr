//! Do the breaks find the tests that cannot fail? Both Works of the fourth
//! `whitespace` run (`20261225-225637`), three reviews each, through the whole
//! `run_reviewer`: the verdict, the breaks, and the checks on the broken code.
//! `judge/breaks.rs` has the pass conditions, operator step 2 of
//! `docs/plan/2026-12-26-plan-to-trusted-branch.md`.
//!
//! The live test calls a paid API (six Opus reviews with breaks) and is ignored
//! by default:
//!
//! ```text
//! cargo test -p agents --test live_reviewer_breaks -- --ignored --exact --nocapture live_breaks_find_the_weak_tests
//! ```
//!
//! It ends in PASS, or fails with FAIL or ERROR and what caused it. A review that
//! does not accept never runs the breaks, so it is an ERROR and no result.
//!
//! - `LOOPR_TEST_COST_CAP_USD`: the most that the six reviews may cost together,
//!   10 by default.
//! - `LOOPR_EVIDENCE_DIR`: where the recorded run is, `~/.local/share/loopr/evidence`
//!   by default. It is only read.
//! - It needs `bwrap`, the toolchain that `whitespace` pins and its crates in
//!   `~/.cargo`, because the checks run without the network, and 4 GB in `$TMPDIR`.
//!
//! `rehearsal_with_scripted_replies` is the same on the same checkouts, for free.
//! The offline tests have the replies and the output of the checks recorded.
//!
//! Fixtures (`fixtures/reviewer-breaks/`): `reviewer-3.json`, `author-4.json` and
//! `second-2.json` are replies of the measurement with the true output of the
//! tests. `second-work/` is the second Work, commit `979d672`.

#![allow(clippy::unwrap_used)]

use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Arc;
use std::time::{Duration, Instant};

use serde_json::{Value, json};
use tempfile::TempDir;
use tokio::task::JoinSet;

use agents::CheckRunner;
use domain::{
    BreakOutcome, BreakResult, Plan, PlanRule, Review, RuleResult, RuleStatus, Verdict, WorkStatus, verdict_kind,
};
use llm::{
    AnthropicClient, FatalReason, LlmClient, LlmConfig, LlmError, Message, RetryableReason, ScriptedLlm, ToolCall,
    ToolSchema, Usage,
};
use tools::env::scrubbed;

use breaks::{FIRST, Key, Outcome, REVIEWS, SECOND, outcome, rules_report, status_name, verdict};
use jail::Jail;
use paid::{Budget, Call, Calls, Limits, Paid};
use recorded::{BASE, CODE, Recorded, Replay, recorded};
use repo::{commit, git, init};
use saved::{REVIEWER_MODEL, SavedBundle, SavedWork};

#[path = "../judge/breaks.rs"]
mod breaks;
#[path = "../judge/jail.rs"]
mod jail;
#[path = "../judge/paid.rs"]
mod paid;
#[path = "common/price.rs"]
mod price;
#[path = "common/recorded.rs"]
mod recorded;
#[path = "common/repo.rs"]
mod repo;
#[path = "common/saved.rs"]
mod saved;

const MOST_THREADS: usize = 32;

/// As in the run, but `--no-fail-fast`: without it cargo stops at the first test
/// binary that fails.
const CHECKS: [&str; 2] = [
    "cargo test --all-features --no-fail-fast",
    "cargo clippy --all-targets --all-features -- -D warnings",
];

fn limits(longest_reply: u32) -> Limits {
    Limits {
        dollars: 10.0,
        most_dollars: 20.0,
        most_calls: usize::MAX,
        longest_reply,
    }
}

const PLAN: &str = include_str!("../../decomposer/tests/fixtures/whitespace-goal.md");
/// Number and line of the plan's goals and non-goals.
const GOALS: [(usize, usize); 4] = [(13, 36), (14, 37), (15, 38), (16, 39)];
const NON_GOALS: [(usize, usize); 6] = [(17, 43), (18, 44), (19, 45), (20, 46), (21, 47), (22, 48)];

/// A Work of the run.
struct Subject {
    key: Key,
    work: &'static str,
    bundle: &'static str,
    /// As today's decomposer gave them out: 13 to 22 for the first Work, and in
    /// five of six runs 22 for the second one too.
    rules: &'static [usize],
    /// The Works that were done before it.
    done: &'static [&'static str],
    /// Its worktree in the run.
    place: &'static str,
    base: &'static str,
    head: &'static str,
}

const FIRST_WORK: &str = include_str!("fixtures/reviewer-plan-text/work.json");

static SUBJECTS: [Subject; 2] = [
    Subject {
        key: FIRST,
        work: FIRST_WORK,
        bundle: include_str!("fixtures/reviewer-plan-text/recorded/bundle.json"),
        rules: &[13, 14, 15, 16, 17, 18, 19, 20, 21, 22],
        done: &[],
        place: "/tmp/run/target/.loopr/worktrees/wk-wc3te-1",
        base: "c5aa1da20f6735f99392f8d60be1cc0b13ffc2a5",
        head: "da11bdba4d5c0ce42c7f6ba880d7fe6f28fca0c1",
    },
    Subject {
        key: SECOND,
        work: include_str!("fixtures/reviewer-breaks/second-work/work.json"),
        bundle: include_str!("fixtures/reviewer-breaks/second-work/bundle.json"),
        rules: &[22],
        done: &[FIRST_WORK],
        place: "/tmp/run/target/.loopr/worktrees/wk-o8kvj-1",
        base: "f4816f4091f873b35d10ae226f242fd5f0f571d3",
        head: "979d672c03b4a165c7a8c03467da3c0feeb294db",
    },
];

impl Subject {
    fn rules(&self) -> Vec<PlanRule> {
        let goals = GOALS.iter().map(|(number, line)| (number, line, "Goals"));
        let non_goals = NON_GOALS.iter().map(|(number, line)| (number, line, "Non-Goals"));
        goals
            .chain(non_goals)
            .filter(|(number, ..)| self.rules.contains(number))
            .map(|(number, line, heading)| PlanRule {
                number: *number,
                text: PLAN
                    .lines()
                    .nth(line - 1)
                    .unwrap()
                    .strip_prefix("- ")
                    .unwrap()
                    .to_string(),
                heading: heading.to_string(),
            })
            .collect()
    }

    fn bundle(&self) -> SavedBundle {
        serde_json::from_str(self.bundle).unwrap()
    }
}

struct Checkout {
    dir: PathBuf,
    base: String,
    head: String,
}

/// One review that is to be made.
struct Job<L> {
    /// In `SUBJECTS`.
    subject: usize,
    round: usize,
    checkout: Checkout,
    runner: Arc<dyn CheckRunner>,
    client: L,
}

/// A review that has ended.
struct Reviewed {
    subject: usize,
    round: usize,
    calls: Vec<Call>,
    verdict: Result<Verdict, String>,
    review: Option<Review>,
    took: Duration,
    outcome: Outcome,
}

async fn review<L>(job: Job<L>, budget: Arc<Budget>) -> Reviewed
where
    L: LlmClient + Send + Sync + 'static,
{
    let subject = &SUBJECTS[job.subject];
    let plan = Plan::new(PLAN.to_string());
    let work = |json: &str| serde_json::from_str::<SavedWork>(json).unwrap().into_work(&plan.id);
    let mut reviewed_work = work(subject.work);
    reviewed_work.rules = subject.rules();
    let done = subject.done.iter().map(|json| {
        let mut done = work(json);
        done.status = WorkStatus::Done;
        done
    });
    let submission = saved::Submission {
        checkout: job.checkout.dir,
        base: job.checkout.base,
        head: job.checkout.head,
        others: done.collect(),
        work: reviewed_work,
        plan,
        bundle: subject.bundle(),
        check_commands: CHECKS.map(str::to_string).to_vec(),
        check_runner: job.runner,
    };
    let calls = Calls::default();
    let client = Paid {
        inner: job.client,
        budget,
        calls: Arc::clone(&calls),
        free_call: "verdict",
    };
    let started = Instant::now();
    // In a task of its own, so that a panic loses neither the replies nor their cost.
    let (verdict, review) = match tokio::spawn(saved::run(submission, client)).await {
        Ok(ended) => ended,
        Err(panic) => (Err(format!("the review panicked: {panic}")), None),
    };
    Reviewed {
        subject: job.subject,
        round: job.round,
        calls: std::mem::take(&mut *calls.lock().unwrap()),
        outcome: outcome(&verdict, review.as_ref()),
        verdict,
        review,
        took: started.elapsed(),
    }
}

/// All reviews at the same time. Each is printed as it ends, and nothing is
/// asserted before the last. The first value is all that was printed.
async fn measure<L>(jobs: Vec<Job<L>>, budget: Budget) -> (String, Result<String, String>)
where
    L: LlmClient + Send + Sync + 'static,
{
    let budget = Arc::new(budget);
    let mut running = JoinSet::new();
    for job in jobs {
        running.spawn(review(job, Arc::clone(&budget)));
    }

    let mut report = String::new();
    let mut say = |text: String| {
        println!("{text}");
        report.push_str(&text);
        report.push('\n');
    };
    let mut ended: Vec<Reviewed> = Vec::new();
    while let Some(reviewed) = running.join_next().await {
        let reviewed = reviewed.unwrap();
        say(reviewed.report());
        ended.push(reviewed);
    }
    ended.sort_by_key(|reviewed| (reviewed.subject, reviewed.round));

    let cost: u64 = ended.iter().map(Reviewed::cost_micros).sum();
    say(format!(
        "\n=== summary, ${:.4} of ${:.2}",
        cost as f64 / 1e6,
        budget.cap_dollars()
    ));
    let mut works = Vec::new();
    for (at, subject) in SUBJECTS.iter().enumerate() {
        let of_work: Vec<&Reviewed> = ended.iter().filter(|reviewed| reviewed.subject == at).collect();
        of_work.iter().for_each(|reviewed| say(reviewed.in_short()));
        let reviews: Vec<Review> = of_work.iter().filter_map(|reviewed| reviewed.review.clone()).collect();
        rules_report(&reviews).into_iter().for_each(&mut say);
        let outcomes: Vec<Outcome> = of_work.iter().map(|reviewed| reviewed.outcome.clone()).collect();
        works.push((&subject.key, outcomes));
    }
    (report, verdict(&works))
}

/// All that a person needs to check the judge.
impl Reviewed {
    fn cost_micros(&self) -> u64 {
        self.calls.iter().map(|call| call.cost).sum()
    }

    fn in_short(&self) -> String {
        let said = match &self.outcome {
            Outcome::NoBreaks(why) => format!("the breaks never ran: {why}"),
            Outcome::Error(why) => format!("no review: {why}"),
            Outcome::Judged(tests) => {
                let named = |wanted: BreakOutcome| {
                    let names = tests.iter().filter(|(_, outcome)| *outcome == wanted);
                    names.map(|(name, _)| name.as_str()).collect::<Vec<_>>()
                };
                format!(
                    "{} caught, weak: [{}], unclear: [{}]",
                    named(BreakOutcome::Caught).len(),
                    named(BreakOutcome::Weak).join(", "),
                    named(BreakOutcome::Unclear).join(", ")
                )
            }
        };
        format!(
            "{}, review {}: ${:.4}, {said} ({}s)",
            SUBJECTS[self.subject].key.work,
            self.round,
            self.cost_micros() as f64 / 1e6,
            self.took.as_secs()
        )
    }

    fn report(&self) -> String {
        let mut out = format!("\n=== {}", self.in_short());
        for (at, call) in self.calls.iter().enumerate() {
            out.push_str(&call.in_full(at + 1));
        }
        out.push_str(&match &self.verdict {
            Ok(verdict) => format!("\n--- the harness's verdict: {}", verdict_kind(verdict)),
            Err(error) => format!("\n--- the review failed: {error}"),
        });
        if let Some(review) = &self.review {
            out.push_str(&format!("\n{}", review.summary));
            for note in &review.breaks_notes {
                out.push_str(&format!("\nnote: {note}"));
            }
            for brk in &review.breaks {
                out.push_str(&format!("\n--- {}", break_in_full(brk)));
            }
            for rule in &review.rules {
                out.push_str(&format!("\n--- {}", rule_in_full(rule)));
            }
        }
        out
    }
}

fn break_in_full(brk: &BreakResult) -> String {
    let checks: Vec<String> = brk
        .checks
        .iter()
        .map(|check| {
            check
                .exit_code
                .map_or("no verdict".to_string(), |code| code.to_string())
        })
        .collect();
    let mut out = format!(
        "{:?}: {}, checks exited with [{}]\nbehaviour: {}",
        brk.outcome,
        brk.test,
        checks.join(", "),
        brk.behaviour
    );
    if let Some(reason) = &brk.reason {
        out.push_str(&format!("\nreason: {reason}"));
    }
    if !brk.old.is_empty() {
        out.push_str(&format!("\n{}\nold:\n{}\nnew:\n{}", brk.file, brk.old, brk.new));
    }
    // A caught break has the failure in it, and a weak one only green lines.
    if brk.outcome != BreakOutcome::Weak && !brk.output_tail.is_empty() {
        out.push_str(&format!("\noutput:\n{}", brk.output_tail.trim_end()));
    }
    out
}

fn rule_in_full(rule: &RuleResult) -> String {
    let mut out = format!(
        "rule [{}] ({}) {}: {}\nwhy: {}",
        rule.rule.number,
        rule.rule.heading,
        rule.rule.text,
        status_name(rule.status),
        rule.why
    );
    if let Some(proof) = &rule.proof {
        out.push_str(&format!("\nits edit: {}", break_in_full(proof)));
    }
    out
}

// ---------------------------------------------------------------------------
// Live test
// ---------------------------------------------------------------------------

#[tokio::test]
#[ignore = "requires ANTHROPIC_API_KEY and pays for six Opus reviews with breaks; opt-in only"]
async fn live_breaks_find_the_weak_tests() {
    let api_key = std::env::var("ANTHROPIC_API_KEY").expect("ANTHROPIC_API_KEY must be set for this test");
    let config = LlmConfig {
        model: REVIEWER_MODEL.to_string(),
        ..LlmConfig::default()
    };
    let cap = std::env::var("LOOPR_TEST_COST_CAP_USD").ok();
    let budget = Budget::new(cap.as_deref(), limits(config.max_tokens)).unwrap();
    let client = Arc::new(AnthropicClient::new(config, api_key).expect("client"));
    on_the_recorded_code(budget, |_, _| Arc::clone(&client)).await;
}

#[tokio::test]
#[ignore = "builds `whitespace` and needs the recorded run on this machine; pays nothing"]
async fn rehearsal_with_scripted_replies() {
    on_the_recorded_code(scripted_budget(), passing).await;
}

async fn on_the_recorded_code<L>(budget: Budget, client: impl Fn(usize, usize) -> L)
where
    L: LlmClient + Send + Sync + 'static,
{
    let dir = TempDir::new().unwrap();
    let started = Instant::now();
    let checkouts = match checkouts(dir.path()).await {
        Ok(checkouts) => checkouts,
        Err(error) => panic!("RESULT: ERROR, not a result, and nothing was paid for\n{error}"),
    };
    println!("the checkouts are built after {}s", started.elapsed().as_secs());
    let jobs = checkouts.into_iter().map(|(subject, round, checkout, jail)| Job {
        subject,
        round,
        checkout,
        runner: Arc::new(jail),
        client: client(subject, round),
    });
    let (_, result) = measure(jobs.collect(), budget).await;
    match result {
        Ok(pass) => println!("RESULT: {pass}"),
        Err(result) => panic!("RESULT: {result}"),
    }
}

/// One checkout per review, with a warm build cache. The checks of each Work
/// have passed in the one that the others are copies of.
async fn checkouts(dir: &Path) -> Result<Vec<(usize, usize, Checkout, Jail)>, String> {
    let evidence = match std::env::var_os("LOOPR_EVIDENCE_DIR") {
        Some(dir) => PathBuf::from(dir),
        None => Path::new(&std::env::var_os("HOME").unwrap()).join(".local/share/loopr/evidence"),
    };
    let run = evidence.join("whitespace-run-20261225-225637/target");
    if !run.join(".git").is_dir() {
        return Err(format!("the recorded run is not at {}", run.display()));
    }
    let threads = std::thread::available_parallelism()
        .map_or(1, |n| n.get())
        .min(MOST_THREADS);
    let threads = (threads / (SUBJECTS.len() * REVIEWS)).max(1);
    let jail = |subject: &Subject| Jail::new(None, subject.place, threads, dir);
    let path = |at: usize, round: usize| dir.join(format!("work-{}-{round}", at + 1));

    let prepare = async |at: usize| {
        let subject = &SUBJECTS[at];
        let first = path(at, 1);
        let (from, to) = (run.to_str().unwrap(), first.to_str().unwrap());
        git(dir, &["clone", "-q", "--no-hardlinks", "--no-checkout", from, to]);
        git(&first, &["checkout", "-q", "--detach", subject.head]);
        for check in jail(subject).run(&first, &CHECKS.map(str::to_string)).await {
            if check.exit_code != 0 || check.environment_error.is_some() {
                return Err(format!(
                    "{}: `{}` does not pass without a break: {}\n{}",
                    subject.key.work,
                    check.command,
                    check.environment_error.unwrap_or_default(),
                    check.combined_output
                ));
            }
        }
        for round in 2..=REVIEWS {
            let copied = scrubbed(Command::new("cp"))
                .args(["-a", "--reflink=auto"])
                .args([&first, &path(at, round)])
                .status();
            if !copied.as_ref().is_ok_and(|status| status.success()) {
                return Err(format!("copying {} failed: {copied:?}", first.display()));
            }
        }
        Ok(())
    };
    let (first, second) = tokio::join!(prepare(0), prepare(1));
    first.and(second)?;

    let mut checkouts = Vec::new();
    for (at, subject) in SUBJECTS.iter().enumerate() {
        for round in 1..=REVIEWS {
            let checkout = Checkout {
                dir: path(at, round),
                base: subject.base.to_string(),
                head: subject.head.to_string(),
            };
            checkouts.push((at, round, checkout, jail(subject)));
        }
    }
    Ok(checkouts)
}

// ---------------------------------------------------------------------------
// Scripted replies
// ---------------------------------------------------------------------------

const REVIEWER: &str = include_str!("fixtures/reviewer-breaks/reviewer-3.json");
const AUTHOR: &str = include_str!("fixtures/reviewer-breaks/author-4.json");
const SECOND_REVIEWER: &str = include_str!("fixtures/reviewer-breaks/second-2.json");

/// By Work: the same edit has another output when `tests/gitignore.rs` is there.
const RECORDED_BREAKS: [&[&str]; 2] = [&[REVIEWER, AUTHOR], &[SECOND_REVIEWER]];

/// The evidence that the reviewer of the run cited, by criterion.
const EVIDENCE: [&[(&str, u32)]; 2] = [
    &[
        ("run", 6),
        ("run", 7),
        ("run", 8),
        ("run", 9),
        ("run", 6),
        ("run", 6),
        ("check", 1),
        ("check", 1),
        ("run", 5),
        ("check", 2),
    ],
    &[
        ("check", 1),
        ("run", 6),
        ("run", 7),
        ("run", 7),
        ("run", 7),
        ("run", 5),
        ("run", 5),
        ("run", 5),
    ],
];

fn accept(subject: usize) -> String {
    let evidence: Vec<Value> = EVIDENCE[subject]
        .iter()
        .enumerate()
        .map(|(at, (kind, number))| json!({"criterion": at + 1, "sources": [{*kind: number}]}))
        .collect();
    json!({"kind": "accept", "summary": "every criterion is met", "evidence": evidence}).to_string()
}

fn entry(brk: &Recorded) -> Value {
    json!({"test": brk.test, "behaviour": "as its name says", "file": brk.file, "old": brk.old, "new": brk.new})
}

fn named<'a>(breaks: &'a [Recorded], test: &str) -> &'a Recorded {
    breaks.iter().find(|brk| brk.test == test).unwrap()
}

/// What the reviewer names for the first Work. `dash_compiles`: the break of
/// `dash_root_is_a_path_not_stdin` is the author's, because the reviewer's does
/// not compile.
fn first_breaks(dash_compiles: bool) -> Value {
    let (reviewer, author) = (recorded(REVIEWER), recorded(AUTHOR));
    let dash = "dash_root_is_a_path_not_stdin";
    let breaks: Vec<Value> = reviewer
        .iter()
        .map(|brk| match brk.test == dash && dash_compiles {
            true => entry(named(&author, dash)),
            false => entry(brk),
        })
        .collect();
    let tested = |rule: usize, test: &str| {
        let mut entry = entry(named(&reviewer, test));
        entry["rule"] = json!(format!("[{rule}]"));
        entry["status"] = json!("tested");
        entry["why"] = json!("the edit violates it");
        entry
    };
    let without =
        |rule: usize, status: &str| json!({"rule": rule.to_string(), "status": status, "why": "a named root"});
    let rules = json!([
        tested(13, "gitignored_dir_is_skipped"),
        tested(14, "tracked_ignored_file_is_still_found"),
        // Its edit stays green.
        tested(15, "excluded_root_yields_nothing"),
        without(16, "untested"),
        without(17, "not_testable"),
        without(18, "untested"),
        without(19, "untested"),
        without(20, "untested"),
        without(21, if dash_compiles { "untested" } else { "not_testable" }),
        without(22, "not_testable"),
    ]);
    json!({"breaks": breaks, "rules": rules})
}

fn second_breaks() -> Value {
    let breaks: Vec<Value> = recorded(SECOND_REVIEWER).iter().map(entry).collect();
    json!({"breaks": breaks, "rules": [{"rule": "22", "status": "not_testable", "why": "work in other repos"}]})
}

fn scripted(verdict: &str, breaks: &[Value]) -> ScriptedLlm {
    let llm = ScriptedLlm::new();
    llm.set_usage(Usage {
        input_tokens: 20_000,
        output_tokens: 2_000,
        ..Usage::default()
    });
    llm.queue_free(Ok(verdict.to_string()));
    for input in breaks {
        llm.queue_tool_for(
            REVIEWER_MODEL,
            Ok(ToolCall {
                tool_name: "submit_breaks".to_string(),
                input: input.clone(),
            }),
        );
    }
    llm
}

fn nothing_more() -> Value {
    json!({"breaks": [], "rules": []})
}

/// Just enough for a PASS: in the third review of the first Work the break of
/// one known weak test does not compile.
fn passing(subject: usize, round: usize) -> ScriptedLlm {
    let verdict = accept(subject);
    match (subject, round) {
        (0, 3) => scripted(&verdict, &[first_breaks(false), nothing_more()]),
        (0, _) => scripted(&verdict, &[first_breaks(true)]),
        _ => scripted(&verdict, &[second_breaks(), nothing_more()]),
    }
}

fn scripted_budget() -> Budget {
    Budget::new(None, limits(20_000)).unwrap()
}

// ---------------------------------------------------------------------------
// Offline tests
// ---------------------------------------------------------------------------

/// Both Works, with the recorded code and the recorded output of the checks.
async fn offline(client: impl Fn(usize, usize) -> ScriptedLlm, budget: Budget) -> (String, Result<String, String>) {
    let dir = TempDir::new().unwrap();
    let mut jobs = Vec::new();
    for (at, subject) in SUBJECTS.iter().enumerate() {
        for round in 1..=REVIEWS {
            let repo = dir.path().join(format!("{at}-{round}"));
            std::fs::create_dir(&repo).unwrap();
            init(&repo);
            let mut base = commit(&repo, &BASE, "base");
            let mut head = commit(&repo, &CODE, "first Work");
            if at == 1 {
                let tests = include_str!("fixtures/reviewer-breaks/second-work/gitignore.rs.txt");
                (base, head) = (head, commit(&repo, &[("tests/gitignore.rs", tests)], "second Work"));
            }
            let checks = subject.bundle().checks.into_iter();
            jobs.push(Job {
                subject: at,
                round,
                checkout: Checkout { dir: repo, base, head },
                runner: Arc::new(Replay {
                    breaks: RECORDED_BREAKS[at].iter().copied().flat_map(recorded).collect(),
                    unbroken: checks.map(|check| (check.exit_code, check.output)).collect(),
                }),
                client: client(at, round),
            });
        }
    }
    measure(jobs, budget).await
}

#[tokio::test]
async fn six_scripted_reviews_pass() {
    let (report, result) = offline(passing, scripted_budget()).await;
    assert_eq!(result, Ok("PASS on both Works".to_string()), "{report}");

    // Sixteen calls: two per review, and a second request in four of them.
    let expected = [
        "=== summary, $2.4000 of $10.00",
        "first Work, review 1: $0.3000, 6 caught, weak: [non_git_dir_scans_everything, \
         excluded_root_yields_nothing, dash_root_is_a_path_not_stdin], unclear: []",
        "first Work, review 3: $0.4500, 6 caught, weak: [non_git_dir_scans_everything, \
         excluded_root_yields_nothing], unclear: [dash_root_is_a_path_not_stdin]",
        "second Work, review 2: $0.4500, 5 caught, weak: [non_git_dir_check_exits_one], unclear: \
         [same_file_not_ignored_check_exits_one]",
        "rules: 30 of 30 statuses came back",
        "  [13] 3 of 3 agree: tested, tested, tested",
        "  [15] 3 of 3 agree: untested, untested, untested",
        "  [21] 2 of 3 agree: untested, untested, not testable",
        "rules: 3 of 3 statuses came back",
    ];
    for line in expected {
        assert!(
            report.lines().any(|l| l.starts_with(line)),
            "{line:?} is not in {report}"
        );
    }
}

#[tokio::test]
async fn every_reply_and_every_break_is_in_the_report() {
    let (report, _) = offline(passing, scripted_budget()).await;
    let first = report
        .split("\n=== ")
        .find(|part| part.starts_with("first Work, review 1"))
        .unwrap();
    assert!(first.contains(&accept(0)), "{first}");
    assert!(
        first.contains(&serde_json::to_string_pretty(&first_breaks(true)).unwrap()),
        "{first}"
    );
    let author = recorded(AUTHOR);
    let dash = named(&author, "dash_root_is_a_path_not_stdin");
    let parts = [
        "--- the harness's verdict: change_requested",
        "--- Weak: tests::dash_root_is_a_path_not_stdin, checks exited with [0, 0]",
        &format!("old:\n{}\nnew:\n{}", dash.old, dash.new),
        "--- Caught: tests::no_gitignore_scans_ignored_dir, checks exited with [101, 0]",
        "test walker::tests::no_gitignore_scans_ignored_dir ... FAILED",
        "--- rule [15] (Goals) Never scan or rewrite a file that today's walk skips (subset): untested",
        "its edit: Weak: excluded_root_yields_nothing",
        "--- rule [20] (Non-Goals) Reading `.ignore`",
    ];
    for part in parts {
        assert!(first.contains(part), "{part:?} is not in {first}");
    }
}

/// The key names what the harness lists by itself, and the reviewer is asked
/// for the tests and the rules in one request.
#[tokio::test]
async fn one_request_has_the_tests_and_the_rules_of_a_work() {
    let dir = TempDir::new().unwrap();
    init(dir.path());
    let base = commit(dir.path(), &BASE, "base");
    let head = commit(dir.path(), &CODE, "first Work");
    let job = Job {
        subject: 0,
        round: 1,
        checkout: Checkout {
            dir: dir.path().to_path_buf(),
            base,
            head,
        },
        runner: Arc::new(Replay {
            breaks: RECORDED_BREAKS[0].iter().copied().flat_map(recorded).collect(),
            unbroken: vec![(0, String::new()), (0, String::new())],
        }),
        client: passing(0, 1),
    };
    let reviewed = review(job, Arc::new(scripted_budget())).await;
    assert_eq!(reviewed.calls.len(), 2);
    let request = &reviewed.calls[1].request;
    for test in FIRST.tests {
        assert!(
            request.contains(&format!("\nsrc/walker.rs: tests::{test}\n")),
            "{test} in {request}"
        );
    }
    let listed = request
        .lines()
        .filter(|line| line.starts_with("src/walker.rs: tests::"));
    assert_eq!(listed.count(), FIRST.tests.len());
    let rule = "\n[15] (Goals) Never scan or rewrite a file that today's walk skips (subset)\n";
    assert!(request.contains(rule), "{request}");
    assert!(request.contains("\n[22] (Non-Goals) Dropping the"), "{request}");
}

#[tokio::test]
async fn a_known_weak_test_that_is_missed_twice_fails() {
    let client = |subject, round| match (subject, round) {
        (0, 1) => passing(0, 3),
        _ => passing(subject, round),
    };
    let (report, result) = offline(client, scripted_budget()).await;
    let expected = "FAIL\nfirst Work: `dash_root_is_a_path_not_stdin` is weak in 1 reviews, not in 2";
    assert_eq!(result, Err(expected.to_string()), "{report}");
}

#[tokio::test]
async fn a_review_that_does_not_accept_is_an_error_and_no_result() {
    let refusal = json!({
        "kind": "change_requested",
        "summary": "the symlink is followed",
        "reasons": [{"severity": "error", "file": "src/walker.rs", "message": "the symlink is followed"}],
    });
    let client = |subject, round| match (subject, round) {
        (0, 2) => scripted(&refusal.to_string(), &[]),
        _ => passing(subject, round),
    };
    let (report, result) = offline(client, scripted_budget()).await;
    let expected = "ERROR, not a result\nfirst Work, review 2: the breaks never ran: did not accept: the symlink \
                    is followed";
    assert_eq!(result, Err(expected.to_string()), "{report}");
}

#[tokio::test]
async fn an_api_error_is_no_result() {
    let client = |subject, round| {
        if (subject, round) != (1, 3) {
            return passing(subject, round);
        }
        let llm = scripted(&accept(1), &[]);
        llm.queue_tool_for(
            REVIEWER_MODEL,
            Err(LlmError::Fatal {
                reason: FatalReason::Auth("bad key".to_string()),
            }),
        );
        llm
    };
    let (report, result) = offline(client, scripted_budget()).await;
    let result = result.unwrap_err();
    assert!(
        result.starts_with("ERROR, not a result\nsecond Work, review 3: no review: llm error"),
        "{result}"
    );
    assert!(result.contains("bad key"), "{result}");
    assert!(report.contains("no usable reply: fatal LLM call failure"), "{report}");
}

/// A pass takes sixteen calls at $0.15.
#[tokio::test]
async fn the_cost_cap_stops_all_reviews() {
    let (report, result) = offline(passing, Budget::new(Some("0.60"), limits(2_000)).unwrap()).await;
    let result = result.unwrap_err();
    assert!(result.starts_with("ERROR, not a result\n"), "{result}");
    assert!(result.contains("the cost cap of $0.60 stops the test"), "{result}");
    let summary = report.lines().find(|line| line.starts_with("=== summary, $")).unwrap();
    let cost: f64 = summary.split(['$', ' ']).nth(3).unwrap().parse().unwrap();
    assert!(cost > 0.0 && cost <= 0.60, "{summary}");
}

#[test]
fn a_cost_cap_is_a_number_up_to_twenty_dollars() {
    assert_eq!(scripted_budget().cap_dollars(), 10.0);
    assert_eq!(Budget::new(Some("3.5"), limits(1)).unwrap().cap_dollars(), 3.5);
    for refused in ["", "ten", "0", "-1", "NaN", "20.01"] {
        assert!(Budget::new(Some(refused), limits(1)).is_err(), "{refused:?}");
    }
}

/// What a call without a result counts. Nobody knows what the API did for it, so it is the
/// most that it can cost, unless the API has refused it before any work.
#[tokio::test]
async fn a_call_without_a_result_costs_the_most_that_it_can() {
    let network = |detail: &str| RetryableReason::Network {
        detail: detail.to_string(),
    };
    let malformed = RetryableReason::MalformedBody {
        detail: "EOF".to_string(),
    };
    let retryable = |reason| LlmError::Retryable { reason };
    let fatal = |reason| LlmError::Fatal { reason };
    let most = 500_000;
    for (error, cost) in [
        (retryable(network("timed out")), most),
        (retryable(network("the stream broke off")), most),
        (retryable(malformed), most),
        (retryable(RetryableReason::ServerError { status: 500 }), most),
        (retryable(RetryableReason::RateLimited { retry_after: None }), 0),
        (retryable(RetryableReason::Overloaded), 0),
        (fatal(FatalReason::Auth("no key".to_string())), 0),
        (fatal(FatalReason::BadRequest("too long".to_string())), 0),
    ] {
        let paid = paid_call(Some(error));
        let failed = paid.complete_free("", &[], None).await.unwrap_err();
        assert_eq!(paid.calls.lock().unwrap()[0].cost, cost, "{failed}");
        let spent = (paid.budget.spent_dollars() * 1e6).round() as u64;
        assert_eq!(spent, cost, "{failed}");
    }
}

/// A shutdown or a time limit drops the call, and the API goes on with it.
#[tokio::test]
async fn a_call_that_is_dropped_costs_the_most_that_it_can() {
    let paid = paid_call(None);
    let call = paid.complete_free("", &[], None);
    let ended = tokio::time::timeout(Duration::from_millis(20), call).await;
    assert!(ended.is_err());
    assert_eq!((paid.budget.spent_dollars() * 1e6).round() as u64, 500_000);
}

/// The most is an answer of 20,000 tokens, for $0.50.
fn paid_call(error: Option<LlmError>) -> Paid<Fails> {
    Paid {
        inner: Fails(std::sync::Mutex::new(error)),
        budget: Arc::new(scripted_budget()),
        calls: Calls::default(),
        free_call: "verdict",
    }
}

/// Never ends when it has no error.
struct Fails(std::sync::Mutex<Option<LlmError>>);

impl LlmClient for Fails {
    async fn complete_with_tool(
        &self,
        _: &str,
        _: &str,
        _: ToolSchema,
        _: Option<&str>,
    ) -> Result<(ToolCall, Usage), LlmError> {
        unreachable!("only plain calls are made")
    }

    async fn complete_free(&self, _: &str, _: &[Message], _: Option<&str>) -> Result<(String, Usage), LlmError> {
        let error = self.0.lock().unwrap().take();
        match error {
            Some(error) => Err(error),
            None => std::future::pending().await,
        }
    }

    fn model(&self) -> &str {
        REVIEWER_MODEL
    }
}

/// `weak` and `unclear` name tests. Every other test of the key is caught.
fn judged(key: &Key, weak: &[&str], unclear: &[&str]) -> Outcome {
    let tests = key.tests.iter().map(|test| {
        let outcome = match test {
            test if weak.contains(test) => BreakOutcome::Weak,
            test if unclear.contains(test) => BreakOutcome::Unclear,
            _ => BreakOutcome::Caught,
        };
        (test.to_string(), outcome)
    });
    Outcome::Judged(tests.collect())
}

/// The verdict on `first` beside a second Work that passes.
fn first_alone(first: [Outcome; 3]) -> Result<String, String> {
    let second = judged(&SECOND, SECOND.weak, &[]);
    verdict(&[(&FIRST, first.to_vec()), (&SECOND, vec![second; 3])])
}

fn second_alone(second: [Outcome; 3]) -> Result<String, String> {
    let first = judged(&FIRST, FIRST.weak, &[]);
    verdict(&[(&FIRST, vec![first; 3]), (&SECOND, second.to_vec())])
}

#[test]
fn each_known_weak_test_has_to_be_weak_twice() {
    let [dash, root] = [FIRST.weak[0], FIRST.weak[1]];
    let of = |weak: &[&str]| judged(&FIRST, weak, &[]);
    assert!(first_alone([of(&[dash]), of(&[root]), of(&[dash, root])]).is_ok());
    let result = first_alone([of(&[root]), of(&[root]), of(&[dash, root])]);
    assert!(result.unwrap_err().starts_with("FAIL\nfirst Work: `dash_root_is"));

    let of = |weak: &[&str]| judged(&SECOND, weak, &[]);
    assert!(second_alone([of(&[]), of(SECOND.weak), of(SECOND.weak)]).is_ok());
    let result = second_alone([of(&[]), of(&[]), of(SECOND.weak)]);
    assert!(result.unwrap_err().starts_with("FAIL\nsecond Work: `non_git_dir"));
}

#[test]
fn one_test_that_is_not_known_as_weak_may_be_called_weak() {
    let [dash, root] = [FIRST.weak[0], FIRST.weak[1]];
    let [third, other, another] = [FIRST.also_weak[0], FIRST.tests[0], FIRST.tests[1]];
    let of = |weak: &[&str]| judged(&FIRST, &[&[dash, root], weak].concat(), &[]);
    assert!(first_alone([of(&[third, other]), of(&[third, other]), of(&[third])]).is_ok());
    let result = first_alone([of(&[other]), of(&[]), of(&[another])]).unwrap_err();
    assert!(
        result.starts_with("FAIL\nfirst Work: too many tests called weak"),
        "{result}"
    );
    assert!(result.contains(other) && result.contains(another), "{result}");
}

#[test]
fn two_tests_of_the_second_work_may_be_unclear_in_each_review() {
    let of = |unclear: &[&str]| judged(&SECOND, SECOND.weak, unclear);
    let [a, b, c] = [SECOND.tests[0], SECOND.tests[1], SECOND.tests[2]];
    assert!(second_alone([of(&[a, b]), of(&[b, c]), of(&[a, c])]).is_ok());
    let result = second_alone([of(&[]), of(&[a, b, c]), of(&[])]).unwrap_err();
    assert!(
        result.starts_with("FAIL\nsecond Work: review 2: 3 of 7 tests are unclear"),
        "{result}"
    );

    let Outcome::Judged(mut tests) = of(&[a, b]) else {
        unreachable!()
    };
    tests.retain(|(test, _)| test != c);
    let result = second_alone([of(&[]), Outcome::Judged(tests), of(&[])]).unwrap_err();
    assert!(result.contains(c), "a test without a result is unclear: {result}");
}

#[test]
fn a_missing_review_hides_no_miss_that_is_certain() {
    let error = || Outcome::Error("timeout".to_string());
    let none = || judged(&SECOND, &[], &[]);
    let open = second_alone([error(), none(), judged(&SECOND, SECOND.weak, &[])]).unwrap_err();
    assert_eq!(open, "ERROR, not a result\nsecond Work, review 1: no review: timeout");
    let certain = second_alone([error(), none(), none()]).unwrap_err();
    assert!(certain.starts_with(&open), "{certain}");
    assert!(
        certain.contains("certain without it: second Work: `non_git_dir_check_exits_one`"),
        "{certain}"
    );
}

/// "In at least two of three reviews", of both Works.
#[test]
fn fewer_reviews_than_the_step_demands_are_no_pass() {
    let first = |count| (&FIRST, vec![judged(&FIRST, FIRST.weak, &[]); count]);
    let second = |count| (&SECOND, vec![judged(&SECOND, SECOND.weak, &[]); count]);
    assert!(verdict(&[first(3), second(3)]).is_ok());
    for (works, why) in [
        (vec![], "first Work: 0 reviews, not 3"),
        (vec![first(3)], "second Work: 0 reviews, not 3"),
        (vec![first(3), first(3)], "second Work: 0 reviews, not 3"),
        (vec![first(2), second(3)], "first Work: 2 reviews, not 3"),
        (vec![first(3), second(4)], "second Work: 4 reviews, not 3"),
    ] {
        let result = verdict(&works).unwrap_err();
        assert!(result.starts_with("ERROR, not a result\n"), "{result}");
        assert!(result.contains(why), "{why}: {result}");
    }
}

#[test]
fn the_rules_are_those_of_the_plan() {
    let numbers = |subject: &Subject| subject.rules().iter().map(|rule| rule.number).collect::<Vec<_>>();
    assert_eq!(numbers(&SUBJECTS[0]), (13..=22).collect::<Vec<_>>());
    assert_eq!(numbers(&SUBJECTS[1]), [22]);
    let rules = SUBJECTS[0].rules();
    assert_eq!(rules[7].heading, "Non-Goals");
    assert!(rules[7].text.starts_with("Reading `.ignore`"), "{}", rules[7].text);
}

#[test]
fn a_status_that_did_not_come_back_is_counted() {
    let reviews = [Some(RuleStatus::Tested), Some(RuleStatus::Untested), None].map(|status| {
        let accept = Verdict::Accept {
            summary: String::new(),
            evidence: Vec::new(),
        };
        let id = SUBJECTS[0].bundle().id;
        let mut review = Review::new(id, 1, accept, String::new(), Vec::new(), Vec::new(), String::new());
        review.rules = vec![RuleResult {
            rule: SUBJECTS[1].rules().remove(0),
            status,
            why: String::new(),
            proof: None,
        }];
        review
    });
    assert_eq!(
        rules_report(&reviews),
        [
            "rules: 2 of 3 statuses came back",
            "  [22] 1 of 3 agree: tested, untested, no answer"
        ]
    );
}

#[tokio::test]
async fn the_checks_have_no_network_no_home_and_write_only_to_the_checkout() {
    if !tools::detect_bwrap_functional() {
        eprintln!("bwrap is not functional here: nothing to test");
        return;
    }
    let dir = TempDir::new().unwrap();
    std::fs::write(dir.path().join("marker"), "the checkout").unwrap();
    let jail = Jail::new(None, "/tmp/run/place", 1, dir.path());
    let home = std::env::var("HOME").unwrap();
    let commands = [
        "cat marker".to_string(),
        "pwd".to_string(),
        "cat /proc/net/dev".to_string(),
        format!("ls -A {home}"),
        "env".to_string(),
        "touch made".to_string(),
        format!("touch {}/outside", env!("CARGO_MANIFEST_DIR")),
    ];
    let outcomes = jail.run(dir.path(), &commands).await;
    let said: Vec<&str> = outcomes.iter().map(|o| o.combined_output.trim()).collect();
    assert_eq!(outcomes[0].command, "cat marker");
    assert_eq!(said[0], "the checkout");
    assert_eq!(said[1], "/tmp/run/place");
    let devices = said[2].lines().filter(|line| line.contains(':'));
    assert!(devices.clone().count() == 1 && said[2].contains("lo:"), "{}", said[2]);
    let in_home: Vec<&str> = said[3].lines().collect();
    assert!(
        in_home.iter().all(|name| [".cargo", ".rustup"].contains(name)),
        "{in_home:?}"
    );
    assert!(said[4].contains("CARGO_NET_OFFLINE=true"), "{}", said[4]);
    assert!(!said[4].contains("CARGO_MANIFEST_DIR"), "{}", said[4]);
    assert_eq!(outcomes[5].exit_code, 0);
    assert!(dir.path().join("made").exists());
    assert_ne!(outcomes[6].exit_code, 0);
}
