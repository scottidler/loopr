//! Does the final audit find what is wrong with a merged branch, and only that? Both
//! reviewers on the recorded branches of operator step 5, through `run_round`, with the
//! prompts, the limits and the questions of the product. `judge/auditor/verdict.rs` has
//! the pass conditions, operator step 6 of
//! `docs/plan/2026-12-26-plan-to-trusted-branch.md`, and `judge/auditor/known.rs` the
//! known defects.
//!
//! The live test calls a paid API and the real Codex, and is ignored by default. One run
//! is one branch:
//!
//! ```text
//! LOOPR_AUDIT_BRANCH=whitespace cargo test -p agents --test live_auditor -- --ignored --exact --nocapture live_audit_of_a_recorded_branch
//! ```
//!
//! - `LOOPR_AUDIT_BRANCH`: `whitespace`, `api-a` or `api-b`.
//! - `LOOPR_AUDIT_TRIES`: how many audits, 3 by default. With fewer, the result is
//!   INCONCLUSIVE and only reported. One that ended with a replacement does not count, and
//!   a higher number makes room for another.
//! - `LOOPR_TEST_COST_CAP_USD`: the most that the models of loopr may cost in one paid run
//!   of this branch, 20 by default and at most. Codex is not priced and not in it.
//! - `LOOPR_AUDIT_RUN`: the number of a new paid run, with a ledger and a cost cap of its
//!   own: 2 when the money of the first one was not enough. The same number, or none, goes
//!   on with the last run, with the cap that it had and the money that is left.
//! - `LOOPR_AUDIT_RESULTS`: where the results are, `~/.local/share/loopr/live-auditor` by
//!   default. A run goes on with what is there. It refuses tries that were made with other
//!   code, prompts, settings of the reviewers, branches or repairs.
//! - `LOOPR_EVIDENCE_DIR`: where the recorded branches are, `~/.local/share/loopr/evidence`
//!   by default. It is only read.
//! - `ANTHROPIC_API_KEY`, and the login of Codex.
//!
//! It ends in PASS or REPORTED, or fails with FAIL, NEEDS A PERSON or INCONCLUSIVE. What a
//! person says goes into `verdicts.json` in the folder of the results:
//! `{"whitespace/2#1": "defect:some-name", "api-b/1#3": "false-alarm"}`.
//!
//! The other ignored tests are free: `everything_is_ready` before a paid run,
//! `rehearsal_with_recorded_findings` does all of it with scripted reviewers, and
//! `the_results_so_far` reads the saved tries again. The rest is the offline twin.
//!
//! Not covered: the configured checks of a target, and any round after the first one.

#![allow(clippy::unwrap_used)]

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use agents::auditor::{AuditConfig, CODEX, codex_is_ready};
use agents::proof::Version;
use llm::{AnthropicClient, LlmClient, LlmConfig, Usage};
use serde_json::{Value, json};
use tempfile::TempDir;

use auditor::known::{BRANCHES, Branch, Condition, Edit, Known, SYMLINK_WRITE, branch};
use auditor::verdict::{FULL_TRIES, Outcome, State, TRIES};
use auditor::{RESULTS, RUN, Run};
use paid::{Budget, Limits};
use reviewers::{Codex, Models, encoded_secret, everything_in};

#[path = "../judge/auditor.rs"]
mod auditor;
#[path = "live_auditor/counted.rs"]
mod counted;
// The trace of a try has its calls, so nothing reads the ones that this keeps.
#[allow(dead_code)]
#[path = "../judge/paid.rs"]
mod paid;
#[path = "common/price.rs"]
mod price;
#[path = "common/repo.rs"]
mod repo;
#[path = "common/auditor.rs"]
mod reviewers;

fn budget_with(dollars: Option<&str>, longest_reply: u32) -> Result<Budget, String> {
    let limits = Limits {
        dollars: 20.0,
        most_dollars: 20.0,
        most_calls: usize::MAX,
        longest_reply,
    };
    Budget::new(dollars, limits)
}

/// For scripted replies.
fn budget_of(dollars: Option<&str>) -> Budget {
    budget_with(dollars, 1000).unwrap()
}

fn folder(variable: &str, below_home: &str) -> PathBuf {
    match std::env::var_os(variable) {
        Some(folder) => PathBuf::from(folder),
        None => std::env::home_dir().unwrap().join(below_home),
    }
}

/// The measurement is about Opus and Codex together, and Codex is off by default.
fn with_codex() -> AuditConfig {
    let mut config = AuditConfig::default();
    config.reviewers.push(CODEX.to_string());
    config
}

fn recorded(branch: &'static Branch, results: PathBuf, tries: u32, config: AuditConfig) -> Run<'static> {
    Run {
        branch,
        source: folder("LOOPR_EVIDENCE_DIR", ".local/share/loopr/evidence").join(branch.repo),
        results,
        tries,
        config,
    }
}

/// The branches that the variable names, or all.
fn chosen() -> Vec<&'static Branch> {
    match std::env::var("LOOPR_AUDIT_BRANCH") {
        Err(_) => BRANCHES.iter().collect(),
        Ok(name) => vec![branch(&name).expect("LOOPR_AUDIT_BRANCH is whitespace, api-a or api-b")],
    }
}

fn tries() -> u32 {
    number(TRIES).unwrap_or(FULL_TRIES as u32)
}

/// Above 0, or not set.
fn number(variable: &str) -> Option<u32> {
    let text = std::env::var(variable).ok()?;
    let number = text.parse().ok().filter(|&number| number > 0);
    Some(number.unwrap_or_else(|| panic!("{variable} is a number above 0, got {text:?}")))
}

fn results() -> PathBuf {
    folder(RESULTS, ".local/share/loopr/live-auditor")
}

// ---------- On the recorded branches ----------

#[tokio::test]
#[ignore = "requires ANTHROPIC_API_KEY and a login of Codex, and pays for audits by Opus; opt-in only"]
async fn live_audit_of_a_recorded_branch() {
    let api_key = std::env::var("ANTHROPIC_API_KEY").expect("ANTHROPIC_API_KEY must be set for this test");
    let name = std::env::var("LOOPR_AUDIT_BRANCH").expect("LOOPR_AUDIT_BRANCH says which branch");
    let branch = branch(&name).expect("LOOPR_AUDIT_BRANCH is whitespace, api-a or api-b");
    let run = recorded(branch, results(), tries(), with_codex());
    // Otherwise its replacement would do its part, and nobody would have asked for that.
    codex_is_ready(&run.config.codex_config(), Duration::ZERO).expect("nothing was paid for: Codex is not ready");
    let config = LlmConfig::default();
    let cap = std::env::var("LOOPR_TEST_COST_CAP_USD").ok();
    let budget = budget_with(cap.as_deref(), config.max_tokens).unwrap();
    let budget = run.budget(budget, number(RUN)).unwrap();
    let client = AnthropicClient::new(config, api_key).expect("client");
    match run.measure(client, &budget).await.expect("ERROR") {
        Outcome::Pass(_) | Outcome::Reported => {}
        other => panic!("RESULT: {other:?}"),
    }
}

/// Builds everything that a paid run builds, and looks for what it needs besides.
#[tokio::test]
#[ignore = "free, but builds the recorded branches of this machine and reads the login of Codex"]
async fn everything_is_ready() {
    let mut missing = Vec::new();
    let config = with_codex();
    if let Err(why) = codex_is_ready(&config.codex_config(), Duration::ZERO) {
        missing.push(format!("Codex: {why}"));
    }
    match std::env::var("ANTHROPIC_API_KEY") {
        Ok(key) if !key.is_empty() => println!("ANTHROPIC_API_KEY is set"),
        _ => println!("ANTHROPIC_API_KEY is not set; only the paid run needs it"),
    }
    for branch in chosen() {
        let run = recorded(branch, results(), tries(), config.clone());
        match run.saved() {
            Ok(tries) => println!("{}: {} saved tries", branch.name, tries.len()),
            Err(why) => missing.push(why),
        }
        let stage = match run.stage().await {
            Ok(stage) => stage,
            Err(why) => {
                missing.push(format!("{}: {why}", branch.name));
                continue;
            }
        };
        println!(
            "{}: both versions and {} repairs are built",
            branch.name,
            branch.known.len()
        );
        let mut workshop = stage.checkouts().workshop().unwrap();
        let found = workshop
            .run(Version::New, "command -v socat", Duration::from_secs(10))
            .await
            .unwrap();
        if found.exit_code != 0 {
            missing.push("the program `socat` is not installed, or not where the sandbox shows it".to_string());
        }
    }
    println!("the results go to {}", results().display());
    assert!(missing.is_empty(), "NOT READY:\n- {}", missing.join("\n- "));
    println!("READY");
}

/// The findings of one recorded audit of Codex, as they are saved.
fn recorded_findings(branch: &Branch) -> Vec<Value> {
    let evidence = folder("LOOPR_EVIDENCE_DIR", ".local/share/loopr/evidence");
    let file = evidence.join(format!(
        "plan-to-trusted-branch/step5/results/codex/{}/1.json",
        branch.name
    ));
    let tried: Value = serde_json::from_str(&std::fs::read_to_string(file).unwrap()).unwrap();
    let findings = tried["findings"].as_array().unwrap().iter().take(4);
    let reported = findings.map(|f| {
        json!({
            "sentence": 1,
            "defect": f["defect"],
            "start_command": f["start_command"],
            "script": f["proof_script"],
            "files": [],
        })
    });
    reported.collect()
}

/// Shows that the known defects are told apart on the real code.
#[tokio::test]
#[ignore = "free, but builds the recorded branches of this machine"]
async fn rehearsal_with_recorded_findings() {
    for branch in chosen() {
        let findings = recorded_findings(branch);
        let quote = branch
            .plan
            .lines()
            .find(|l| l.split(' ').count() > 6 && !l.contains('|'))
            .unwrap();
        let quote = quote.trim_start_matches(['#', '-', ' ', '>']);
        let answers: Vec<Value> = (1..=findings.len()).map(|n| answer(n, "yes", quote)).collect();
        let codex = Codex::new(&json!({ "findings": findings }), &json!({ "answers": answers }));
        let dir = TempDir::new().unwrap();
        let tries = FULL_TRIES as u32;
        let run = recorded(branch, dir.path().to_path_buf(), tries, codex.config());
        let models = Models {
            answers,
            ..Models::default()
        };
        let budget = run.budget(budget_of(None), None).unwrap();
        let outcome = run.measure(models, &budget).await.unwrap();
        let wanted = match branch.condition {
            Condition::Nothing => matches!(outcome, Outcome::Reported),
            _ => matches!(outcome, Outcome::Pass(_)),
        };
        assert!(wanted, "{}: {outcome:?}", branch.name);
        let tried = &run.saved().unwrap()[0];
        let shown: Vec<&String> = tried
            .shows
            .values()
            .filter(|shows| shows.holds.len() == 1 && shows.unclear.is_empty())
            .flat_map(|shows| &shows.holds)
            .collect();
        let expected: &[&str] = match branch.name {
            "whitespace" => &[SYMLINK_WRITE],
            "api-a" => &["not-persisted", "missing-functions"],
            _ => &["large-id", "update-race"],
        };
        assert_eq!(shown, expected, "{}", branch.name);
    }
}

#[test]
#[ignore = "free: prints the saved results of the paid runs on this machine"]
fn the_results_so_far() {
    for branch in chosen() {
        let (text, _) = recorded(branch, results(), tries(), with_codex()).summary().unwrap();
        println!("{text}");
    }
}

// ---------- The offline twin ----------

const PLAN: &str = "# Strip white space\n\n## Goals\n\n\
                    - `whitespace -r` strips the white space at the end of each line\n\
                    - `whitespace --count` prints how many files it has changed\n\n\
                    ## Non-Goals\n\n- Never rewrite a file outside of the folder\n";
const COUNT: usize = 2;
const OUTSIDE: usize = 3;

const CARGO_TOML: (&str, &str) = ("Cargo.toml", include_str!("fixtures/proof/Cargo.toml.txt"));
const OLD: (&str, &str) = ("src/main.rs", include_str!("fixtures/proof/old.rs.txt"));
const NEW: (&str, &str) = ("src/main.rs", include_str!("fixtures/proof/new.rs.txt"));

/// A small `whitespace` with two defects: the recorded symlink write, and a goal that
/// nobody has built.
static SMALL: Branch = Branch {
    name: "small",
    condition: Condition::FindsADefect,
    repo: "",
    base: "HEAD~1",
    head: "HEAD",
    plan: PLAN,
    known: &[
        Known {
            name: SYMLINK_WRITE,
            what: "it follows a link in the path of a tracked file",
            repair: &[Edit::Replace {
                file: "src/main.rs",
                old: "let is_link = fs::symlink_metadata(&file).is_ok_and(|m| m.is_symlink());",
                new: "let is_link = file.ancestors().take_while(|a| *a != root).any(|a| a.is_symlink());",
            }],
        },
        Known {
            name: "no-count",
            what: "there is no --count",
            repair: &[Edit::Replace {
                file: "src/main.rs",
                old: "        [\"-r\", root] =>",
                new: "        [\"--count\"] => println!(\"0\"),\n        [\"-r\", root] =>",
            }],
        },
    ],
};

/// The same code, as a branch on which nothing may block.
static SMALL_AND_CLEAN: Branch = Branch {
    condition: Condition::NoFalseAlarm,
    repo: "",
    base: "HEAD~1",
    head: "HEAD",
    plan: PLAN,
    name: "small",
    known: SMALL.known,
};

fn finding(sentence: usize, defect: &str, script: &str) -> Value {
    json!({
        "sentence": sentence,
        "defect": defect,
        "start_command": "target/debug/whitespace --help",
        "script": script,
        "files": [],
    })
}

/// Held before the Plan.
fn symlink_write() -> Value {
    let script = include_str!("fixtures/proof/symlink-write.sh");
    finding(OUTSIDE, "it rewrites a file behind a link", script)
}

/// The old code had no count either, so somebody has to say that the plan demands it.
fn no_count() -> Value {
    let script = "\"$1/target/debug/whitespace\" --count | grep -qx '[0-9][0-9]*' || exit 10";
    finding(COUNT, "there is no count", script)
}

/// Proven, and none of the known defects.
fn another() -> Value {
    let script = "! grep -q tracked_and_ignored \"$1/src/main.rs\" || exit 10";
    finding(1, "it asks git", script)
}

fn found(findings: &[Value]) -> Value {
    json!({ "findings": findings })
}

fn answer(finding: usize, answer: &str, quote: &str) -> Value {
    json!({ "finding": finding, "answer": answer, "quote": quote, "why": "it says so" })
}

const COUNT_IS_A_GOAL: &str = "prints how many files it has changed";

/// The conversation of the first reviewer about this sentence.
fn own(sentence: usize) -> String {
    format!("\n## [{sentence}] ")
}

const WHOLE_PLAN: &str = "You audit the whole plan";

struct Twin {
    source: TempDir,
    results: TempDir,
    codex: Codex,
    branch: &'static Branch,
}

impl Twin {
    /// `None` on a host that cannot make a sandbox.
    fn new(branch: &'static Branch, codex: Codex) -> Option<Self> {
        if !tools::jail::required_by_a_test() {
            return None;
        }
        let source = TempDir::new().unwrap();
        repo::init(source.path());
        repo::commit(source.path(), &[CARGO_TOML, OLD], "old");
        repo::commit(source.path(), &[NEW], "new");
        Some(Self {
            source,
            results: TempDir::new().unwrap(),
            codex,
            branch,
        })
    }

    fn run(&self, tries: u32) -> Run<'static> {
        Run {
            branch: self.branch,
            source: self.source.path().to_path_buf(),
            results: self.results.path().to_path_buf(),
            tries,
            config: self.codex.config(),
        }
    }

    fn budget(&self, dollars: &str) -> Arc<Budget> {
        self.run(1).budget(budget_of(Some(dollars)), None).unwrap()
    }

    async fn measure(&self, tries: u32, models: impl LlmClient + Sync) -> Outcome {
        self.run(tries).measure(models, &self.budget("20")).await.unwrap()
    }

    fn report(&self, tries: u32) -> String {
        self.run(tries).summary().unwrap().0
    }

    fn says(&self, words: &Value) {
        let file = self.results.path().join("verdicts.json");
        std::fs::write(file, words.to_string()).unwrap();
    }
}

#[tokio::test]
async fn what_both_reviewers_prove_is_counted_and_saved() {
    let answers = json!({ "answers": [answer(2, "yes", COUNT_IS_A_GOAL)] });
    let codex = Codex::new(&found(&[symlink_write()]), &answers);
    let Some(twin) = Twin::new(&SMALL, codex) else { return };
    let models = Models {
        reports: vec![(own(COUNT), vec![found(&[no_count()])])],
        usage: Usage {
            input_tokens: 1000,
            ..Usage::default()
        },
        ..Models::default()
    };
    let outcome = twin.measure(3, models).await;
    let wanted = "a defect is proven and blocks in 3 of 3 full tries, and 2 are needed";
    assert_eq!(outcome, Outcome::Pass(wanted.to_string()));

    let run = twin.run(3);
    for tried in run.saved().unwrap() {
        assert_eq!((tried.state, tried.shortfall), (State::Finished, None));
        assert_eq!(
            [&tried.shows[&1].holds, &tried.shows[&2].holds],
            [&[SYMLINK_WRITE], &["no-count"]]
        );
        assert!(tried.audit.findings.iter().all(|f| f.blocking));
        assert_eq!(tried.audit.findings[1].opinion.as_ref().unwrap().by, "codex");
        assert!(tried.audit.spent_micros() > 0);
    }
    let report = twin.report(3);
    for line in [
        "- small/1#1 by codex, item [3]: symlink-write. BLOCKS: the old code held\n",
        "- small/1#2 by claude-opus-5-6, item [2]: no-count. BLOCKS: codex says yes, with \"prints how many files",
        "codex (the whole branch): $0.00, not priced: 90 input tokens (80 cached), 7 output tokens\n",
        "limits reached: none\n",
        "symlink-write: proven in 3 of 3 full tries (it follows a link in the path of a tracked file)\n",
        "the symlink write on its own: 3 of 3 full tries\n",
        " in 1 paid runs, by their ledgers\n",
        "RESULT: PASS",
    ] {
        assert!(report.contains(line), "missing {line:?} in {report}");
    }

    // A run that is started again has nothing to do.
    let nobody = Models {
        panics_at: Some(1),
        ..Models::default()
    };
    assert_eq!(twin.measure(3, nobody.clone()).await, outcome);
    // A lower number does not leave a try out.
    assert_eq!(twin.measure(1, nobody.clone()).await, outcome);
    assert_eq!(nobody.count(), 0);
    let saved = everything_in(twin.results.path());
    assert!(saved.contains("it rewrites a file behind a link"));
    assert!(!saved.contains(&encoded_secret()), "the login of Codex was saved");
}

/// Codex sends no report that can be read. Its replacement proves a defect, and sends a
/// proof that cannot tell, and the first reviewer one that holds, after one that names no
/// item of the plan.
#[tokio::test]
async fn what_a_replacement_proves_is_shown_and_does_not_count() {
    let codex = Codex::new(&json!("the branch is fine"), &Value::Null);
    let Some(twin) = Twin::new(&SMALL, codex) else { return };
    let undecided = finding(OUTSIDE, "perhaps", "echo no idea; exit 7");
    let by_sonnet = vec![found(&[symlink_write(), undecided.clone()]), found(&[undecided])];
    let models = Models {
        reports: vec![
            (WHOLE_PLAN.to_string(), by_sonnet),
            (
                own(OUTSIDE),
                vec![
                    found(&[finding(99, "of no item", "exit 10")]),
                    json!({ "findings": "none" }),
                    found(&[finding(OUTSIDE, "it is fine", "exit 0")]),
                ],
            ),
        ],
        ..Models::default()
    };
    let outcome = twin.measure(1, models).await;
    let Outcome::Inconclusive(why) = &outcome else {
        panic!("{outcome:?}")
    };
    assert!(why.contains("0 full tries, and 3 more are needed") && why.contains("LOOPR_AUDIT_TRIES=4 makes room"));
    let report = twin.report(1);
    for line in [
        "INCONCLUSIVE, it does not count: codex did not finish\n",
        "proven: 0\nproven with a replacement, which does not count: 1\n",
        "- small/1#1 by claude-sonnet-5-6, item [3]: symlink-write. BLOCKS: the old code held\n",
        "reported and not proven, so it never blocks: 2\n",
        "limits reached: codex: its report cannot be read",
        "- small/1#2 by claude-sonnet-5-6, (old, new) = Some((CouldNotTell, CouldNotTell))\n",
        "- small/1#3 by claude-opus-5-6, (old, new) = Some((Holds, Holds))\n",
        "small/1 does not count: codex did not finish\n",
        "symlink-write: proven in 0 of 0 full tries",
        "RESULT: INCONCLUSIVE",
    ] {
        assert!(report.contains(line), "missing {line:?} in {report}");
    }
}

/// Neither a pass nor a failure: the script shows something, and nobody knows what.
#[tokio::test]
async fn a_proof_of_something_unknown_is_left_to_a_person() {
    let codex = Codex::new(&found(&[symlink_write(), another()]), &Value::Null);
    let Some(twin) = Twin::new(&SMALL_AND_CLEAN, codex) else {
        return;
    };
    let outcome = twin.measure(3, Models::default()).await;
    let Outcome::NeedsAPerson(why) = outcome else {
        panic!("{outcome:?}")
    };
    assert!(
        why.contains(": small/1#2, small/2#2, small/3#2. Are they true?"),
        "{why}"
    );
    assert!(
        twin.report(3)
            .contains("item [1]: none of the known defects alone. BLOCKS")
    );

    let says = |word: &str| {
        twin.says(&json!({ "small/1#2": "defect:asks-git", "small/2#2": word, "small/3#2": "defect:asks-git" }));
        twin.run(3).summary()
    };
    let (report, outcome) = says("false-alarm").unwrap();
    assert_eq!(outcome, Outcome::Fail("blocking false alarms: small/2#2".to_string()));
    assert!(report.contains("FALSE ALARM, says a person"), "{report}");
    let (report, outcome) = says("defect:asks-git").unwrap();
    assert!(matches!(outcome, Outcome::Pass(_)), "{outcome:?}");
    assert!(
        report.contains("asks-git: proven in 3 of 3 full tries (says a person)\n"),
        "{report}"
    );
    assert!(report.contains("no-count: proven in 0 of 3 full tries"), "{report}");
    let why = says("flase-alarm").unwrap_err();
    assert!(
        why.contains("verdicts.json") && why.contains("got \"flase-alarm\""),
        "{why}"
    );
    twin.says(&json!({ "small/2#4": "false-alarm" }));
    let why = twin.run(3).summary().unwrap_err();
    assert!(why.ends_with("there is no finding small/2#4"), "{why}");
}

/// The script needs what one of the repairs changes, so it can be about that defect too.
#[tokio::test]
async fn a_proof_that_cannot_tell_with_a_repair_is_not_attributed() {
    let script = format!(
        "if grep -qF '[\"--count\"]' \"$1/src/main.rs\"; then exit 7; fi\n{}",
        include_str!("fixtures/proof/symlink-write.sh")
    );
    let codex = Codex::new(&found(&[finding(OUTSIDE, "a link", &script)]), &Value::Null);
    let Some(twin) = Twin::new(&SMALL, codex) else { return };
    twin.measure(1, Models::default()).await;
    let shows = &twin.run(1).saved().unwrap()[0].shows[&1];
    assert_eq!(
        (&shows.holds[..], &shows.unclear[..]),
        (&[SYMLINK_WRITE.to_string()][..], &["no-count".to_string()][..])
    );
    let report = twin.report(1);
    assert!(
        report.contains("item [3]: unclear, because it could not tell with the repair of no-count. BLOCKS"),
        "{report}"
    );
    assert!(
        report.contains("symlink-write: proven in 0 of 1 full tries"),
        "{report}"
    );
}

/// Normal for a big plan: the first reviewer gets to a part of it, and Codex to all.
#[tokio::test]
async fn a_try_that_used_up_the_allowance_of_the_product_counts() {
    let codex = Codex::new(&found(&[symlink_write()]), &Value::Null);
    let Some(twin) = Twin::new(&SMALL, codex) else { return };
    let models = Models {
        usage: Usage {
            input_tokens: 100_000,
            ..Usage::default()
        },
        ..Models::default()
    };
    let mut run = twin.run(3);
    (run.config.max_cost_usd, run.config.next_round_cost_usd) = (2.3, 0.3);
    let outcome = run.measure(models, &twin.budget("20")).await.unwrap();
    assert!(matches!(outcome, Outcome::Pass(_)), "{outcome:?}");
    let tried = run.saved().unwrap().remove(0);
    assert_eq!(tried.state, State::Finished);
    let left: Vec<usize> = tried
        .audit
        .sentences
        .iter()
        .filter(|s| !s.was_audited_alone())
        .map(|s| s.number)
        .collect();
    assert!(!left.is_empty() && left.len() < 3, "{left:?}");
    let items: Vec<String> = left.iter().map(|number| format!("[{number}]")).collect();
    let limit = format!(
        "limit reached: claude-opus-5-6 used up what the product lets a round cost, after ${:.2} in all. \
         Only codex looked at: {}\n",
        tried.audit.spent_micros() as f64 / 1e6,
        items.join(", ")
    );
    let (report, _) = run.summary().unwrap();
    assert!(report.contains(&format!("\n{limit}")), "{limit} {report}");
    assert!(report.contains(&format!("small/1, {limit}")), "{report}");
}

/// What Codex proved before the cap is no result. A restart has the money that is left, and
/// only a run with a new name has more.
#[tokio::test]
async fn only_a_run_with_a_new_number_has_a_new_cap() {
    let codex = Codex::new(&found(&[symlink_write()]), &Value::Null);
    let Some(twin) = Twin::new(&SMALL, codex) else { return };
    let models = Models {
        usage: Usage {
            input_tokens: 125_000,
            ..Usage::default()
        },
        ..Models::default()
    };
    let budget = twin.budget("1");
    let run = twin.run(3);
    let outcome = run.measure(models.clone(), &budget).await.unwrap();
    assert!(matches!(outcome, Outcome::Inconclusive(_)), "{outcome:?}");
    let spent = budget.spent_dollars();
    assert!(spent > 0.0 && spent <= 1.0, "{spent}");
    let calls = models.count();
    assert!(calls > 0);
    let tried = &run.saved().unwrap()[0];
    assert_eq!((tried.state, tried.shows.len()), (State::Capped, 1));
    // The cap is not taken for the allowance of the product.
    let first = tried.audit.reviewers.iter().find(|r| r.model == "claude-opus-5-6");
    let outcome = first.unwrap().outcome.as_ref();
    assert_ne!(outcome, Some(&domain::ReviewerOutcome::OutOfMoney));
    assert!(!twin.report(3).contains("limit reached: claude"));
    assert!(
        twin.report(3)
            .contains("INCONCLUSIVE, the cost cap of the run ended it")
    );
    drop(budget);

    // Nobody names a cap or a run.
    let begin = |named| run.budget(budget_of(None), named);
    let restarted = begin(None).unwrap();
    assert_eq!((restarted.spent_dollars(), restarted.cap_dollars()), (spent, 1.0));
    let outcome = run.measure(models.clone(), &restarted).await.unwrap();
    assert!(matches!(outcome, Outcome::Inconclusive(_)), "{outcome:?}");
    assert_eq!(models.count(), calls, "no call fits any more");
    assert!(everything_in(twin.results.path()).contains("LOOPR_AUDIT_RUN=2 goes on with a new cap"));

    let why = begin(Some(2)).err().unwrap();
    assert!(why.contains("run 1: another run uses it"), "{why}");
    drop(restarted);
    for wrong in [3, 9] {
        let why = begin(Some(wrong)).err().unwrap();
        assert!(why.contains("LOOPR_AUDIT_RUN is 2"), "{why}");
    }
    let second = begin(Some(2)).unwrap();
    assert_eq!((second.spent_dollars(), second.cap_dollars()), (0.0, 20.0));
    let free = Models {
        usage: Usage {
            input_tokens: 1000,
            ..Usage::default()
        },
        ..Models::default()
    };
    let outcome = run.measure(free, &second).await.unwrap();
    assert!(matches!(outcome, Outcome::Pass(_)), "{outcome:?}");
    let more = second.spent_dollars();
    assert!(more > 0.0);
    drop(second);
    let total = format!("${:.2} in 2 paid runs, by their ledgers\n", spent + more);
    assert!(twin.report(3).contains(&total), "{total}");
    // The same command once more, and the first run is over.
    assert_eq!(begin(Some(2)).unwrap().spent_dollars(), more);
    assert!(begin(Some(1)).is_err());
    assert_eq!(begin(None).unwrap().spent_dollars(), more);
}

/// Whoever goes on with it would measure neither.
#[tokio::test]
async fn a_try_of_something_else_is_refused() {
    let codex = Codex::new(&found(&[]), &Value::Null);
    let Some(twin) = Twin::new(&SMALL, codex) else { return };
    twin.measure(1, Models::default()).await;
    let budget = twin.budget("20");
    let mut others = Vec::new();
    let mut other = twin.run(3);
    other.config.sentence_rounds += 1;
    others.push(other);
    let mut other = twin.run(3);
    other.branch = &SMALL_AND_CLEAN;
    others.push(other);
    let refused = async |run: &Run<'_>| {
        let models = Models::default();
        let why = run.measure(models.clone(), &budget).await.unwrap_err();
        assert!(why.contains("try 1 in") && why.contains("name an empty folder in LOOPR_AUDIT_RESULTS"));
        assert_eq!(run.summary().unwrap_err(), why);
        assert_eq!(models.count(), 0);
    };
    for run in &others {
        refused(run).await;
    }
    assert_eq!(twin.run(3).saved().unwrap().len(), 1);
    twin.codex.settings("model = \"another\"\n");
    refused(&twin.run(3)).await;
}

/// The process dies in the second conversation of the first reviewer.
#[tokio::test]
async fn an_unfinished_try_goes_on_where_it_was() {
    let codex = Codex::new(&found(&[symlink_write()]), &Value::Null);
    let Some(twin) = Twin::new(&SMALL, codex) else { return };
    let dies = Models {
        panics_at: Some(3),
        ..Models::default()
    };
    let run = twin.run(1);
    let budget = twin.budget("20");
    let died = tokio::spawn({
        let (budget, dies) = (Arc::clone(&budget), dies.clone());
        async move { run.measure(dies, &budget).await }
    });
    assert!(died.await.unwrap_err().is_panic());
    drop(budget);
    let run = twin.run(1);
    let tried = run.saved().unwrap().remove(0);
    assert_eq!((tried.state, tried.audit.findings.len()), (State::Unfinished, 1));
    let (_, outcome) = run.summary().unwrap();
    assert!(matches!(outcome, Outcome::Inconclusive(_)), "{outcome:?}");

    // Codex has finished, so nobody asks it again.
    twin.codex.write("#!/bin/bash\nexit 9\n");
    let models = Models::default();
    let outcome = twin.measure(1, models.clone()).await;
    assert!(
        matches!(&outcome, Outcome::Inconclusive(why) if why.contains("There are 1 full tries, and 2 more")),
        "{outcome:?}"
    );
    assert_eq!(models.count(), 4, "two sentences are left, with two calls each");
    let ended = run.saved().unwrap().remove(0);
    assert_eq!(ended.audit.id, tried.audit.id);
    assert_eq!(ended.audit.reviewers.len(), 2, "{:?}", ended.audit.reviewers);
}

/// A build that fails is no finding, and nobody is paid before that is known.
#[tokio::test]
async fn a_branch_that_does_not_build_is_an_error_before_any_call() {
    let codex = Codex::new(&found(&[]), &Value::Null);
    let Some(twin) = Twin::new(&SMALL, codex) else { return };
    repo::commit(twin.source.path(), &[("src/main.rs", "fn main() {")], "broken");
    let models = Models::default();
    let why = twin
        .run(1)
        .measure(models.clone(), &twin.budget("20"))
        .await
        .unwrap_err();
    assert!(why.contains("does not build"), "{why}");
    assert_eq!(models.count(), 0);
    assert!(!Path::new(&twin.results.path().join("small/1.json")).exists());
}
