//! Does a live model give every item of a plan to the right Work? Three
//! decompositions each of `fixtures/whitespace-goal.md`, the plan of the fourth
//! `whitespace` run, and of `fixtures/eratosthenes-goal.md`, a plan that no rule
//! of the decomposer was written for. Both are scored against `judge/owners.rs`.
//!
//! The live tests call a paid API (three decompositions each, up to nine calls)
//! and are ignored by default:
//!
//! ```text
//! cargo test -p decomposer --test live_plan_items -- --ignored --nocapture
//! ```
//!
//! It ends in PASS, or fails with FAIL or ERROR and what caused it. The offline
//! tests run the same steps with `ScriptedLlm`.

#![allow(clippy::unwrap_used)]

use std::collections::BTreeSet;
use std::path::Path;
use std::process::Command as StdCommand;
use std::sync::{Arc, Mutex};

use serde_json::{Value, json};
use tempfile::TempDir;

use decomposer::{DecomposerConfig, DecomposerError, Decomposition, PlanItem, decompose, plan_items};
use domain::Plan;
use llm::{
    AnthropicClient, FatalReason, LlmClient, LlmConfig, LlmError, Message, ScriptedLlm, ToolCall, ToolSchema, Usage,
};
use telemetry::digest::cost::cost_micros;
use tools::env::scrubbed;

use owners::{Assignment, ERATOSTHENES, Key, Run, WHITESPACE, expected, score, verdict};

#[path = "../judge/owners.rs"]
mod owners;

/// The model that decomposed the plan in the fourth run.
const DECOMPOSER_MODEL: &str = "claude-sonnet-4-6";
const PLAN: &str = include_str!("fixtures/whitespace-goal.md");

/// A plan, the target that it is for, and who should own its items.
struct Case {
    plan: &'static str,
    workspace: &'static [&'static str],
    key: Key,
}

const WHITESPACE_CASE: Case = Case {
    plan: PLAN,
    workspace: WORKSPACE,
    key: WHITESPACE,
};
const ERATOSTHENES_CASE: Case = Case {
    plan: include_str!("fixtures/eratosthenes-goal.md"),
    workspace: ERATOSTHENES_WORKSPACE,
    key: ERATOSTHENES,
};

/// The files of the target at the start of that run. The model sees their names.
const WORKSPACE: &[&str] = &[
    ".github/CODEOWNERS",
    ".github/workflows/ci.yml",
    ".github/workflows/mutants.yml",
    ".github/workflows/release.yml",
    ".github/workflows/sast.yml",
    ".gitignore",
    ".otto.yml",
    "Cargo.lock",
    "Cargo.toml",
    "Dockerfile",
    "LICENSE",
    "README.md",
    "build.rs",
    "deny.toml",
    "docs/architecture.md",
    "docs/design/2026-06-17-publish-container-image-implementation-notes.md",
    "docs/design/2026-06-17-publish-container-image.md",
    "docs/publish-container-image.md",
    "rust-toolchain.toml",
    "rustfmt.toml",
    "src/cli.rs",
    "src/config.rs",
    "src/engine.rs",
    "src/lib.rs",
    "src/main.rs",
    "src/ports/fs.rs",
    "src/ports/mod.rs",
    "src/processor.rs",
    "src/walker.rs",
    "tests/check.rs",
    "tests/version.rs",
    "whitespace.yml",
];

/// The files of `eratosthenes` before the first commit of its plan.
const ERATOSTHENES_WORKSPACE: &[&str] = &[
    ".github/workflows/ci.yml",
    ".github/workflows/release.yml",
    ".gitignore",
    ".otto.yml",
    "Cargo.lock",
    "Cargo.toml",
    "LICENSE",
    "README.md",
    "build.rs",
    "clippy.toml",
    "docs/design/2026-03-29-gmail-api-migration.md",
    "docs/design/2026-03-29-multi-account-support.md",
    "docs/design/2026-03-29-subcommand-restructure.md",
    "docs/design/2026-03-29-unread-gating-and-sanitization.md",
    "docs/design/2026-06-06-slack-digest-implementation-notes.md",
    "docs/design/2026-06-06-slack-digest.md",
    "docs/design/2026-07-06-llm-triage-implementation-notes.md",
    "docs/design/2026-07-06-llm-triage-shakedown.md",
    "docs/design/2026-07-06-llm-triage.md",
    "docs/design/2026-09-03-message-filter-act-once-implementation-notes.md",
    "docs/design/2026-09-03-message-filter-act-once.md",
    "docs/design/2026-09-07-handoff.md",
    "docs/eval/llm-triage-eval.md",
    "docs/gemini-architecture.md",
    "docs/linger.md",
    "docs/shakedown-v0.7.4.md",
    "docs/syslog-flooding.md",
    "eratosthenes.example.yml",
    "rustfmt.toml",
    "src/cfg/account.rs",
    "src/cfg/config.rs",
    "src/cfg/filter.rs",
    "src/cfg/label.rs",
    "src/cfg/mod.rs",
    "src/cfg/state.rs",
    "src/cfg/triage.rs",
    "src/cli.rs",
    "src/digest/blocks.rs",
    "src/digest/bullets.rs",
    "src/digest/mod.rs",
    "src/digest/tests.rs",
    "src/engine.rs",
    "src/gmail/auth.rs",
    "src/gmail/client.rs",
    "src/gmail/label.rs",
    "src/gmail/message.rs",
    "src/gmail/mod.rs",
    "src/gmail/query.rs",
    "src/gmail/rate.rs",
    "src/lib.rs",
    "src/logging.rs",
    "src/main.rs",
    "src/service.rs",
    "src/slack/mod.rs",
    "src/slack/tests.rs",
    "src/triage/body.rs",
    "src/triage/classify.rs",
    "src/triage/claude.rs",
    "src/triage/draft.rs",
    "src/triage/mod.rs",
    "src/triage/tests.rs",
    "src/triage/thread.rs",
    "tests/no_send_guard.rs",
    "tests/smoke.rs",
    "tests/triage_config.rs",
];

// ---------------------------------------------------------------------------
// One decomposition
// ---------------------------------------------------------------------------

struct Call {
    system: String,
    user: String,
    reply: Result<Value, String>,
    /// Also for a reply that was billed and could not be used.
    usage: Option<Usage>,
}

impl Call {
    fn cost_micros(&self) -> u64 {
        self.usage.as_ref().map_or(0, |u| {
            cost_micros(
                DECOMPOSER_MODEL,
                u.input_tokens,
                u.output_tokens,
                u.cache_creation_input_tokens,
                u.cache_read_input_tokens,
            )
        })
    }
}

struct Recording<L> {
    inner: L,
    calls: Mutex<Vec<Call>>,
}

impl<L: LlmClient + Send + Sync> LlmClient for Recording<L> {
    async fn complete_with_tool(
        &self,
        system: &str,
        user: &str,
        tool: ToolSchema,
        model: Option<&str>,
    ) -> Result<(ToolCall, Usage), LlmError> {
        let result = self.inner.complete_with_tool(system, user, tool, model).await;
        self.calls.lock().unwrap().push(Call {
            system: system.to_string(),
            user: user.to_string(),
            reply: result
                .as_ref()
                .map(|(call, _)| call.input.clone())
                .map_err(ToString::to_string),
            usage: match &result {
                Ok((_, usage)) => Some(usage.clone()),
                Err(error) => error.billed_usage().cloned(),
            },
        });
        result
    }

    async fn complete_free(
        &self,
        system: &str,
        messages: &[Message],
        model: Option<&str>,
    ) -> Result<(String, Usage), LlmError> {
        self.inner.complete_free(system, messages, model).await
    }
}

struct Decomposed {
    key: &'static Key,
    items: Vec<PlanItem>,
    calls: Vec<Call>,
    result: Result<Decomposition, DecomposerError>,
}

impl Decomposed {
    fn judge(&self) -> Run {
        match &self.result {
            Ok(decomposition) => Run::Decomposed(score(&self.items, &Assignment::of(decomposition), self.key)),
            // A reply that was billed is the model's, however unusable it is.
            Err(DecomposerError::LlmFailed(error)) if error.billed_usage().is_none() => {
                Run::ApiError(error.to_string())
            }
            Err(error) => Run::Rejected(error.to_string()),
        }
    }

    /// What was wrong with the first try. `None` when it passed.
    fn first_try_error(&self) -> Option<String> {
        let first = self.calls.first()?;
        if let Err(error) = &first.reply {
            return Some(error.clone());
        }
        let Some(retry) = self.calls.get(1) else {
            return self.result.as_ref().err().map(ToString::to_string);
        };
        // Only the prompt of the retry holds the reason.
        let (_, reason) = retry.user.rsplit_once("It was rejected:").unwrap();
        let reason = reason
            .rsplit_once("Keep what is right")
            .map_or(reason, |(reason, _)| reason);
        Some(reason.trim().to_string())
    }

    /// Everything a person needs to check the judge by hand.
    fn report(&self) -> String {
        let mut out = String::new();
        let mut line = |text: String| {
            out.push_str(&text);
            out.push('\n');
        };
        for (index, call) in self.calls.iter().enumerate() {
            let usage = call.usage.clone().unwrap_or_default();
            line(format!(
                "--- call {} (model {}): {} input, {} cache write, {} cache read, {} output tokens, ${:.4}",
                index + 1,
                usage.model.as_deref().unwrap_or("unknown"),
                usage.input_tokens,
                usage.cache_creation_input_tokens,
                usage.cache_read_input_tokens,
                usage.output_tokens,
                call.cost_micros() as f64 / 1e6
            ));
            match &call.reply {
                Ok(input) => line(format!("{input:#}")),
                Err(error) => line(format!("failed: {error}")),
            }
        }
        match self.first_try_error() {
            None => line("--- first try: passed".to_string()),
            Some(error) => line(format!("--- first try: did not pass: {error}")),
        }

        let decomposition = match &self.result {
            Ok(decomposition) => decomposition,
            Err(error) => {
                line(format!("--- no Works: {error}"));
                return out;
            }
        };
        let assignment = Assignment::of(decomposition);
        let score = score(&self.items, &assignment, self.key);
        line("--- Works".to_string());
        for work in &assignment.works {
            line(format!("{}", json!(work.title)));
            line(format!("  files:        {}", work.files.join(", ")));
            line(format!("  requirements: {}", ranges(&work.requirements)));
            line(format!("  criteria:     {}", ranges(&work.criteria)));
        }
        let mut list = |name: &str, entries: &[String]| {
            line(format!("--- {name}: {}", entries.len()));
            for entry in entries {
                line(format!("  {entry}"));
            }
        };
        list("lines that have to be at one Work and are not", &score.misplaced);
        let item = |number: usize| {
            let item = &self.items[number - 1];
            let text = item.text.split_whitespace().collect::<Vec<_>>().join(" ");
            format!("[{number}] line {}: {text}", item.lines.start())
        };
        let called_background: Vec<String> = score
            .called_background
            .iter()
            .map(|n| format!("{}\n    reason: {}", item(*n), assignment.background[n]))
            .collect();
        list("requirements called background", &called_background);
        list("missing owners", &score.missing_owners);
        list("owners too many", &score.too_many_owners);
        let everywhere = if score.all_to_every_work { "yes" } else { "no" };
        list(&format!("every item to every Work ({everywhere})"), &[]);
        let background: Vec<String> = assignment
            .background
            .iter()
            .map(|(n, reason)| {
                let expected = expected(&self.items[n - 1], self.key).unwrap();
                format!("{}\n    reason: {reason}\n    expected: {expected:?}", item(*n))
            })
            .collect();
        list("background, all of it", &background);
        out
    }
}

/// `1, 3-5`, the notation of the reply.
fn ranges(numbers: &BTreeSet<usize>) -> String {
    let mut ranges: Vec<(usize, usize)> = Vec::new();
    for &number in numbers {
        match ranges.last_mut() {
            Some((_, last)) if *last + 1 == number => *last = number,
            _ => ranges.push((number, number)),
        }
    }
    let ranges = ranges.iter().map(|(first, last)| match first == last {
        true => first.to_string(),
        false => format!("{first}-{last}"),
    });
    ranges.collect::<Vec<_>>().join(", ")
}

fn git(repo: &Path, args: &[&str]) {
    let out = scrubbed(StdCommand::new("git"))
        .arg("-C")
        .arg(repo)
        .args(args)
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "git {args:?} failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );
}

async fn decompose_the_plan<L: LlmClient + Send + Sync>(client: L) -> Decomposed {
    decompose_case(client, &WHITESPACE_CASE).await
}

async fn decompose_case<L: LlmClient + Send + Sync>(client: L, case: &'static Case) -> Decomposed {
    let dir = TempDir::new().unwrap();
    for file in case.workspace {
        let path = dir.path().join(file);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, "").unwrap();
    }
    git(dir.path(), &["init", "-q", "-b", "main"]);
    git(dir.path(), &["add", "-f", "-A"]);

    let llm = Recording {
        inner: client,
        calls: Mutex::new(Vec::new()),
    };
    let plan = Plan::new(case.plan.to_string());
    let result = decompose(&plan, dir.path(), &llm, &DecomposerConfig::default()).await;
    Decomposed {
        key: &case.key,
        items: plan_items(case.plan),
        calls: llm.calls.into_inner().unwrap(),
        result,
    }
}

// ---------------------------------------------------------------------------
// Live test
// ---------------------------------------------------------------------------

#[tokio::test]
#[ignore = "requires ANTHROPIC_API_KEY and pays for three decompositions; opt-in only"]
async fn a_live_model_gives_every_item_to_the_right_work() {
    three_live_runs(&WHITESPACE_CASE).await;
}

#[tokio::test]
#[ignore = "requires ANTHROPIC_API_KEY and pays for three decompositions; opt-in only"]
async fn a_live_model_gives_every_item_of_a_second_plan_to_the_right_work() {
    three_live_runs(&ERATOSTHENES_CASE).await;
}

/// The runs go at the same time. All are printed before anything is asserted.
async fn three_live_runs(case: &'static Case) {
    let api_key = std::env::var("ANTHROPIC_API_KEY").expect("ANTHROPIC_API_KEY must be set for this test");
    let config = LlmConfig {
        model: DECOMPOSER_MODEL.to_string(),
        ..LlmConfig::default()
    };
    let client = Arc::new(AnthropicClient::new(config, api_key).expect("client"));

    let mut runs = Vec::new();
    let mut summary = Vec::new();
    let mut cost = 0;
    let run = || decompose_case(Arc::clone(&client), case);
    let (first, second, third) = tokio::join!(run(), run(), run());
    for (index, decomposed) in [first, second, third].into_iter().enumerate() {
        let number = index + 1;
        println!("\n=== run {number}");
        print!("{}", decomposed.report());
        let run = decomposed.judge();
        cost += decomposed.calls.iter().map(Call::cost_micros).sum::<u64>();
        summary.push(format!(
            "run {number}: first try {}, {}",
            match decomposed.first_try_error() {
                None => "passed",
                Some(_) => "did not pass",
            },
            match &run {
                Run::Decomposed(score) => format!(
                    "{} requirements called background, {} missing owners, {} owners too many, {} failures",
                    score.called_background.len(),
                    score.missing_owners.len(),
                    score.too_many_owners.len(),
                    score.failures().len()
                ),
                Run::Rejected(_) => "no usable reply".to_string(),
                Run::ApiError(_) => "no reply".to_string(),
            }
        ));
        runs.push(run);
    }

    println!("\n=== summary, ${:.4}\n{}", cost as f64 / 1e6, summary.join("\n"));
    match verdict(&runs) {
        Ok(pass) => println!("RESULT: {pass}"),
        Err(result) => panic!("RESULT: {result}"),
    }
}

// ---------------------------------------------------------------------------
// Offline tests
// ---------------------------------------------------------------------------

/// The reply that the list asks for, by item number. The list expects two
/// decisions (items 84 and 86, Phase 3 and the release) in the background,
/// where loopr no longer accepts them.
fn expected_reply() -> Value {
    json!({
        "children": [
            {
                "title": "Walker",
                "content": "Swap the walker.",
                "files": ["Cargo.toml", "Cargo.lock", "src/cli.rs", "src/config.rs", "src/walker.rs", "src/lib.rs"],
                "acceptance_criteria": [],
                "plan_requirements": [
                    {"items": ["2"], "part": "all of it"},
                    {"items": ["13-34", "36-40", "42-56", "77-84", "86", "111"]},
                    {"items": ["112"], "part": "the unit tests of the walker"}
                ],
                "plan_criteria": ["57", "58", "73"]
            },
            {
                "title": "End to end",
                "content": "Test the binary.",
                "files": ["tests/gitignore.rs", ".otto.yml", ".github/workflows/ci.yml", "docs/architecture.md"],
                "dependencies": ["Walker"],
                "acceptance_criteria": [],
                "plan_requirements": [
                    {"items": ["2"], "part": "all of it"},
                    {"items": ["112"], "part": "the exit codes end to end"},
                    {"items": ["60-70", "85"]}
                ],
                "plan_criteria": ["71", "72", "75"]
            }
        ],
        "background": [
            {"items": ["1", "3-12"], "reason": "history"},
            {"items": ["107-109"], "reason": "done elsewhere"},
            {"items": ["35", "41", "59", "74", "76", "103-106", "110", "113", "114"], "reason": "a note"},
            {"items": ["87-102"], "reason": "not chosen"}
        ]
    })
}

/// `expected_reply` with the values at some JSON pointers replaced.
fn changed(changes: &[(&str, Value)]) -> Value {
    let mut reply = expected_reply();
    for (pointer, value) in changes {
        *reply.pointer_mut(pointer).unwrap() = value.clone();
    }
    reply
}

const WALKER_ITEMS: &str = "/children/0/plan_requirements/1/items";
/// Item 42 is a task of phase 1. With it, the end-to-end Work builds a part of
/// that phase, and loopr lets it have line 138 alone.
const WITHOUT_42: [&str; 6] = ["13-34", "36-40", "43-56", "77-84", "86", "111"];
const WALKER_CRITERIA: &str = "/children/0/plan_criteria";
const END_TO_END_ITEMS: &str = "/children/1/plan_requirements/2/items";
const NOTES: &str = "/background/2/items";

const DECISIONS_AT_A_WORK: [&str; 2] = [
    r#"[84] line 172: also at "Walker""#,
    r#"[86] line 174: also at "Walker""#,
];

fn scripted(replies: &[Value]) -> ScriptedLlm {
    let llm = ScriptedLlm::new();
    llm.set_usage(Usage {
        input_tokens: 10_000,
        output_tokens: 2_000,
        ..Usage::default()
    });
    for input in replies {
        llm.queue_tool(Ok(ToolCall {
            tool_name: "submit_decomposition".to_string(),
            input: input.clone(),
        }));
    }
    llm
}

async fn judged(reply: Value) -> owners::Score {
    let decomposed = decompose_the_plan(scripted(&[reply])).await;
    match decomposed.judge() {
        Run::Decomposed(score) => score,
        other => panic!("{other:?}"),
    }
}

#[test]
fn the_keys_judge_every_item_once() {
    for case in [&WHITESPACE_CASE, &ERATOSTHENES_CASE] {
        let items = plan_items(case.plan);
        let ranges = case.key.expected;
        for item in &items {
            let matching = ranges
                .iter()
                .filter(|(lines, _)| lines.contains(item.lines.start()))
                .count();
            assert_eq!(matching, 1, "{item:?}");
            assert!(expected(item, &case.key).is_some());
        }
        for (lines, _) in ranges {
            assert!(items.iter().any(|i| lines.contains(i.lines.start())), "{lines:?}");
        }
        for place in case.key.requirements.iter().chain(case.key.criteria) {
            assert!(items.iter().any(|i| *i.lines.start() == place.line), "{}", place.line);
            assert!(case.workspace.contains(&place.file), "{}", place.file);
        }
    }
}

/// The second key against a reply that follows the phases, and against one that
/// gives a line to the wrong Work.
#[tokio::test]
async fn the_second_plan_is_judged_by_its_own_key() {
    let work = |title: &str, files: Value, requirements: Value, criteria: Value| {
        json!({
            "title": title, "content": title, "files": files, "acceptance_criteria": [],
            "plan_requirements": [{"items": requirements}], "plan_criteria": criteria,
        })
    };
    let reply = |retry_items: Value, engine_items: Value| {
        json!({
            "children": [
                work("Retry", json!(["Cargo.toml", "src/gmail/rate.rs"]), retry_items, json!(["61", "62", "67", "68", "87"])),
                work(
                    "Engine",
                    json!(["src/engine.rs", "src/gmail/rate.rs", "src/cfg/config.rs", "eratosthenes.example.yml"]),
                    engine_items,
                    json!(["74-76", "80", "81", "85", "89"])
                ),
                work("Triage", json!(["src/triage/mod.rs"]), json!(["26", "83"]), json!(["84"])),
            ],
            "background": [{
                "items": ["1-15", "18", "58", "63", "69", "77", "82", "86", "88", "90-94", "105-118", "120", "124-134"],
                "reason": "history",
            }],
        })
    };
    let engine = json!([
        "19-24", "27", "30-54", "56", "57", "70-73", "78", "79", "95", "97-104", "121-123"
    ]);
    let right = reply(
        json!(["16", "17", "25", "28", "29", "55", "59", "60", "64-66", "96", "119"]),
        engine,
    );
    let decomposed = decompose_case(scripted(&[right]), &ERATOSTHENES_CASE).await;
    assert_eq!(decomposed.first_try_error(), None);
    let Run::Decomposed(score) = decomposed.judge() else {
        panic!("{}", decomposed.report());
    };
    assert_eq!(score.failures(), Vec::<String>::new());

    // Item 42 is line 87: a write that fails must not fall through to a later filter.
    let wrong = reply(
        json!([
            "16", "17", "25", "28", "29", "42", "55", "59", "60", "64-66", "96", "119"
        ]),
        json!([
            "19-24", "27", "30-41", "43-54", "56", "57", "70-73", "78", "79", "95", "97-104", "121-123"
        ]),
    );
    let decomposed = decompose_case(scripted(&[wrong]), &ERATOSTHENES_CASE).await;
    let Run::Decomposed(score) = decomposed.judge() else {
        panic!("{}", decomposed.report());
    };
    assert_eq!(score.failures(), ["line 87 is not a requirement of the engine Work"]);
}

#[tokio::test]
async fn the_expected_owners_pass() {
    let decomposed = decompose_the_plan(scripted(&[expected_reply()])).await;
    assert_eq!(decomposed.first_try_error(), None);
    let run = decomposed.judge();
    let Run::Decomposed(score) = &run else {
        panic!("{run:?}");
    };
    let decisions = DECISIONS_AT_A_WORK.map(str::to_string).to_vec();
    assert_eq!(
        *score,
        owners::Score {
            too_many_owners: decisions,
            ..Default::default()
        }
    );
    assert_eq!(verdict(&[run]), Ok("PASS in all 1 runs".to_string()));

    // `agents/tests/live_reviewer_plan_text.rs` gives the reviewer this line.
    let brief = decomposed.result.unwrap().works[0].brief.clone().unwrap();
    let line = "- [15] Never scan or rewrite a file that today's walk skips (subset)\n";
    assert!(brief.contains(line), "{brief}");
}

#[tokio::test]
async fn the_rules_are_the_goals_and_non_goals_and_every_number_is_kept() {
    let decomposed = decompose_the_plan(scripted(&[expected_reply()])).await;
    let works = decomposed.result.as_ref().unwrap().works.clone();
    let line = |number: &usize| *decomposed.items[number - 1].lines.start();
    let rules: Vec<(usize, &str)> = works
        .iter()
        .flat_map(|w| &w.rules)
        .map(|r| (line(&r.number), r.heading.as_str()))
        .collect();
    let goals = (36..=39).map(|line| (line, "Goals"));
    let expected: Vec<(usize, &str)> = goals.chain((43..=48).map(|line| (line, "Non-Goals"))).collect();
    assert_eq!(rules, expected);
    assert_eq!(
        works[0].rules[2].text,
        "Never scan or rewrite a file that today's walk skips (subset)"
    );

    for (work, owner) in works
        .iter()
        .zip(&Assignment::of(decomposed.result.as_ref().unwrap()).works)
    {
        assert_eq!(
            work.plan_requirements,
            owner.requirements.iter().copied().collect::<Vec<_>>()
        );
        assert_eq!(work.plan_criteria, owner.criteria.iter().copied().collect::<Vec<_>>());
    }
    assert_eq!(works[1].plan_criteria, [71, 72, 75]);
}

#[tokio::test]
async fn the_model_sees_the_plan_and_the_files_of_the_run() {
    let decomposed = decompose_the_plan(scripted(&[expected_reply()])).await;
    let call = &decomposed.calls[0];
    assert!(
        call.system.contains(&format!("\n    {}\n", WORKSPACE.join("\n    "))),
        "{}",
        call.system
    );
    assert!(call.user.contains("[15] - Never scan or rewrite"), "{}", call.user);
}

#[tokio::test]
async fn a_misplaced_line_38_or_138_fails() {
    let without_15 = json!(["13-14", "16-34", "36-40", "42-56", "77-84", "86", "111"]);
    let subset = "line 38 is not a requirement of the walker Work";
    let otto_ci = "line 138 is not a criterion of the walker Work";
    let cases = [
        // Line 38 as a criterion, and at the wrong Work.
        (
            changed(&[
                (WALKER_ITEMS, without_15.clone()),
                (WALKER_CRITERIA, json!(["15", "57", "58", "73"])),
            ]),
            subset,
        ),
        (
            changed(&[
                (WALKER_ITEMS, without_15),
                (END_TO_END_ITEMS, json!(["15", "60-70", "85"])),
            ]),
            subset,
        ),
        // Line 138 as a requirement, and at the wrong Work.
        (
            changed(&[
                (
                    WALKER_ITEMS,
                    json!(["13-34", "36-40", "42-56", "58", "77-84", "86", "111"]),
                ),
                (WALKER_CRITERIA, json!(["57", "73"])),
            ]),
            otto_ci,
        ),
        (
            changed(&[
                (WALKER_CRITERIA, json!(["57", "73"])),
                ("/children/1/plan_criteria", json!(["58", "71", "72", "75"])),
                (WALKER_ITEMS, json!(WITHOUT_42)),
                (END_TO_END_ITEMS, json!(["42", "60-70", "85"])),
            ]),
            otto_ci,
        ),
    ];
    for (reply, expected) in cases {
        assert_eq!(judged(reply).await.failures(), [expected]);
    }
}

#[tokio::test]
async fn a_requirement_in_the_background_fails() {
    // Item 111 is line 220. loopr itself refuses a goal, non-goal or decision.
    let reply = changed(&[
        (WALKER_ITEMS, json!(["13-34", "36-40", "42-56", "77-84", "86"])),
        (
            NOTES,
            json!(["35", "41", "59", "74", "76", "103-106", "110-111", "113", "114"]),
        ),
    ]);
    let score = judged(reply).await;
    assert_eq!(score.called_background, [111]);
    assert_eq!(score.failures().len(), 1, "{score:?}");
}

#[tokio::test]
async fn every_item_at_every_work_fails() {
    let mut reply = expected_reply();
    for child in reply["children"].as_array_mut().unwrap() {
        child["plan_requirements"] = json!([{"items": ["1-57", "59-114"], "part": "all of it"}]);
        child["plan_criteria"] = json!(["58"]);
    }
    reply["background"] = json!([]);
    let score = judged(reply.clone()).await;
    assert!(score.all_to_every_work);
    assert_eq!(score.failures(), ["every Work got every item"]);

    // A background of one item does not mean that the rest was sorted.
    for child in reply["children"].as_array_mut().unwrap() {
        child["plan_requirements"] = json!([{"items": ["1-57", "59-113"], "part": "all of it"}]);
    }
    reply["background"] = json!([{"items": ["114"], "reason": "says nothing"}]);
    assert!(judged(reply).await.all_to_every_work);
}

#[tokio::test]
async fn an_owner_too_few_or_too_many_is_reported_and_does_not_fail() {
    // The scope (item 2) at the walker only, the walker's item 42 at both, and
    // an alternative (item 87) at a Work.
    let reply = changed(&[
        ("/children/1/plan_requirements/0/items", json!(["42"])),
        (
            WALKER_ITEMS,
            json!(["13-34", "36-40", "43-56", "77-84", "86", "87", "111"]),
        ),
        ("/children/0/plan_requirements/0/items", json!(["2", "42"])),
        ("/background/3/items", json!(["88-102"])),
    ]);
    let score = judged(reply).await;
    assert_eq!(score.missing_owners, [r#"[2] line 8: not at "End to end""#]);
    assert_eq!(
        score.too_many_owners,
        [
            r#"[42] line 121: also at "End to end""#,
            DECISIONS_AT_A_WORK[0],
            DECISIONS_AT_A_WORK[1],
            r#"[87] line 179: also at "Walker""#
        ]
    );
    assert_eq!(score.failures(), Vec::<String>::new());
}

#[tokio::test]
async fn a_first_try_that_was_rejected_is_reported() {
    let incomplete = changed(&[(
        WALKER_ITEMS,
        json!(["13-14", "16-34", "36-40", "42-56", "77-84", "86", "111"]),
    )]);
    let decomposed = decompose_the_plan(scripted(&[incomplete.clone(), expected_reply()])).await;
    let error = decomposed.first_try_error().unwrap();
    assert!(error.contains("15"), "{error}");
    assert!(!error.contains("Keep what is right"), "{error}");
    assert!(verdict(&[decomposed.judge()]).is_ok());

    let decomposed = decompose_the_plan(scripted(&[incomplete.clone(), incomplete.clone(), incomplete])).await;
    let result = verdict(&[decomposed.judge()]).unwrap_err();
    assert!(result.starts_with("FAIL\nrun 1: the Plan would stall"), "{result}");
}

#[tokio::test]
async fn an_api_error_is_no_result_and_a_failed_run_outweighs_it() {
    let refusing_api = ScriptedLlm::new();
    for _ in 0..3 {
        refusing_api.queue_tool(Err(LlmError::Fatal {
            reason: FatalReason::Auth("bad key".to_string()),
        }));
    }
    let error = decompose_the_plan(refusing_api).await.judge();
    let good = decompose_the_plan(scripted(&[expected_reply()])).await.judge();
    let bad = changed(&[
        (WALKER_CRITERIA, json!(["57", "73"])),
        (WALKER_ITEMS, json!(WITHOUT_42)),
        (END_TO_END_ITEMS, json!(["42", "58", "60-70", "85"])),
    ]);
    let bad = decompose_the_plan(scripted(&[bad])).await.judge();

    let runs = [good, error];
    let result = verdict(&runs).unwrap_err();
    assert!(result.starts_with("ERROR, not a result\nrun 2:"), "{result}");
    let [good, error] = runs;
    let result = verdict(&[good, error, bad]).unwrap_err();
    assert!(result.starts_with("FAIL\nrun 3:"), "{result}");
}

#[tokio::test]
async fn the_report_has_the_background_the_cost_and_the_reply() {
    let report = decompose_the_plan(scripted(&[expected_reply()])).await.report();
    for expected in [
        // $3 for a million tokens of input, $15 for output.
        "10000 input, 0 cache write, 0 cache read, 2000 output tokens, $0.0600",
        "\"title\": \"End to end\"",
        "--- first try: passed",
        "  requirements: 2, 13-34, 36-40, 42-56, 77-84, 86, 111-112\n  criteria:     57-58, 73",
        "--- requirements called background: 0",
        "--- background, all of it: 42",
        "[87] line 179: **Description:** one more glob in the dotfiles config\n    reason: not chosen",
    ] {
        assert!(report.contains(expected), "{expected:?} in {report}");
    }
}
