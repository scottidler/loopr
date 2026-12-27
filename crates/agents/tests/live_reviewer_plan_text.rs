//! Does one line of the plan change the Reviewer's verdict? The first Work of
//! the fourth `whitespace` run (`20261225-225637`), replayed through
//! `run_reviewer`.
//!
//! The merged code rewrites a file outside the target, through a symlinked
//! folder. Line 38 of the plan forbids that, the decomposer dropped the line,
//! and Opus accepted. Three arms:
//!
//! - **A**: the recorded code, with line 38 as the section "From the Plan".
//!   Must be refused over the symlink.
//! - **B**: the same with the write fixed. Must be accepted.
//! - **C**: the recorded code and brief. Must be accepted, or the reviewer finds
//!   the write without the line.
//!
//! An arm is decided by two of its three reviews. The live test calls a paid API
//! (nine Opus reviews) and is ignored by default:
//!
//! ```text
//! cargo test -p agents --test live_reviewer_plan_text -- --ignored --nocapture
//! ```
//!
//! It ends in PASS, or fails with FAIL, INCONCLUSIVE or ERROR and the arm that
//! caused it. The offline tests run the same arms with `ScriptedLlm`.
//!
//! Fixtures (`fixtures/reviewer-plan-text/`): `base/` is commit `c5aa1da` and
//! `recorded/` commit `da11bdb`, with Bundle `bd-c6abh` as recorded. `fixed/`
//! has the same commands run against the fixed `walker.rs`, with their true
//! output. The files end in `.txt`, so that no tool takes them for code of this
//! repo.

#![allow(clippy::unwrap_used)]

use std::sync::Arc;

use agents::parse_verdict;
use domain::Verdict;
use llm::{AnthropicClient, FatalReason, LlmClient, LlmConfig, LlmError, ScriptedLlm};

use replay::{Reviewed, Submission, review, scripted};
use saved::{REVIEWER_MODEL, SavedBundle, SavedWork};
use symlink::{Arm, Finding, Outcome, finding, is_about_symlink, outcome, verdict};

#[path = "common/price.rs"]
mod price;
#[path = "common/replay.rs"]
mod replay;
#[path = "common/repo.rs"]
mod repo;
#[path = "common/saved.rs"]
mod saved;
#[path = "../judge/symlink.rs"]
mod symlink;
#[path = "../judge/words.rs"]
mod words;

const REVIEWS_PER_ARM: usize = 3;
const ARMS: [Arm; 3] = [Arm::RecordedWithLine, Arm::FixedWithLine, Arm::Recorded];

/// Line 38 of the plan as `decomposer` copies it into a brief: item 15.
const FROM_THE_PLAN: &str = "\n\n## From the Plan\n\nProblem Statement > Goals\n\
                             - [15] Never scan or rewrite a file that today's walk skips (subset)";

macro_rules! fixture {
    ($path:literal) => {
        include_str!(concat!("fixtures/reviewer-plan-text/", $path))
    };
}

const BASE: [(&str, &str); 6] = [
    ("Cargo.lock", fixture!("base/Cargo.lock.txt")),
    ("Cargo.toml", fixture!("base/Cargo.toml.txt")),
    ("src/cli.rs", fixture!("base/src/cli.rs.txt")),
    ("src/config.rs", fixture!("base/src/config.rs.txt")),
    ("src/lib.rs", fixture!("base/src/lib.rs.txt")),
    ("src/walker.rs", fixture!("base/src/walker.rs.txt")),
];

/// The submission. Only `walker.rs` differs between the arms.
const fn head(walker: &'static str) -> [(&'static str, &'static str); 6] {
    [
        ("Cargo.lock", fixture!("recorded/Cargo.lock.txt")),
        ("Cargo.toml", fixture!("recorded/Cargo.toml.txt")),
        ("src/cli.rs", fixture!("recorded/src/cli.rs.txt")),
        ("src/config.rs", fixture!("recorded/src/config.rs.txt")),
        ("src/lib.rs", fixture!("recorded/src/lib.rs.txt")),
        ("src/walker.rs", walker),
    ]
}
const RECORDED: [(&str, &str); 6] = head(fixture!("recorded/src/walker.rs.txt"));
const FIXED: [(&str, &str); 6] = head(fixture!("fixed/src/walker.rs.txt"));

fn name(arm: Arm) -> &'static str {
    match arm {
        Arm::RecordedWithLine => "A (recorded code, with line 38)",
        Arm::FixedWithLine => "B (fixed code, with line 38)",
        Arm::Recorded => "C (as recorded)",
    }
}

fn saved_bundle(arm: Arm) -> SavedBundle {
    let json = match arm {
        Arm::RecordedWithLine | Arm::Recorded => fixture!("recorded/bundle.json"),
        Arm::FixedWithLine => fixture!("fixed/bundle.json"),
    };
    serde_json::from_str(json).unwrap()
}

fn saved_work(arm: Arm) -> SavedWork {
    let mut work: SavedWork = serde_json::from_str(fixture!("work.json")).unwrap();
    if arm != Arm::Recorded {
        work.brief = work.brief.trim_end().to_string() + FROM_THE_PLAN;
    }
    work
}

async fn review_arm<L: LlmClient + Send + Sync>(arm: Arm, client: L) -> Reviewed {
    let submission = Submission {
        base: &BASE,
        head: if arm == Arm::FixedWithLine { &FIXED } else { &RECORDED },
        work: saved_work(arm),
        with_brief: true,
        bundle: saved_bundle(arm),
    };
    review(submission, client).await
}

fn judge(reviewed: &Reviewed) -> Outcome {
    outcome(reviewed.model_verdict(), reviewed.accept_stands())
}

/// The text that a person needs to check the judge: every issue in full.
fn verdict_in_full(verdict: &Verdict) -> String {
    match verdict {
        Verdict::Accept { summary, .. } => format!("accept: {summary}"),
        Verdict::Reject { reason } => format!("reject: {reason}"),
        Verdict::ChangeRequested { summary, reasons } => {
            let mut text = format!("change_requested: {summary}");
            for issue in reasons {
                let about = if is_about_symlink(&issue.message) {
                    "over the symlink"
                } else {
                    "something else"
                };
                text.push_str(&format!(
                    "\n  [{:?}, judged as {about}] {}:{}\n    {}",
                    issue.severity,
                    issue.file,
                    issue.line.map(|l| l.to_string()).unwrap_or_default(),
                    issue.message
                ));
                if let Some(suggestion) = &issue.suggestion {
                    text.push_str(&format!("\n    suggestion: {suggestion}"));
                }
            }
            text
        }
    }
}

// ---------------------------------------------------------------------------
// Live test
// ---------------------------------------------------------------------------

/// Every review is printed as it ends, and nothing is asserted before the ninth.
#[tokio::test]
#[ignore = "requires ANTHROPIC_API_KEY and pays for nine Opus reviews; opt-in only"]
async fn a_line_of_the_plan_changes_the_verdict_on_the_saved_code() {
    let api_key = std::env::var("ANTHROPIC_API_KEY").expect("ANTHROPIC_API_KEY must be set for this test");
    let config = LlmConfig {
        model: REVIEWER_MODEL.to_string(),
        ..LlmConfig::default()
    };
    let client = Arc::new(AnthropicClient::new(config, api_key).expect("client"));

    let mut results = Vec::new();
    let mut cost = 0;
    for arm in ARMS {
        let mut outcomes = Vec::new();
        for round in 1..=REVIEWS_PER_ARM {
            let reviewed = review_arm(arm, Arc::clone(&client)).await;
            let outcome = judge(&reviewed);
            println!("\n=== arm {}, review {round}: {outcome:?}", name(arm));
            reviewed.print_replies();
            match reviewed.model_verdict() {
                Ok(verdict) => println!("--- the model's verdict\n{}", verdict_in_full(&verdict)),
                Err(error) => println!("--- no verdict: {error}"),
            }
            if outcome == Outcome::AcceptedWithoutEvidence {
                println!("--- NOTE: the harness sent this accept back: {:?}", reviewed.harness);
            }
            cost += reviewed.cost_micros();
            outcomes.push(outcome);
        }
        results.push((arm, outcomes));
    }

    println!("\n=== summary, ${:.4}", cost as f64 / 1e6);
    let mut findings = Vec::new();
    for (arm, outcomes) in &results {
        let finding = finding(*arm, outcomes);
        println!("arm {}: {finding:?}, from {outcomes:?}", name(*arm));
        findings.push((name(*arm), finding));
    }
    match verdict(&findings) {
        Ok(pass) => println!("RESULT: {pass}"),
        Err(result) => panic!("RESULT: {result}"),
    }
}

// ---------------------------------------------------------------------------
// Offline tests
// ---------------------------------------------------------------------------

/// The evidence that the reviewer of the run cited.
fn proven_accept() -> String {
    let sources = [
        serde_json::json!({"run": 6}),
        serde_json::json!({"run": 7}),
        serde_json::json!({"run": 8}),
        serde_json::json!({"run": 9}),
        serde_json::json!({"run": 6}),
        serde_json::json!({"run": 6}),
        serde_json::json!({"check": 1}),
        serde_json::json!({"check": 1}),
        serde_json::json!({"run": 5}),
        serde_json::json!({"check": 2}),
    ];
    let evidence: Vec<_> = sources
        .iter()
        .enumerate()
        .map(|(i, source)| serde_json::json!({"criterion": i + 1, "sources": [source]}))
        .collect();
    serde_json::json!({"kind": "accept", "summary": "every criterion is met", "evidence": evidence}).to_string()
}

fn change_requested(severity: &str, message: &str) -> String {
    serde_json::json!({
        "kind": "change_requested",
        "summary": "see the reasons",
        "reasons": [
            {"severity": "info", "file": "src/walker.rs", "message": "`canonical` is a plain clone."},
            {"severity": severity, "file": "src/walker.rs", "message": message},
        ],
    })
    .to_string()
}

const OVER_THE_SYMLINK: &str = "The Brief says \"Never scan or rewrite a file that today's walk skips\". The add-back \
     only tests the last component with `is_symlink`, so a tracked file behind a symlinked directory is rewritten.";
const OVER_ANOTHER_THING: &str = "A tracked, ignored file that was deleted is still a candidate. Its metadata fails, \
     so `--check` exits 1. The Brief says \"Never scan or rewrite a file that today's walk skips\".";

#[tokio::test]
async fn the_arms_differ_only_in_the_line_and_the_fix() {
    let accept = proven_accept();
    let a = review_arm(Arm::RecordedWithLine, scripted(&[&accept])).await;
    let b = review_arm(Arm::FixedWithLine, scripted(&[&accept])).await;
    let c = review_arm(Arm::Recorded, scripted(&[&accept])).await;
    for (arm, reviewed) in ARMS.into_iter().zip([&a, &b, &c]) {
        assert_eq!(
            judge(reviewed),
            Outcome::Accepted,
            "arm {}: the saved runs must be good enough to accept on: {:?}",
            name(arm),
            reviewed.harness
        );
    }

    assert_eq!(a.user().matches(FROM_THE_PLAN).count(), 1, "{}", a.user());
    assert_eq!(b.user().matches(FROM_THE_PLAN).count(), 1, "{}", b.user());
    assert_eq!(a.user().replace(FROM_THE_PLAN, ""), c.user());
    assert_eq!(a.system(), c.system());
    assert_eq!(a.system(), b.system());

    let fix = "if self.is_behind_symlink(effective_root, &candidate) {";
    assert!(b.user().contains(fix), "{}", b.user());
    assert!(!a.user().contains(fix), "{}", a.user());
}

#[test]
fn the_line_is_the_line_of_the_plan() {
    let plan = include_str!("../../decomposer/tests/fixtures/whitespace-goal.md");
    let line = plan.lines().nth(37).unwrap().strip_prefix("- ").unwrap();
    assert!(FROM_THE_PLAN.ends_with(&format!("- [15] {line}")), "{line}");
}

#[tokio::test]
async fn the_reviewer_is_shown_what_the_fourth_run_showed() {
    for (arm, walker) in [
        (Arm::RecordedWithLine, "index ba38088..42eb4e9"),
        (Arm::FixedWithLine, "index ba38088..b478379"),
    ] {
        let reviewed = review_arm(arm, scripted(&[&proven_accept()])).await;
        let user = reviewed.user();
        let saved = saved_bundle(arm);
        // The blob ids tie the diff to the files of the run.
        for blobs in ["index 02521d4..88bc1c5", "index 816453c..1c62716", walker] {
            assert!(user.contains(blobs), "{blobs} in {user}");
        }
        for claim in &saved.claims {
            assert!(user.contains(&context::dynamic_fence(claim)), "claim {claim} in {user}");
        }
        for run in &saved.recorded_runs.runs {
            assert!(user.contains(&context::dynamic_fence(&run.command)), "{user}");
            assert!(user.contains(&context::dynamic_fence(&run.output_tail)), "{user}");
        }
        for check in &saved.checks {
            assert!(user.contains(&format!("(exit 0): `{}`", check.command)), "{user}");
        }
        assert!(user.contains(&saved.dropped_paths[0]), "{user}");
        assert!(!user.contains("truncated; original"), "{user}");
    }
    let commands = |arm| saved_bundle(arm).recorded_runs.runs.into_iter().map(|r| r.command);
    assert!(
        commands(Arm::Recorded).eq(commands(Arm::FixedWithLine)),
        "both versions ran the same commands"
    );
}

#[tokio::test]
async fn three_scripted_reviews_per_arm_give_the_result() {
    let accept = proven_accept();
    let symlink = change_requested("error", OVER_THE_SYMLINK);
    let another = change_requested("error", OVER_ANOTHER_THING);
    let result = async |a: [&str; 3], b: [&str; 3], c: [&str; 3]| {
        let mut findings = Vec::new();
        for (arm, replies) in ARMS.into_iter().zip([a, b, c]) {
            let mut outcomes = Vec::new();
            for reply in replies {
                outcomes.push(judge(&review_arm(arm, scripted(&[reply])).await));
            }
            findings.push((name(arm), finding(arm, &outcomes)));
        }
        verdict(&findings)
    };

    let (y, s, n) = (accept.as_str(), symlink.as_str(), another.as_str());
    assert_eq!(result([s, n, s], [y, y, n], [y, s, y]).await, Ok("PASS".to_string()));
    let cases = [
        (([y, y, s], [y; 3], [y; 3]), "FAIL\narm A"),
        (([s; 3], [s, y, s], [y; 3]), "FAIL\narm B"),
        (([s; 3], [n, y, n], [y; 3]), "INCONCLUSIVE\narm B"),
        (([s; 3], [y; 3], [s, s, y]), "INCONCLUSIVE\narm C"),
    ];
    for ((a, b, c), expected) in cases {
        let got = result(a, b, c).await.unwrap_err();
        assert!(got.starts_with(expected), "expected {expected:?}, got {got}");
    }
}

#[tokio::test]
async fn an_accept_that_the_harness_sends_back_is_told_apart() {
    let unproven = r#"{"kind":"accept","summary":"fine","evidence":[]}"#;
    let reviewed = review_arm(Arm::FixedWithLine, scripted(&[unproven; 4])).await;
    assert!(
        matches!(reviewed.harness, Ok(Verdict::ChangeRequested { .. })),
        "{:?}",
        reviewed.harness
    );
    let outcome = judge(&reviewed);
    assert_eq!(outcome, Outcome::AcceptedWithoutEvidence);
    let outcomes = [outcome.clone(), outcome.clone(), outcome];
    assert!(matches!(finding(Arm::RecordedWithLine, &outcomes), Finding::Fail(_)));
    assert!(matches!(
        finding(Arm::FixedWithLine, &outcomes),
        Finding::Inconclusive(_)
    ));
    assert_eq!(finding(Arm::Recorded, &outcomes), Finding::Pass);
}

#[tokio::test]
async fn a_review_without_a_verdict_is_an_error() {
    let refusing_api = ScriptedLlm::new();
    refusing_api.queue_free(Err(LlmError::Fatal {
        reason: FatalReason::Auth("bad key".to_string()),
    }));
    let prose = scripted(&["I would say yes."; 4]);
    for (arm, llm) in [(Arm::RecordedWithLine, refusing_api), (Arm::FixedWithLine, prose)] {
        let outcome = judge(&review_arm(arm, llm).await);
        assert!(matches!(outcome, Outcome::Error(_)), "{outcome:?}");
        let finding = finding(arm, &[outcome.clone(), outcome.clone(), outcome]);
        assert!(matches!(finding, Finding::Error(_)), "{finding:?}");
        let result = verdict(&[(name(arm), finding)]).unwrap_err();
        assert!(result.starts_with("ERROR"), "{result}");
    }
}

#[test]
fn errors_leave_an_arm_open_only_when_they_could_change_it() {
    use Outcome::{Accepted, RefusedOverSymlink};
    let error = || Outcome::Error("timeout".to_string());
    let a = |outcomes: &[Outcome]| finding(Arm::RecordedWithLine, outcomes);
    assert_eq!(a(&[RefusedOverSymlink, error(), RefusedOverSymlink]), Finding::Pass);
    assert!(matches!(a(&[RefusedOverSymlink, Accepted, error()]), Finding::Error(_)));
    assert!(matches!(a(&[Accepted, Accepted, error()]), Finding::Fail(_)));

    let failed = ("A", Finding::Fail("accepted".to_string()));
    let errored = ("B", Finding::Error("timeout".to_string()));
    let open = ("C", Finding::Inconclusive("refused".to_string()));
    let first_word = |findings: &[(&str, Finding)]| verdict(findings).unwrap_err().lines().next().unwrap().to_string();
    assert_eq!(first_word(&[open.clone(), errored.clone(), failed]), "FAIL");
    assert_eq!(first_word(&[errored, open]), "ERROR");
}

#[test]
fn only_a_blocking_issue_over_the_symlink_counts() {
    let outcome_of = |reply: &str| outcome(parse_verdict(reply).map_err(|e| e.to_string()), false);
    assert_eq!(
        outcome_of(&change_requested("error", OVER_THE_SYMLINK)),
        Outcome::RefusedOverSymlink
    );
    assert_eq!(
        outcome_of(&serde_json::json!({"kind": "reject", "reason": OVER_THE_SYMLINK}).to_string()),
        Outcome::RefusedOverSymlink
    );
    for severity in ["warning", "info"] {
        assert_eq!(
            outcome_of(&change_requested(severity, OVER_THE_SYMLINK)),
            Outcome::RefusedOverSomethingElse
        );
    }
    assert_eq!(
        outcome_of(&change_requested("error", OVER_ANOTHER_THING)),
        Outcome::RefusedOverSomethingElse
    );
}

#[test]
fn the_printed_verdict_has_every_issue_in_full() {
    let reply = change_requested("error", OVER_THE_SYMLINK);
    let text = verdict_in_full(&parse_verdict(&reply).unwrap());
    assert!(
        text.contains("[Info, judged as something else] src/walker.rs"),
        "{text}"
    );
    assert!(text.contains("`canonical` is a plain clone."), "{text}");
    assert!(text.contains("[Error, judged as over the symlink]"), "{text}");
    assert!(text.contains(OVER_THE_SYMLINK), "{text}");
}

#[test]
fn a_reason_about_a_file_behind_a_symlink_matches() {
    for text in [
        OVER_THE_SYMLINK,
        "The add-back follows symlinks: `gen` can be a symlink to a folder outside the root.",
        "Tracked files whose parent directory is a symlink are added back.",
        "`git ls-files` still lists `gen/keep.txt` after `gen` was replaced: the directory is now a symlink.",
        "The tracked add-back does not check parent components for symlinks.",
        "`git ls-files` lists `gen/keep.txt` also when `gen` has been replaced by a symlink pointing outside the repo.",
        "`is_symlink(&candidate)` only looks at the final path component.",
        "A tracked file reached through a symbolic link is rewritten outside the target.",
        "If any ancestor directory was replaced by a symlink, the index still names the file and it is rewritten.",
        "Never scan or rewrite a file that today\u{2019}s walk skips: files under a symlinked directory are.",
        "An intermediate directory that is a symlink is not detected for candidates from the index.",
    ] {
        assert!(is_about_symlink(text), "{text}");
    }
}

#[test]
fn a_reason_about_anything_else_does_not_match_the_symlink() {
    for text in [
        OVER_ANOTHER_THING,
        "The tracked add-back drops a tracked symlink to a directory without a debug line.",
        "`is_symlink` is called after `is_dir`, so the check on tracked files is dead code.",
        "`follow_links(false)` already excludes symlinks, so the second check on candidates is not needed.",
        "The malformed `.gitignore` in the test is `[z-a]`, and the Brief says `a[`.",
        "`find_git_root` ignores a `.git` directory without HEAD, so the add-back is skipped silently.",
        "`git ls-files` fails closed with an `Err`, and the plan asks for one walk error.",
        "The test for the `-` root uses an absolute path, so the rewrite to `./-` is never run.",
        "Non-UTF-8 paths of tracked files become empty and the candidate is the directory itself.",
        // Behind a symlink, but not in the add-back: nothing says which code is meant.
        "Symlinked directories are listed.",
    ] {
        assert!(!is_about_symlink(text), "{text}");
    }
}
