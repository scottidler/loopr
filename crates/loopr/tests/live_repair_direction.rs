//! Does the Director find the cause after a failed repair, and does a repair with its words
//! hold? Phase 10 of `docs/plan/2026-12-27-current-models-and-repairs.md` has the rules of
//! both parts. The case is the recorded Plan of `riki` after its third audit.
//!
//! The two live tests call a paid API and are ignored by default. They run one after the
//! other, with a person in between who reads the causes:
//!
//! ```text
//! cargo test -p loopr --test live_repair_direction -- --ignored --exact --nocapture part_a_the_cause
//! LOOPR_TEST_CAUSES="1 2 3 4 5" cargo test -p loopr --test live_repair_direction -- --ignored --exact --nocapture part_b_the_repairs
//! ```
//!
//! - `LOOPR_TEST_CAUSES`: the numbers of the tries whose cause counts. With fewer than four,
//!   Part B does not begin.
//! - `LOOPR_EVIDENCE_DIR`: where the recorded runs are, `~/.local/share/loopr/evidence` by
//!   default. The results go into `repair-direction-20261228` there, with the ledger of both
//!   parts. The same command goes on where the last one ended.
//! - It needs `bwrap`, the toolchain of `riki` with its crates in `~/.cargo`, `python3`, and
//!   10 GB in `$TMPDIR`.
//!
//! `the_grader_knows_the_recorded_versions` and `rehearsal_on_the_recorded_plan` need the
//! recorded runs too and are free. The other tests do the same with a repository of their own.

#![allow(clippy::unwrap_used)]

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use agents::{DirectorConfig, ImplementerConfig};
use domain::{Audit, AuditFinding, AuditOutcome, DirectionAnswer, Plan, Proof, ProofRun, ProofRuns, Work, WorkStatus};
use llm::{
    AnthropicClient, FatalReason, LlmConfig, LlmError, RetryableReason, ScriptedLlm, ToolCall, Turn, Usage, asks,
};
use serde_json::{Value, json};
use tempfile::TempDir;

use paid::{Budget, Limits};
use repairs::attempt::{End, counted, name};
use repairs::case::Case;
use repairs::grade::{Grader, Outcome, Row, Verdict};
use repairs::{Asked, TRIES, Trial};
use repo::{commit, git, init};

#[path = "../../agents/judge/jail.rs"]
mod jail;
#[path = "../../agents/judge/paid.rs"]
mod paid;
#[path = "../../agents/tests/common/price.rs"]
mod price;
#[path = "../judge/repairs.rs"]
mod repairs;
#[path = "../../agents/tests/common/repo.rs"]
mod repo;
#[path = "../../agents/judge/workshop.rs"]
mod workshop;

/// "Capped at $20 for both parts."
const BOTH_PARTS: &str = "20";
/// Part A may use so much of it, so that Part B can begin.
const PART_A: &str = "5";
/// The dearest attempt of the recorded run cost $2.14.
const PAIR_DOLLARS: f64 = 4.0;

const RECORDED: &str = "riki-run-20261227/target";
const RESULTS: &str = "repair-direction-20261228";
/// The correct version of Phase 6, as a patch on the merged branch.
const RIGHT: &str = "repair-trial-20261228/patches/riki-right.diff";

const ROWS: &str = include_str!("fixtures/repairs/rows_tests.rs");

fn evidence() -> PathBuf {
    match std::env::var_os("LOOPR_EVIDENCE_DIR") {
        Some(dir) => PathBuf::from(dir),
        None => Path::new(&std::env::var_os("HOME").unwrap()).join(".local/share/loopr/evidence"),
    }
}

fn budget(cap: &str, longest_reply: u32, results: &Path) -> Arc<Budget> {
    let limits = Limits {
        dollars: 20.0,
        most_dollars: 20.0,
        most_calls: usize::MAX,
        longest_reply,
    };
    let budget = Budget::new(Some(cap), limits).unwrap();
    Arc::new(budget.kept_in(&Trial::ledger(results)).unwrap())
}

fn riki_grader() -> Grader {
    let row = |name: &str| Row {
        name: name.to_string(),
        command: format!("cargo test -p riki-server --lib -- --exact api::rows_tests::{name} --nocapture"),
    };
    Grader {
        suite: "cargo test --workspace --all-features --no-fail-fast".to_string(),
        suite_limit: Duration::from_secs(900),
        file: ("server/src/api/rows_tests.rs".to_string(), ROWS.to_string()),
        appended: Some((
            "server/src/api.rs".to_string(),
            "\n#[cfg(test)]\nmod rows_tests;\n".to_string(),
        )),
        rows: vec![
            row("row_1_a_hook_of_the_server_that_ends_with_a_carriage_return"),
            row("row_2_a_reason_with_a_carriage_return_inside"),
            row("row_3_a_local_hook_that_looks_like_a_record"),
        ],
        row_limit: Duration::from_secs(240),
    }
}

fn recorded_trial(results: PathBuf, cap: &str, longest_reply: u32) -> Trial {
    let case = Case::recorded(&evidence().join(RECORDED)).unwrap();
    let open: Vec<usize> = case.blocked().numbered_open_findings().map(|(n, _)| n).collect();
    assert_eq!((case.audits.len(), open), (3, vec![4]), "set B of Phase 6");
    Trial {
        case,
        budget: budget(cap, longest_reply, &results),
        results,
        grader: riki_grader(),
        pair_dollars: PAIR_DOLLARS,
    }
}

fn paid_client(config: &LlmConfig) -> Arc<AnthropicClient> {
    let api_key = std::env::var("ANTHROPIC_API_KEY").expect("ANTHROPIC_API_KEY must be set for this test");
    Arc::new(AnthropicClient::new(config.clone(), api_key).expect("client"))
}

// ---------- The paid parts ----------

#[tokio::test]
#[ignore = "requires ANTHROPIC_API_KEY and pays for five answers of the Director; opt-in only"]
async fn part_a_the_cause() {
    let config = LlmConfig::default();
    let client = paid_client(&config);
    let trial = recorded_trial(evidence().join(RESULTS), PART_A, config.max_tokens);
    let answers = trial.ask_for_the_causes(|_| Arc::clone(&client)).await;
    answers.unwrap_or_else(|why| panic!("RESULT: {why}"));
    println!("RESULT: every try has one. A person reads each cause now, by the rule of the plan");
}

#[tokio::test]
#[ignore = "requires ANTHROPIC_API_KEY and pays for ten attempts of the Implementer; opt-in only"]
async fn part_b_the_repairs() {
    let causes = std::env::var("LOOPR_TEST_CAUSES").expect("LOOPR_TEST_CAUSES has the tries whose cause counts");
    let causes = counted(&causes).unwrap();
    let config = LlmConfig::default();
    let client = paid_client(&config);
    let trial = recorded_trial(evidence().join(RESULTS), BOTH_PARTS, config.max_tokens);
    let result = trial.repair(&causes, |_| Arc::clone(&client)).await;
    result.unwrap_or_else(|why| panic!("RESULT: {why}"));
    println!("RESULT: recorded. It does not decide");
}

// ---------- Free, on the recorded runs ----------

#[tokio::test]
#[ignore = "builds `riki` four times and needs the recorded runs on this machine; pays nothing"]
async fn the_grader_knows_the_recorded_versions() {
    let (source, right) = (evidence().join(RECORDED), evidence().join(RIGHT));
    // The headers of `diff -ru` name two folders before the path.
    let patches = TempDir::new().unwrap();
    let patch = patches.path().join("right.diff");
    let text = std::fs::read_to_string(right).unwrap();
    let headers = [
        ("--- versions/riki-merged/", "--- a/"),
        ("+++ versions/riki-right/", "+++ b/"),
    ];
    std::fs::write(
        &patch,
        headers.iter().fold(text, |text, (from, to)| text.replace(from, to)),
    )
    .unwrap();

    use Verdict::{Right, Wrong};
    let mut unexpected = Vec::new();
    for (version, diff, wanted) in [
        ("1c0fee7", None, [Wrong, Right, Wrong]),
        ("6b609b4", None, [Right, Wrong, Right]),
        ("8c5ea70", None, [Right, Right, Wrong]),
        ("1c0fee7", Some(patch.as_path()), [Right, Right, Right]),
    ] {
        let commit = git(&source, &["rev-parse", version]);
        let grade = riki_grader().grade(&source, &commit, diff).await;
        let label = if diff.is_some() { "riki-right" } else { version };
        let runs: Vec<_> = grade.suite.iter().map(|run| (run.passed, &run.red)).collect();
        println!("{label}: {:?}\n  suite: {runs:?}", grade.outcome());
        for row in &grade.rows {
            println!(
                "  {}: {:?} {}",
                row.name,
                row.verdict,
                row.answer.as_deref().unwrap_or("-")
            );
        }
        let verdicts: Vec<_> = grade.rows.iter().map(|row| row.verdict.clone()).collect();
        let is_held = grade.outcome() == Outcome::Holds;
        if verdicts != wanted || is_held != diff.is_some() || !grade.suite.last().unwrap().passed {
            unexpected.push(format!("{label}: {grade:#?}"));
        }
    }
    assert!(unexpected.is_empty(), "{}", unexpected.join("\n"));
}

/// A repair that holds, in the files that this Work may change and with the old tests as they
/// are. One that asks for the tab after git's `!` would be shorter, but the sample of an old
/// test has none.
const EASY: &str = "sed -i \"s/let whole = line.starts_with('!')/let whole = (line.starts_with('!') \\&\\& line.contains('['))/\" core/src/store.rs";

#[tokio::test]
#[ignore = "builds `riki` and needs the recorded runs on this machine; pays nothing"]
async fn rehearsal_on_the_recorded_plan() {
    let results = TempDir::new().unwrap();
    let folder = results.path().to_path_buf();
    let trial = recorded_trial(folder.clone(), PART_A, 2_000);
    let client = |asked: Asked| Arc::new(director(&[repair_answer(asked)]));
    let answers = trial.ask_for_the_causes(client).await.unwrap();
    assert_eq!(answers.len(), TRIES);
    let prompt = std::fs::read_to_string(folder.join("prompt.md")).unwrap();
    let out = std::env::temp_dir().join("loopr-repair-direction-prompt.md");
    std::fs::write(&out, &prompt).unwrap();
    println!("the prompt of Part A: {}", out.display());
    for there in [
        "LOCAL_POLICY_REFUSED",
        "+fn browser_message_cr_terminated_hook_does_not_leak_git_error_line",
        "+fn browser_message_keeps_a_rejection_reason_with_a_cr_whole",
    ] {
        assert!(prompt.contains(there), "{there} is not in the prompt");
    }

    drop(trial);
    let trial = recorded_trial(folder.clone(), BOTH_PARTS, 2_000);
    let client = |asked: Asked| {
        let mut commands = vec![format!(
            "ls -A {}; git log --all --oneline | head -1",
            std::env::var("HOME").unwrap()
        )];
        if matches!(asked, Asked::With(_)) {
            commands.push(EASY.to_string());
        } else {
            // It has to change something, or there is nothing to propose.
            commands.push("sed -i '1s/^/\\n/' core/src/store/tests.rs".to_string());
        }
        commands.push("cargo test --workspace --all-features --no-fail-fast 2>&1 | tail -5".to_string());
        Arc::new(implementer(&commands))
    };
    let summary = trial.repair(&counted("1 2 3 4").unwrap(), client).await.unwrap();
    assert!(
        summary.contains("hold with an answer: 5 of 5, without: 0 of 5."),
        "{summary}"
    );
    let log = std::fs::read_to_string(folder.join("repair-with-1.log")).unwrap();
    assert!(log.contains("8c5ea70") && log.contains("test result: ok"), "{log}");
    assert!(!log.contains(".local\\n"), "the jail shows the home folder: {log}");
}

// ---------- Scripted replies ----------

const CAUSE: &str = "the name is taken for granted";
const GUIDANCE: &str = "Test the call without a name too.";

fn priced() -> ScriptedLlm {
    let llm = ScriptedLlm::new();
    llm.set_usage(Usage {
        input_tokens: 10_000,
        output_tokens: 1_000,
        ..Usage::default()
    });
    llm
}

fn repair_answer(asked: Asked) -> Value {
    json!({ "cause": format!("{CAUSE}, {asked:?}"), "answer": "repair", "guidance": GUIDANCE, "files": [] })
}

fn director(answers: &[Value]) -> ScriptedLlm {
    let llm = priced();
    for input in answers {
        let (tool_name, input) = ("direct_repair".to_string(), input.clone());
        llm.queue_tool_for(&DirectorConfig::default().model, Ok(ToolCall { tool_name, input }));
    }
    llm
}

fn turns(turns: impl IntoIterator<Item = Result<Turn, LlmError>>) -> ScriptedLlm {
    let llm = priced();
    for turn in turns {
        llm.queue_turn_for(&ImplementerConfig::default().model, turn);
    }
    llm
}

/// One command per round, and then it proposes.
fn implementer(commands: &[String]) -> ScriptedLlm {
    let run = |command: &String| Ok(asks([("bash", json!({ "command": command }))]));
    let propose = asks([("propose_bundle", json!({ "claims": ["it is repaired"] }))]);
    turns(commands.iter().map(run).chain([Ok(propose)]))
}

/// The API is away for as long as loopr asks again.
fn outage(ask: impl Fn(LlmError)) {
    for _ in 0..agents::RETRY_MAX_ATTEMPTS {
        let reason = RetryableReason::RateLimited { retry_after: Some(0) };
        ask(LlmError::Retryable { reason });
    }
}

// ---------- The free twin ----------

const NO_NAME_YET: &str = "echo hello\n";
/// What the first repair broke.
const ONE_WORD: &str = "echo \"hello ${1%% *}\"\n";
const BY_HAND: &str = "echo \"hello $1\"\n";
/// The later commit, which nobody may see.
const HOLDS: &str = "echo \"hello ${1:-you}\"\n";

const SUITE: &str = "[ \"$(sh greet.sh Ann | cut -c1-5)\" = hello ] && echo 'test it_greets ... ok' && exit\n\
                     echo 'test it_greets ... FAILED'; exit 1\n";
const SMALL_ROWS: &str = "said=$(sh greet.sh ${2:+\"$2\"}); echo \"ANSWER $said\"; [ \"$said\" = \"$3\" ]\n";

/// The same story as that of `riki`, with a script of one line.
struct Twin {
    dir: TempDir,
    results: TempDir,
}

fn finding(sentence: usize, defect: &str, answer: &str) -> AuditFinding {
    let run = ProofRun {
        exit_code: 10,
        output: answer.to_string(),
    };
    let runs = ProofRuns {
        not_run: None,
        runs: vec![run.clone(), run],
    };
    AuditFinding {
        defect: defect.to_string(),
        blocking: true,
        sentence: Some(sentence),
        proof: Some(Proof {
            start_command: "sh greet.sh".to_string(),
            script: format!("# {defect}\nexit 10\n"),
            old: runs.clone(),
            new: runs,
        }),
        ..AuditFinding::default()
    }
}

fn small_grader() -> Grader {
    let row = |number: usize, input: &str, output: &str| Row {
        name: format!("row {number}"),
        command: format!("sh rows.sh {number} '{input}' '{output}'"),
    };
    Grader {
        suite: "sh suite.sh".to_string(),
        suite_limit: Duration::from_secs(20),
        file: ("rows.sh".to_string(), SMALL_ROWS.to_string()),
        appended: None,
        rows: vec![
            row(1, "Ann", "hello Ann"),
            row(2, "Ann Lee", "hello Ann Lee"),
            row(3, "", "hello you"),
        ],
        row_limit: Duration::from_secs(20),
    }
}

impl Twin {
    /// `None` on a host that cannot make a sandbox.
    fn new() -> Option<Self> {
        tools::jail::required_by_a_test().then(|| Self {
            dir: TempDir::new().unwrap(),
            results: TempDir::new().unwrap(),
        })
    }

    fn trial(&self, cap: &str) -> Trial {
        let source = self.dir.path();
        if source.join(".git").exists() {
            std::fs::remove_dir_all(source.join(".git")).unwrap();
        }
        init(source);
        let next = |greet: &str, message: &str| commit(source, &[("greet.sh", greet), ("suite.sh", SUITE)], message);
        let base = next("echo\n", "before the plan");
        let heads = [
            next(NO_NAME_YET, "the merged branch"),
            next(ONE_WORD, "the first repair"),
            next(BY_HAND, "a repair by hand"),
        ];
        next(HOLDS, "a later repair");

        let goals = "## Goals\n\n- greet.sh greets by the whole name\n- greet.sh greets you without a name\n";
        let mut plan = Plan::new(goals.to_string());
        plan.branch = Some("loopr/plan-greeting".to_string());
        plan.base_commit = Some(base.clone());
        let mut first = finding(1, "the name is missing", "hello");
        let mut second = finding(1, "the family name is cut", "hello Ann");
        let mut audits = Vec::new();
        for (round, head) in (1..).zip(heads) {
            let mut audit = Audit::new(plan.id.clone(), round, Some(base.clone()), head);
            audit.outcome = Some(AuditOutcome::Reviewed);
            audit.findings = match round {
                1 => vec![first.clone()],
                2 => vec![first.clone(), second.clone()],
                _ => vec![
                    first.clone(),
                    second.clone(),
                    finding(2, "nobody is greeted without a name", "hello "),
                ],
            };
            // Each is repaired in the next round.
            [&mut first, &mut second][(round as usize - 1).min(1)].blocking = false;
            audits.push(audit);
        }
        let mut built = Work::new(plan.id.clone(), "Greet by name".to_string());
        built.files = vec!["greet.sh".to_string()];
        built.plan_requirements = vec![1, 2];
        built.status = WorkStatus::Done;
        let mut repair = Work::new(plan.id.clone(), "Repair what the first audit found".to_string());
        repair.files = built.files.clone();
        repair.fixes_audit = Some(audits[0].id.clone());
        repair.status = WorkStatus::Done;
        Trial {
            case: Case {
                plan,
                works: vec![built, repair],
                audits,
                source: source.to_path_buf(),
            },
            budget: budget(cap, 2_000, self.results.path()),
            results: self.results.path().to_path_buf(),
            grader: small_grader(),
            pair_dollars: 0.2,
        }
    }

    fn file(&self, name: &str) -> String {
        std::fs::read_to_string(self.results.path().join(name)).unwrap_or_else(|e| panic!("{name}: {e}"))
    }

    /// Part A with an answer that every try gives.
    async fn asked(&self) {
        let client = |asked| Arc::new(director(&[repair_answer(asked)]));
        self.trial(PART_A).ask_for_the_causes(client).await.unwrap();
    }
}

/// Holds with an answer, and changes nothing that helps without one.
fn passing(asked: Asked) -> ScriptedLlm {
    let greet = if matches!(asked, Asked::With(_)) { HOLDS } else { ONE_WORD };
    let write = format!("cat > greet.sh <<'END'\n{greet}END\ngit log --all --format=%s");
    implementer(&[write])
}

fn all() -> std::collections::BTreeSet<usize> {
    counted("1 2 3 4 5").unwrap()
}

#[tokio::test]
async fn both_parts_run_on_the_questions_and_the_orders_of_loopr() {
    let Some(twin) = Twin::new() else { return };
    twin.asked().await;
    let prompt = twin.file("prompt.md");
    for there in [
        "You direct the repairs of a finished branch",
        "nobody is greeted without a name",
        "+echo \"hello ${1%% *}\"",
        "+echo \"hello $1\"",
        "- greet.sh",
    ] {
        assert!(prompt.contains(there), "{there:?} is not in {prompt}");
    }
    for later in ["hello ${1:-you}", "a later repair"] {
        assert!(!prompt.contains(later), "{later:?} is in {prompt}");
    }

    let trial = twin.trial(BOTH_PARTS);
    let summary = trial.repair(&all(), |asked| Arc::new(passing(asked))).await.unwrap();
    let share = "hold with an answer: 5 of 5, without: 0 of 5. The share with an answer is higher.";
    assert!(summary.contains(share), "{summary}");
    // Five answers at $0.06, and ten attempts of two rounds at $0.03.
    assert!(summary.contains("both parts together: $0.9000 of $20.00"), "{summary}");
    for number in 1..=TRIES {
        let (with, without) = (Asked::With(number), Asked::Without(number));
        let words = format!("{CAUSE}, {:?}", Asked::Director(number));
        for (asked, is_directed) in [(with, true), (without, false)] {
            let attempt = trial.attempt(asked).unwrap();
            assert_eq!(attempt.end, End::Proposed);
            assert_eq!(attempt.order.direction, is_directed.then_some(0));
            let log = twin.file(&format!("{}.log", name(asked)));
            for text in [&words, GUIDANCE] {
                assert_eq!(log.contains(text), is_directed, "{text:?} in {log}");
            }
            assert!(log.contains("nobody is greeted without a name"), "{log}");
            assert!(log.contains("a repair by hand"), "the history: {log}");
            assert!(!log.contains("a later repair"), "a later commit: {log}");
        }
        assert!(
            twin.file(&format!("{}.diff", name(with)))
                .contains("+echo \"hello ${1:-you}\"")
        );
    }
}

#[tokio::test]
async fn a_part_that_has_run_is_not_paid_for_again() {
    let Some(twin) = Twin::new() else { return };
    twin.asked().await;
    let nobody = |_: Asked| -> Arc<ScriptedLlm> { panic!("somebody was asked again") };
    assert_eq!(
        twin.trial(PART_A).ask_for_the_causes(nobody).await.unwrap().len(),
        TRIES
    );
    let first = twin
        .trial(BOTH_PARTS)
        .repair(&all(), |asked| Arc::new(passing(asked)))
        .await;
    assert_eq!(twin.trial(BOTH_PARTS).repair(&all(), nobody).await, first);
}

/// It is not replaced either.
#[tokio::test]
async fn an_answer_that_orders_no_repair_gets_none() {
    let Some(twin) = Twin::new() else { return };
    let client = |asked| {
        Arc::new(match asked {
            Asked::Director(2) => director(&[json!({ "cause": CAUSE, "answer": "design", "question": "Who?" })]),
            Asked::Director(4) => director(&[json!({ "answer": "repair" }), json!({}), json!({ "cause": CAUSE })]),
            _ => director(&[repair_answer(asked)]),
        })
    };
    let trial = twin.trial(PART_A);
    let answers = trial.ask_for_the_causes(client).await.unwrap();
    assert!(matches!(
        answers[1].direction.as_ref().unwrap().answer,
        DirectionAnswer::Design { .. }
    ));
    assert_eq!((&answers[3].direction, answers[3].calls), (&None, 3));
    let why = answers[3].why_none.as_ref().unwrap();
    assert!(why.contains("none of its 3 answers counts"), "{why}");

    drop(trial);
    let trial = twin.trial(BOTH_PARTS);
    let unused = |_: Asked| -> Arc<ScriptedLlm> { panic!("Part B began") };
    let refused = trial.repair(&counted("1 2 3 4").unwrap(), unused).await.unwrap_err();
    assert!(refused.contains("cause 4 cannot count"), "{refused}");
    let causes = counted("1 2 3 5").unwrap();
    let summary = trial.repair(&causes, |asked| Arc::new(passing(asked))).await.unwrap();
    assert!(
        summary.contains("hold with an answer: 3 of 3, without: 0 of 5."),
        "{summary}"
    );
    let none = "repair-with-2: the answer orders no repair";
    assert!(summary.contains(none), "{summary}");
    assert!(trial.attempt(Asked::With(4)).is_none() && trial.attempt(Asked::Without(4)).is_some());
}

#[test]
fn part_b_needs_four_causes_that_count() {
    assert_eq!(
        counted("5 1 2 4").unwrap().into_iter().collect::<Vec<_>>(),
        [1, 2, 4, 5]
    );
    for few in ["1 2 3", "", "1 1 1 1 2"] {
        let why = counted(few).unwrap_err();
        assert!(why.contains("Part A has not passed"), "{why}");
    }
    for wrong in ["1 2 3 6", "0 1 2 3", "1,2,3,4", "all"] {
        assert!(counted(wrong).unwrap_err().contains("is not the number of a try"));
    }
}

#[tokio::test]
async fn an_outage_is_no_result_and_is_asked_again() {
    let Some(twin) = Twin::new() else { return };
    let without = |away: Asked| {
        move |asked: Asked| {
            if asked != away {
                return Arc::new(match asked {
                    Asked::Director(_) => director(&[repair_answer(asked)]),
                    _ => passing(asked),
                });
            }
            let llm = priced();
            outage(|e| llm.queue_tool_for(&DirectorConfig::default().model, Err(e)));
            outage(|e| llm.queue_turn_for(&ImplementerConfig::default().model, Err(e)));
            Arc::new(llm)
        }
    };
    let trial = twin.trial(PART_A);
    let why = trial.ask_for_the_causes(without(Asked::Director(3))).await.unwrap_err();
    assert!(
        why.contains("NO RESULT") && why.contains("cause 3") && why.contains("rate limited"),
        "{why}"
    );
    assert!(trial.answer(3).is_none() && trial.answer(5).is_some());
    drop(trial);
    let trial = twin.trial(PART_A);
    let only_that = |asked| match asked {
        Asked::Director(3) => Arc::new(director(&[repair_answer(asked)])),
        other => panic!("{other:?} was asked again"),
    };
    assert_eq!(trial.ask_for_the_causes(only_that).await.unwrap().len(), TRIES);
    drop(trial);

    let trial = twin.trial(BOTH_PARTS);
    let why = trial.repair(&all(), without(Asked::Without(2))).await.unwrap_err();
    assert!(
        why.contains("repair-without-2: llm error") && why.contains("rate limited"),
        "{why}"
    );
    assert!(why.contains("pair 2 does not count"), "{why}");
    assert!(why.contains("hold with an answer: 1 of 1, without: 0 of 1."), "{why}");
    assert!(trial.attempt(Asked::With(3)).is_none(), "another pair was begun");
    assert!(twin.file("repair-without-2-no-result-1.json").contains("NoResult"));
    let again = |asked| match asked {
        Asked::With(1 | 2) | Asked::Without(1) => panic!("{asked:?} was paid for again"),
        _ => Arc::new(passing(asked)),
    };
    let summary = trial.repair(&all(), again).await.unwrap();
    assert!(
        summary.contains("hold with an answer: 5 of 5, without: 0 of 5."),
        "{summary}"
    );
}

#[tokio::test]
async fn a_refusal_of_the_model_is_a_try_that_failed() {
    let Some(twin) = Twin::new() else { return };
    let refused = || LlmError::Fatal {
        reason: FatalReason::Refused {
            message: "no".to_string(),
            usage: Usage::default(),
        },
    };
    let client = |asked| {
        if asked != Asked::Director(1) {
            return Arc::new(director(&[repair_answer(asked)]));
        }
        let llm = priced();
        llm.queue_tool_for(&DirectorConfig::default().model, Err(refused()));
        Arc::new(llm)
    };
    let answers = twin.trial(PART_A).ask_for_the_causes(client).await.unwrap();
    assert!(answers[0].direction.is_none() && answers[0].why_none.is_some());
}

/// A pair that the cap has cut in two compares nothing.
#[tokio::test]
async fn the_money_ends_with_whole_pairs() {
    let Some(twin) = Twin::new() else { return };
    twin.asked().await;
    // The answers cost $0.30, and a pair $0.12.
    let trial = twin.trial("0.65");
    let why = trial
        .repair(&all(), |asked| Arc::new(passing(asked)))
        .await
        .unwrap_err();
    assert!(
        why.contains("pair 3 was not begun: $0.11 is left, and it needs $0.20"),
        "{why}"
    );
    assert!(why.contains("hold with an answer: 2 of 2, without: 0 of 2."), "{why}");
    drop(trial);

    let mut trial = twin.trial("0.65");
    trial.pair_dollars = 0.0;
    let why = trial
        .repair(&all(), |asked| Arc::new(passing(asked)))
        .await
        .unwrap_err();
    assert!(why.contains("the cost cap of $0.65 stops the test"), "{why}");
    assert!(
        why.contains("pair 3 does not count: a part of it has no result"),
        "{why}"
    );
    assert!(why.contains("hold with an answer: 2 of 2, without: 0 of 2."), "{why}");
}

#[tokio::test]
async fn an_attempt_without_a_proposal_does_not_hold() {
    let Some(twin) = Twin::new() else { return };
    twin.asked().await;
    let client = |asked| match asked {
        Asked::With(1) => Arc::new(turns([Ok(asks([("need_help", json!({ "reason": "who is it?" }))]))])),
        _ => Arc::new(passing(asked)),
    };
    let trial = twin.trial(BOTH_PARTS);
    let summary = trial.repair(&all(), client).await.unwrap();
    assert!(
        summary.contains("hold with an answer: 4 of 5, without: 0 of 5."),
        "{summary}"
    );
    let end = trial.attempt(Asked::With(1)).unwrap().end;
    assert!(
        matches!(&end, End::NoProposal(why) if why.contains("who is it?")),
        "{end:?}"
    );
}

/// Grade `greet` on the version that was repaired by hand.
async fn graded(twin: &Twin, grader: Grader, greet: &str) -> repairs::grade::Grade {
    let trial = twin.trial("1");
    let source = &trial.case.source;
    let head = &trial.case.blocked().head_commit;
    let changed = TempDir::new().unwrap();
    repairs::case::copy(source, head, changed.path());
    std::fs::write(changed.path().join("greet.sh"), greet).unwrap();
    let diff = twin.results.path().join("graded.diff");
    git(changed.path(), &["diff", &format!("--output={}", diff.display())]);
    grader.grade(source, head, Some(&diff)).await
}

#[tokio::test]
async fn a_repair_holds_only_with_every_row_and_the_whole_suite() {
    let Some(twin) = Twin::new() else { return };
    let wrong = |rows: &str| Outcome::DoesNotHold(rows.to_string());
    for (greet, outcome) in [
        (HOLDS, Outcome::Holds),
        (NO_NAME_YET, wrong("row 1 is wrong; row 2 is wrong; row 3 is wrong")),
        (ONE_WORD, wrong("row 2 is wrong; row 3 is wrong")),
        (BY_HAND, wrong("row 3 is wrong")),
    ] {
        let grade = graded(&twin, small_grader(), greet).await;
        assert_eq!(grade.outcome(), outcome, "{greet}: {grade:#?}");
        assert_eq!(grade.suite.len(), 1, "a green suite runs once");
    }

    let mut grader = small_grader();
    grader.suite = "echo 'test it_greets ... ok'; echo 'test it_waits ... FAILED'; exit 1".to_string();
    let grade = graded(&twin, grader, HOLDS).await;
    assert_eq!(
        grade.outcome(),
        wrong("the suite is red 3 times: [\"it_waits\"]"),
        "{grade:#?}"
    );
}

#[tokio::test]
async fn a_red_test_is_run_again_and_a_build_that_fails_is_not() {
    let Some(twin) = Twin::new() else { return };
    // Red in the first run, green in the second.
    let mut grader = small_grader();
    grader.suite = "[ -e ran ] && exit; touch ran; echo 'test it_waits ... FAILED'; exit 1".to_string();
    let grade = graded(&twin, grader, HOLDS).await;
    let passed: Vec<bool> = grade.suite.iter().map(|run| run.passed).collect();
    assert_eq!((passed, grade.outcome()), (vec![false, true], Outcome::Holds));

    let mut grader = small_grader();
    grader.suite = "echo 'error: could not compile'; exit 101".to_string();
    let grade = graded(&twin, grader, HOLDS).await;
    assert_eq!(grade.suite.len(), 1);
    assert_eq!(
        grade.outcome(),
        Outcome::DoesNotHold("the suite is red 1 times: []".to_string())
    );
}

/// A row that breaks before the code has answered says nothing about the repair.
#[tokio::test]
async fn a_row_without_an_answer_is_unclear_and_not_wrong() {
    let Some(twin) = Twin::new() else { return };
    let mut grader = small_grader();
    grader.rows[1].command = "echo 'no such folder'; exit 101".to_string();
    let grade = graded(&twin, grader, HOLDS).await;
    assert_eq!(grade.outcome(), Outcome::Unclear("no answer from row 2".to_string()));
    let mut grader = small_grader();
    grader.rows[1].command = "echo ANSWER; sleep 60".to_string();
    grader.row_limit = Duration::from_secs(2);
    let grade = graded(&twin, grader, HOLDS).await;
    assert!(
        grade
            .rows
            .iter()
            .all(|row| row.name != "row 2" || row.verdict == Verdict::Unclear)
    );
}
