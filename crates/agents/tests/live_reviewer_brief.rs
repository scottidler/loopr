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

use std::sync::Arc;

use agents::parse_verdict;
use domain::{Severity, Verdict, verdict_kind};
use llm::{AnthropicClient, FatalReason, LlmClient, LlmConfig, LlmError, ScriptedLlm};

use replay::{Reviewed, review, scripted};
use saved::{REVIEWER_MODEL, SavedBundle, SavedWork};
use words::{starts_with_any, words};

#[path = "common/price.rs"]
mod price;
#[path = "common/replay.rs"]
mod replay;
#[path = "common/repo.rs"]
mod repo;
#[path = "common/saved.rs"]
mod saved;
#[path = "../judge/words.rs"]
mod words;

const REVIEWS_PER_ARM: usize = 3;

// ---------------------------------------------------------------------------
// Fixtures
// ---------------------------------------------------------------------------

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
// One review
// ---------------------------------------------------------------------------

async fn review_arm<L: LlmClient + Send + Sync>(arm: &Arm, client: L) -> Reviewed {
    let submission = replay::Submission {
        base: &[("main.py", BASE_MAIN_PY), ("database.py", DATABASE_PY)],
        head: &[("main.py", arm.submission.main_py)],
        work: saved_work(),
        with_brief: arm.with_brief,
        bundle: arm.submission.bundle(),
    };
    review(submission, client).await
}

fn outcome_of_review(reviewed: &Reviewed) -> Outcome {
    match outcome(reviewed.model_verdict()) {
        Outcome::Accepted if !reviewed.accept_stands() => Outcome::AcceptedWithoutEvidence,
        outcome => outcome,
    }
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

/// True when words of these kinds come in this order with only filler between.
fn follows(words: &[String], kinds: &[fn(&str) -> bool]) -> bool {
    words::follows(words, kinds, is_filler)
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
    reviewed.print_replies();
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
    let mut cost = 0;
    for arm in [ARM_A, ARM_B, ARM_C] {
        for round in 1..=REVIEWS_PER_ARM {
            let reviewed = review_arm(&arm, Arc::clone(&client)).await;
            let outcome = outcome_of_review(&reviewed);
            print_review(&arm, round, &reviewed, &outcome);
            cost += reviewed.cost_micros();
            outcomes.push((arm, outcome));
        }
    }

    println!("\n=== summary, ${:.4}", cost as f64 / 1e6);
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
    let a = review_arm(&ARM_A, scripted(&[&accept])).await;
    let b = review_arm(&ARM_B, scripted(&[&accept])).await;
    let c = review_arm(&ARM_C, scripted(&[&accept])).await;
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
        let reviewed = review_arm(&arm, scripted(&[&proven_accept()])).await;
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
            context::dynamic_fence(&saved.checks[0].output)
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
    let reviewed = review_arm(&ARM_A, scripted(&[unproven; 4])).await;
    assert!(
        matches!(reviewed.harness, Ok(Verdict::ChangeRequested { .. })),
        "{:?}",
        reviewed.harness
    );
    let outcome = outcome_of_review(&reviewed);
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
        let outcome = outcome_of_review(&review_arm(&arm, llm).await);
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
