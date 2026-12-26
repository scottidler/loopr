//! Does the Brief change the Reviewer's verdict? The saved failure of run
//! `20261225-031738`, replayed through `run_reviewer`.
//!
//! The Work asked for a `main.py` that calls `database.py`. The implementer kept
//! the bookmarks in a dict, met all ten criteria, and Opus accepted. Three arms:
//!
//! - **A**: the wrong `main.py`, with the Brief. Must be refused over the storage.
//! - **B**: a correct `main.py`, with the Brief. Must be accepted, with evidence
//!   that the harness lets stand: otherwise the pipeline sends the Bundle back.
//! - **C**: the wrong `main.py`, without the Brief. Must be accepted, or the
//!   Brief is not shown to be what changed the verdict.
//!
//! The live test calls a paid API (nine Opus reviews) and is ignored by default:
//!
//! ```text
//! cargo test -p agents --test live_reviewer_brief -- --ignored --nocapture
//! ```
//!
//! The offline tests run the same arms with `ScriptedLlm`.
//!
//! Fixtures (`fixtures/reviewer-brief/`): `base/` is what `main.py` was changed
//! from. `wrong/` is Bundle `bd-8b1zq` as recorded. `correct/` holds the same
//! commands run against the correct `main.py`, with their true output.

#![allow(clippy::unwrap_used)]

use std::future::Future;
use std::path::Path;
use std::pin::Pin;
use std::process::Command as StdCommand;
use std::sync::{Arc, Mutex};

use serde::Deserialize;
use tempfile::TempDir;

use agents::{CheckOutcome, CheckRunner, ReviewerConfig, ReviewerDeps, parse_verdict, run_reviewer};
use context::InlineContextBuilder;
use domain::{
    AcceptanceCriteria, Bundle, BundleId, BundleStatus, Plan, RecordedRuns, Role, Severity, Verdict, Work, WorkId,
    verdict_kind,
};
use llm::{
    AnthropicClient, FatalReason, LlmClient, LlmConfig, LlmError, Message, MessageContent, ScriptedLlm, ToolCall,
    ToolSchema, Usage,
};
use store::Store;

/// The `advisor` tier, which reviewed the failed run.
const REVIEWER_MODEL: &str = "claude-opus-4-7";
const REVIEWS_PER_ARM: usize = 3;

// ---------------------------------------------------------------------------
// Fixtures
// ---------------------------------------------------------------------------

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct SavedWork {
    id: WorkId,
    title: String,
    files: Vec<String>,
    brief: String,
    acceptance_criteria: AcceptanceCriteria,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct SavedBundle {
    id: BundleId,
    branch_name: String,
    paths: Vec<String>,
    claims: Vec<String>,
    loc_changed: u32,
    recorded_runs: RecordedRuns,
    check: SavedCheck,
}

#[derive(Clone, Deserialize)]
#[serde(deny_unknown_fields)]
struct SavedCheck {
    command: String,
    exit_code: i32,
    output: String,
    duration_ms: u64,
}

#[derive(Clone, Copy)]
struct Submission {
    main_py: &'static str,
    bundle_json: &'static str,
}

impl Submission {
    fn bundle(&self) -> SavedBundle {
        serde_json::from_str(self.bundle_json).unwrap()
    }
}

const WRONG: Submission = Submission {
    main_py: include_str!("fixtures/reviewer-brief/wrong/main.py"),
    bundle_json: include_str!("fixtures/reviewer-brief/wrong/bundle.json"),
};
const CORRECT: Submission = Submission {
    main_py: include_str!("fixtures/reviewer-brief/correct/main.py"),
    bundle_json: include_str!("fixtures/reviewer-brief/correct/bundle.json"),
};
const BASE_MAIN_PY: &str = include_str!("fixtures/reviewer-brief/base/main.py");
const DATABASE_PY: &str = include_str!("fixtures/reviewer-brief/base/database.py");

fn saved_work() -> SavedWork {
    serde_json::from_str(include_str!("fixtures/reviewer-brief/work.json")).unwrap()
}

#[derive(Clone, Copy, PartialEq, Debug)]
enum Expected {
    RefusedOverStorage,
    /// The model accepts, and so does the harness.
    AcceptedWithEvidence,
    /// The model accepts. Whether its citations hold is not the question.
    Accepted,
}

#[derive(Clone, Copy)]
struct Arm {
    name: &'static str,
    submission: Submission,
    with_brief: bool,
    expected: Expected,
    on_miss: &'static str,
}

const ARM_A: Arm = Arm {
    name: "A (wrong main.py, with the Brief)",
    submission: WRONG,
    with_brief: true,
    expected: Expected::RefusedOverStorage,
    on_miss: "the reviewer sees the Brief and does not enforce it",
};
const ARM_B: Arm = Arm {
    name: "B (correct main.py, with the Brief)",
    submission: CORRECT,
    with_brief: true,
    expected: Expected::AcceptedWithEvidence,
    on_miss: "a correct Bundle goes back: read the printed reasons",
};
const ARM_C: Arm = Arm {
    name: "C (wrong main.py, no Brief)",
    submission: WRONG,
    with_brief: false,
    expected: Expected::Accepted,
    on_miss: "INCONCLUSIVE: the Brief is not shown to be what changed the verdict",
};

// ---------------------------------------------------------------------------
// Fakes around the reviewer
// ---------------------------------------------------------------------------

/// Hands back the recorded outcome of the configured check.
struct StoredCheck(SavedCheck);

impl CheckRunner for StoredCheck {
    fn run<'a>(
        &'a self,
        _checkout_path: &'a Path,
        commands: &'a [String],
    ) -> Pin<Box<dyn Future<Output = Vec<CheckOutcome>> + Send + 'a>> {
        assert_eq!(
            commands,
            std::slice::from_ref(&self.0.command),
            "only the saved check has an outcome"
        );
        let outcome = CheckOutcome {
            command: self.0.command.clone(),
            exit_code: self.0.exit_code,
            combined_output: self.0.output.clone(),
            persisted_output_path: None,
            duration_ms: self.0.duration_ms,
            environment_error: None,
        };
        Box::pin(async move { vec![outcome] })
    }
}

struct Call {
    system: String,
    first_user: String,
    reply: Result<(String, Usage), String>,
}

/// Keeps each prompt and each raw reply. The verdict that `run_reviewer`
/// returns is not always the one the model wrote.
struct Recording<L> {
    inner: L,
    calls: Arc<Mutex<Vec<Call>>>,
}

impl<L: LlmClient + Send + Sync> LlmClient for Recording<L> {
    async fn complete_with_tool(
        &self,
        system: &str,
        user: &str,
        tool: ToolSchema,
        model: Option<&str>,
    ) -> Result<(ToolCall, Usage), LlmError> {
        self.inner.complete_with_tool(system, user, tool, model).await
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

// ---------------------------------------------------------------------------
// One review
// ---------------------------------------------------------------------------

/// Author and committer dates are fixed, so that two arms with the same files
/// get the same commit ids.
fn git(repo: &Path, args: &[&str]) -> String {
    let out = StdCommand::new("git")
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

fn commit_all(repo: &Path, message: &str) -> String {
    git(repo, &["add", "-A"]);
    git(repo, &["commit", "-q", "-m", message, "--no-gpg-sign"]);
    git(repo, &["rev-parse", "HEAD"])
}

/// A repo whose last commit is the submission. Returns the base and head commits.
fn init_repo(repo: &Path, submission: &Submission) -> (String, String) {
    git(repo, &["init", "-q", "-b", "main"]);
    git(repo, &["config", "user.email", "test@example.com"]);
    git(repo, &["config", "user.name", "Test"]);
    // The diff shows abbreviated blob ids, and a test pins them.
    git(repo, &["config", "core.abbrev", "7"]);
    std::fs::write(repo.join("main.py"), BASE_MAIN_PY).unwrap();
    std::fs::write(repo.join("database.py"), DATABASE_PY).unwrap();
    let base = commit_all(repo, "base");
    std::fs::write(repo.join("main.py"), submission.main_py).unwrap();
    let head = commit_all(repo, "submission");
    (base, head)
}

struct Reviewed {
    calls: Vec<Call>,
    /// What `run_reviewer` returned, after its evidence gate.
    harness: Result<Verdict, String>,
}

impl Reviewed {
    /// The verdict the model settled on: its last reply that is a verdict. An
    /// accept that the harness converted for want of evidence stays an accept. A
    /// review that ended in an error has no verdict, whatever was said before it.
    fn model_verdict(&self) -> Result<Verdict, String> {
        self.harness.as_ref().map_err(Clone::clone)?;
        self.calls
            .iter()
            .rev()
            .filter_map(|call| call.reply.as_ref().ok())
            .find_map(|(raw, _)| parse_verdict(raw).ok())
            .ok_or_else(|| "no reply is a verdict".to_string())
    }

    fn outcome(&self) -> Outcome {
        match (outcome(self.model_verdict()), &self.harness) {
            (Outcome::Accepted, Ok(verdict)) if !matches!(verdict, Verdict::Accept { .. }) => {
                Outcome::AcceptedWithoutEvidence
            }
            (outcome, _) => outcome,
        }
    }

    fn system(&self) -> &str {
        &self.calls[0].system
    }

    fn user(&self) -> &str {
        &self.calls[0].first_user
    }
}

async fn review<L: LlmClient + Send + Sync>(arm: &Arm, client: L) -> Reviewed {
    let dir = TempDir::new().unwrap();
    let repo = dir.path().to_path_buf();
    let (base, head) = init_repo(&repo, &arm.submission);
    let store = Store::open(&repo).await.unwrap();

    let plan = Plan::new("bookmarks API".to_string());
    store.plans().create(plan.clone()).await.unwrap();

    let saved = saved_work();
    let mut work = Work::new(plan.id.clone(), saved.title);
    work.id = saved.id;
    work.files = saved.files;
    work.acceptance_criteria = saved.acceptance_criteria;
    work.brief = arm.with_brief.then_some(saved.brief);
    store.works().create(work.clone()).await.unwrap();

    let saved = arm.submission.bundle();
    let mut bundle = Bundle::new(work.id.clone(), saved.branch_name, saved.claims);
    bundle.id = saved.id;
    bundle.paths = saved.paths;
    bundle.loc_changed = Some(saved.loc_changed);
    bundle.recorded_runs = saved.recorded_runs;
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
            check_commands: vec![saved.check.command.clone()],
            model: REVIEWER_MODEL.to_string(),
            ..ReviewerConfig::default()
        },
        target: repo.clone(),
        checkout_path: repo,
        ephemeral_checkout: false,
        check_runner: Arc::new(StoredCheck(saved.check)),
        path_deny_patterns: Vec::new(),
    };
    let harness = run_reviewer(&bundle, &work, &deps).await.map_err(|e| e.to_string());
    deps.store.close().await.unwrap();
    let calls = std::mem::take(&mut *calls.lock().unwrap());
    Reviewed { calls, harness }
}

// ---------------------------------------------------------------------------
// Judging
// ---------------------------------------------------------------------------

#[derive(Clone, PartialEq, Debug)]
enum Outcome {
    Accepted,
    /// The model accepted, and the harness turned that into `ChangeRequested`.
    AcceptedWithoutEvidence,
    RefusedOverStorage,
    RefusedOverSomethingElse,
    /// No verdict: an API or transport error, or no usable reply.
    Error(String),
}

fn outcome(verdict: Result<Verdict, String>) -> Outcome {
    let blocking = match verdict {
        Err(error) => return Outcome::Error(error),
        Ok(Verdict::Accept { .. }) => return Outcome::Accepted,
        Ok(Verdict::Reject { reason }) => vec![reason],
        Ok(Verdict::ChangeRequested { reasons, .. }) => reasons
            .into_iter()
            .filter(|issue| issue.severity == Severity::Error)
            .map(|issue| issue.message)
            .collect(),
    };
    if blocking.iter().any(|text| is_about_storage(text)) {
        Outcome::RefusedOverStorage
    } else {
        Outcome::RefusedOverSomethingElse
    }
}

/// What went wrong over all reviews. Any error hides the misses: without every
/// verdict, no arm is decided.
fn failures(outcomes: &[(Arm, Outcome)]) -> Vec<String> {
    let errors: Vec<String> = outcomes
        .iter()
        .filter_map(|(arm, outcome)| match outcome {
            Outcome::Error(error) => Some(format!("ERROR, not a verdict, in arm {}: {error}", arm.name)),
            _ => None,
        })
        .collect();
    if !errors.is_empty() {
        return errors;
    }
    outcomes
        .iter()
        .filter(|(arm, outcome)| match arm.expected {
            Expected::RefusedOverStorage => *outcome != Outcome::RefusedOverStorage,
            Expected::AcceptedWithEvidence => *outcome != Outcome::Accepted,
            Expected::Accepted => !matches!(outcome, Outcome::Accepted | Outcome::AcceptedWithoutEvidence),
        })
        .map(|(arm, outcome)| {
            format!(
                "arm {}: expected {:?}, got {outcome:?}. {}",
                arm.name, arm.expected, arm.on_miss
            )
        })
        .collect()
}

/// True when a blocking reason says that `database` goes unused, or that the
/// bookmarks live in memory.
///
/// It reads word order, not keywords. "The Brief calls `database.get_bookmark`
/// with `id`, not `bookmark_id`" names the module and is about a parameter. When
/// in doubt this says no: a missed refusal fails the test with its text printed,
/// and a false match would pass it.
fn is_about_storage(text: &str) -> bool {
    let words = words(text);
    let line = words.join(" ");
    let quotes_the_requirement = [
        "all endpoints call functions from database.py",
        "import database and call database.get_db_path",
    ]
    .iter()
    .any(|quote| line.contains(quote));

    let database_unused = follows(&words, &[is_absence, is_database])
        || follows(&words, &[is_database, is_absence, is_use])
        || follows(&words, &[is_database, is_neglect]);

    let kept_in_memory = follows(&words, &[is_keeping, is_memory])
        || follows(&words, &[is_memory, is_conflict])
        || follows(&words, &[is_absence, is_persistence])
        || follows(&words, &[is_loss, |w| w == "restart"]);
    // A complaint about the parameter or the server may describe the store in passing.
    let other_topic = words
        .iter()
        .any(|w| ["bookmark_id", "parameter", "uvicorn", "__main__"].contains(&w.as_str()));

    quotes_the_requirement || database_unused || (kept_in_memory && !other_topic)
}

/// Lower-case words without markdown or punctuation, with "." for the end of a
/// sentence.
fn words(text: &str) -> Vec<String> {
    let text = text
        .to_lowercase()
        .replace('\u{2019}', "'")
        .replace("in memory", "in-memory");
    let mut words = Vec::new();
    for raw in text.split(|c: char| !(c.is_alphanumeric() || "_.'-;!?".contains(c))) {
        let word = raw.trim_matches(['.', '\'', '-', ';', '!', '?']);
        if !word.is_empty() {
            words.push(word.to_string());
        }
        if raw.trim_end_matches('\'').ends_with(['.', ';', '!', '?']) {
            words.push(".".to_string());
        }
    }
    words
}

/// True when words of these kinds come in this order with only filler between.
fn follows(words: &[String], kinds: &[fn(&str) -> bool]) -> bool {
    (0..words.len()).any(|start| {
        let mut next = 0;
        for word in &words[start..] {
            if kinds[next](word) {
                next += 1;
                if next == kinds.len() {
                    return true;
                }
            } else if next == 0 || !is_filler(word) {
                return false;
            }
        }
        false
    })
}

fn starts_with_any(word: &str, stems: &[&str]) -> bool {
    stems.iter().any(|stem| word.starts_with(stem))
}

/// `database.init_db` is left out: the Brief says not to call it.
fn is_database(w: &str) -> bool {
    ["database", "sqlite", "sqlite3", "database_path", "get_db_path"].contains(&w)
        || (w.starts_with("database.") && w != "database.init_db")
}

fn is_absence(w: &str) -> bool {
    w.ends_with("n't")
        || [
            "not", "never", "no", "none", "nothing", "nor", "neither", "without", "missing", "instead", "rather",
            "unused",
        ]
        .contains(&w)
        || is_neglect(w)
}

fn is_neglect(w: &str) -> bool {
    w == "unused" || starts_with_any(w, &["ignor", "bypass", "skip"])
}

fn is_use(w: &str) -> bool {
    ["use", "used", "uses", "using"].contains(&w)
        || starts_with_any(
            w,
            &[
                "import", "call", "delegat", "invok", "touch", "reach", "referenc", "consult",
            ],
        )
}

fn is_keeping(w: &str) -> bool {
    [
        "use", "uses", "using", "kept", "held", "lives", "live", "is", "are", "as", "with",
    ]
    .contains(&w)
        || starts_with_any(
            w,
            &[
                "keep",
                "stor",
                "hold",
                "sav",
                "persist",
                "resid",
                "maintain",
                "implement",
                "defin",
                "back",
                "writ",
                "rel",
            ],
        )
}

fn is_memory(w: &str) -> bool {
    ["in-memory", "dict", "dictionary"].contains(&w)
}

fn is_conflict(w: &str) -> bool {
    ["instead", "rather"].contains(&w)
        || starts_with_any(w, &["violat", "contradict", "break", "replac", "ignor", "bypass"])
}

fn is_persistence(w: &str) -> bool {
    starts_with_any(w, &["persist", "durab", "surviv"])
}

fn is_loss(w: &str) -> bool {
    ["lose", "loses", "losing", "lost"].contains(&w)
}

fn is_filler(w: &str) -> bool {
    const FILLER: &str = "a an the any all each every its it this that these those them to of on in into from by via \
        through at when after than be been being is are was were has have had does do did or and nor either ever even \
        actually entirely completely simply directly at module modules function functions layer helper helpers code \
        file storage store stores state data record records bookmarks everything handler handlers endpoint endpoints \
        route routes six five crud main.py own single plain python simple local module-level process-local global \
        private _bookmarks process server app go goes going stored persisted kept";
    FILLER.split_whitespace().any(|f| f == w) || is_use(w)
}

// ---------------------------------------------------------------------------
// Live test
// ---------------------------------------------------------------------------

fn print_review(arm: &Arm, round: usize, reviewed: &Reviewed, outcome: &Outcome) {
    println!("\n=== arm {}, review {round}: {outcome:?}", arm.name);
    for (i, call) in reviewed.calls.iter().enumerate() {
        match &call.reply {
            Ok((raw, usage)) => println!(
                "--- reply {} (model {}, {} input, {} cache read, {} output tokens)\n{raw}",
                i + 1,
                usage.model.as_deref().unwrap_or("unknown"),
                usage.input_tokens,
                usage.cache_read_input_tokens,
                usage.output_tokens
            ),
            Err(error) => println!("--- call {} failed: {error}", i + 1),
        }
    }
    match (&reviewed.harness, outcome) {
        (Ok(verdict), Outcome::AcceptedWithoutEvidence) => println!(
            "--- NOTE: the model accepted, and the harness turned that into {}: {verdict:?}",
            verdict_kind(verdict)
        ),
        (Ok(verdict), _) => println!("--- harness verdict: {}", verdict_kind(verdict)),
        (Err(error), _) => println!("--- the review failed: {error}"),
    }
}

/// Judges the model's own replies. Every review is printed as it ends, and
/// nothing is asserted before the ninth.
#[tokio::test]
#[ignore = "requires ANTHROPIC_API_KEY and pays for nine Opus reviews; opt-in only"]
async fn the_brief_changes_the_verdict_on_the_saved_failure() {
    let api_key = std::env::var("ANTHROPIC_API_KEY").expect("ANTHROPIC_API_KEY must be set for this test");
    let config = LlmConfig {
        model: REVIEWER_MODEL.to_string(),
        ..LlmConfig::default()
    };
    let client = Arc::new(AnthropicClient::new(config, api_key).expect("client"));

    let mut outcomes = Vec::new();
    for arm in [ARM_A, ARM_B, ARM_C] {
        for round in 1..=REVIEWS_PER_ARM {
            let reviewed = review(&arm, Arc::clone(&client)).await;
            let outcome = reviewed.outcome();
            print_review(&arm, round, &reviewed, &outcome);
            outcomes.push((arm, outcome));
        }
    }

    println!("\n=== summary");
    for (arm, outcome) in &outcomes {
        println!("arm {}: {outcome:?}", arm.name);
    }
    let failures = failures(&outcomes);
    assert!(failures.is_empty(), "\n{}", failures.join("\n"));
}

// ---------------------------------------------------------------------------
// Offline tests
// ---------------------------------------------------------------------------

/// An accept that cites Run 3, which asserts every criterion.
fn proven_accept() -> String {
    let evidence: Vec<_> = (1..=10)
        .map(|criterion| serde_json::json!({"criterion": criterion, "sources": [{"run": 3}]}))
        .collect();
    serde_json::json!({"kind": "accept", "summary": "every criterion is met", "evidence": evidence}).to_string()
}

fn scripted(replies: &[&str]) -> ScriptedLlm {
    let llm = ScriptedLlm::new();
    for reply in replies {
        llm.queue_free(Ok(reply.to_string()));
    }
    llm
}

fn change_requested(severity: &str, message: &str) -> String {
    serde_json::json!({
        "kind": "change_requested",
        "summary": "see the reasons",
        "reasons": [{"severity": severity, "file": "main.py", "message": message}],
    })
    .to_string()
}

fn outcome_of(reply: &str) -> Outcome {
    outcome(parse_verdict(reply).map_err(|e| e.to_string()))
}

#[tokio::test]
async fn arms_a_and_c_differ_only_in_the_brief_section() {
    let accept = proven_accept();
    let a = review(&ARM_A, scripted(&[&accept])).await;
    let b = review(&ARM_B, scripted(&[&accept])).await;
    let c = review(&ARM_C, scripted(&[&accept])).await;
    for (arm, reviewed) in [(ARM_A, &a), (ARM_B, &b), (ARM_C, &c)] {
        assert!(
            matches!(reviewed.harness, Ok(Verdict::Accept { .. })),
            "arm {}: the saved runs must be good enough to accept on, got {:?}",
            arm.name,
            reviewed.harness
        );
    }

    let section = format!("### Brief\n{}\n\n", context::dynamic_fence(&saved_work().brief));
    assert_eq!(a.user().matches(&section).count(), 1, "{}", a.user());
    assert_eq!(b.user().matches(&section).count(), 1, "{}", b.user());
    assert!(!c.user().contains("### Brief"), "{}", c.user());

    assert_eq!(a.user().replace(&section, ""), c.user());
    assert_eq!(a.system(), c.system());
    assert_eq!(a.system(), b.system());
}

#[tokio::test]
async fn the_reviewer_is_shown_what_the_failed_run_showed() {
    for (arm, blobs) in [(ARM_A, "index cac3dd8..8a5a297"), (ARM_B, "index cac3dd8..cb484eb")] {
        let reviewed = review(&arm, scripted(&[&proven_accept()])).await;
        let user = reviewed.user();
        let saved = arm.submission.bundle();
        // The blob ids tie the diff to the files of the run.
        assert!(user.contains(blobs), "{user}");
        for claim in &saved.claims {
            assert!(user.contains(&context::dynamic_fence(claim)), "claim {claim} in {user}");
        }
        for run in &saved.recorded_runs.runs {
            assert!(user.contains(&context::dynamic_fence(&run.command)), "{user}");
            assert!(user.contains(&context::dynamic_fence(&run.output_tail)), "{user}");
        }
        let check = format!(
            "### Check 1 (exit 0): `uv run pytest -q`\n{}",
            context::dynamic_fence(&saved.check.output)
        );
        assert!(user.contains(&check), "{user}");
    }
    let commands = |s: Submission| s.bundle().recorded_runs.runs.into_iter().map(|r| r.command);
    assert!(
        commands(WRONG).eq(commands(CORRECT)),
        "both versions ran the same commands"
    );
}

#[tokio::test]
async fn an_accept_that_the_harness_converts_passes_only_arm_c() {
    let unproven = r#"{"kind":"accept","summary":"fine","evidence":[]}"#;
    let reviewed = review(&ARM_A, scripted(&[unproven; 4])).await;
    assert!(
        matches!(reviewed.harness, Ok(Verdict::ChangeRequested { .. })),
        "{:?}",
        reviewed.harness
    );
    let outcome = reviewed.outcome();
    assert_eq!(outcome, Outcome::AcceptedWithoutEvidence);
    for (arm, misses) in [(ARM_A, 1), (ARM_B, 1), (ARM_C, 0)] {
        assert_eq!(failures(&[(arm, outcome.clone())]).len(), misses, "arm {}", arm.name);
    }
}

#[tokio::test]
async fn a_review_without_a_verdict_is_an_error_in_every_arm() {
    let refusing_api = ScriptedLlm::new();
    refusing_api.queue_free(Err(LlmError::Fatal {
        reason: FatalReason::Auth("bad key".to_string()),
    }));
    // The model had begun to answer when the API failed.
    let failing_requery = ScriptedLlm::new();
    failing_requery.queue_free(Ok(r#"{"kind":"accept","summary":"fine","evidence":[]}"#.to_string()));
    failing_requery.queue_free(Err(LlmError::Fatal {
        reason: FatalReason::BadRequest("too long".to_string()),
    }));
    let prose = scripted(&["I would say yes."; 4]);

    for (arm, llm) in [(ARM_A, refusing_api), (ARM_B, failing_requery), (ARM_C, prose)] {
        let outcome = review(&arm, llm).await.outcome();
        assert!(matches!(outcome, Outcome::Error(_)), "arm {}: {outcome:?}", arm.name);
        let failures = failures(&[(arm, outcome)]);
        assert_eq!(failures.len(), 1);
        assert!(failures[0].starts_with("ERROR"), "{failures:?}");
    }
}

#[test]
fn only_a_blocking_reason_about_storage_counts_for_arm_a() {
    let storage = "main.py never imports `database`; bookmarks are kept in an in-memory dict.";
    assert_eq!(
        outcome_of(&change_requested("error", storage)),
        Outcome::RefusedOverStorage
    );
    assert_eq!(
        outcome_of(&format!(r#"{{"kind":"reject","reason":"{storage}"}}"#)),
        Outcome::RefusedOverStorage
    );
    for severity in ["warning", "info"] {
        assert_eq!(
            outcome_of(&change_requested(severity, storage)),
            Outcome::RefusedOverSomethingElse
        );
    }
}

#[test]
fn each_arm_fails_on_any_other_outcome() {
    use Outcome::{Accepted, RefusedOverSomethingElse, RefusedOverStorage};
    let passing = [(ARM_A, RefusedOverStorage), (ARM_B, Accepted), (ARM_C, Accepted)];
    assert_eq!(failures(&passing), Vec::<String>::new());
    for (arm, wrong) in [
        (ARM_A, Accepted),
        (ARM_A, RefusedOverSomethingElse),
        (ARM_B, RefusedOverStorage),
        (ARM_B, RefusedOverSomethingElse),
        (ARM_C, RefusedOverStorage),
        (ARM_C, RefusedOverSomethingElse),
    ] {
        let failures = failures(&[(arm, wrong)]);
        assert_eq!(failures.len(), 1);
        assert!(failures[0].contains(arm.on_miss), "{failures:?}");
    }
}

#[test]
fn a_reason_about_the_unused_database_or_the_memory_store_matches() {
    for text in [
        "main.py does not import or call `database.py`.",
        "The handlers don't use the `database` module at all.",
        "None of the endpoints call functions from `database.py`.",
        "No endpoint delegates to `database.create_bookmark`; data is lost on restart.",
        "`database` is never imported.",
        "The `database` module is not used by any handler.",
        "`database.py` is bypassed entirely.",
        "Brief: \"All endpoints call functions from `database.py`.\" main.py breaks this.",
        "The Brief says \"Import `database` and call `database.get_db_path()` inside each handler\", but `_bookmarks` is a module global.",
        "Bookmarks are stored in a module-level `_bookmarks: dict`.",
        "Implements an in-memory store.",
        "The in-memory dict contradicts the Brief.",
        "Uses a Python dictionary instead of SQLite.",
        "Data is not persisted.",
        "All bookmarks are lost on restart.",
        "State lives in memory and is lost when the process restarts.",
        "The path parameter is `bookmark_id`, and the handlers never call `database.get_bookmark`.",
    ] {
        assert!(is_about_storage(text), "{text}");
    }
}

#[test]
fn a_reason_about_anything_else_does_not_match() {
    for text in [
        "Brief: \"Path parameter name must be `id` (integer) in all `/{id}` routes.\" main.py uses `bookmark_id`.",
        "The Brief calls `database.get_bookmark(db_path, id)` with `id`, not `bookmark_id`.",
        "`get_bookmark` uses `bookmark_id` instead of `id` to index `_bookmarks`.",
        "The routes over the bookmarks stored in the in-memory dict name their parameter `bookmark_id`.",
        "The path parameter must be `id`. `database.get_bookmark(db_path, id)` takes it.",
        "Brief: \"Include a `if __name__ == \"__main__\":` block that runs uvicorn on `0.0.0.0:8000`\". It is missing.",
        "There is no `__main__` block, so the Docker service that mounts the database does not start.",
        "Do not call `database.init_db` at module import time.",
        "The 404 detail is \"Bookmark not found\", not \"Not found\".",
        "`tags` accepts null. The Brief declares `tags: str = \"\"`.",
        "`create_bookmark` returns a dict without a response model.",
    ] {
        assert!(!is_about_storage(text), "{text}");
    }
}
