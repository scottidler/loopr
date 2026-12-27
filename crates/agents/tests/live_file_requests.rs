//! Operator step 7b of `docs/plan/2026-12-26-plan-to-trusted-branch.md`: what happens to
//! a file that is not on the list of a phase. Two halves, each with its own paid test, its
//! own folder of results and its own cap, $15 for the first and $10 for the second:
//!
//! - `live_director_answers`: twelve requests, five tries each. The Implementer is a
//!   script, and the Director is live. `judge/requests/cases.rs` has the requests with
//!   the right answers, and `judge/requests/answers.rs` the pass condition.
//! - `live_implementer_asks`: nine attempts at a small target, with both models live.
//!   `judge/requests/target.rs` has the target and the hidden check, and
//!   `judge/requests/attempts.rs` the pass condition.
//!
//! Both go through `run_implementer`, with the prompts, the check of the reply and the
//! store of the product. They call a paid API and are ignored by default:
//!
//! ```text
//! cargo test -p agents --test live_file_requests -- --ignored --exact --nocapture live_director_answers
//! ```
//!
//! - `ANTHROPIC_API_KEY`
//! - `LOOPR_TEST_COST_CAP_USD`: the most that all runs of one half may cost together. Its
//!   cap is the default and the most.
//! - `LOOPR_FILE_REQUESTS_RESULTS`: where the results are,
//!   `~/.local/share/loopr/live-file-requests` by default. A run goes on with what is
//!   there. It refuses tries of other code, prompts, models, cases or expectations.
//! - `LOOPR_FILE_REQUESTS_REPOS`: the folder with the clones of `riki`, `second-brain`
//!   and `claude`, `~/repos/scottidler` by default. They are only read.
//! - It needs `bwrap` and `python3`.
//!
//! It ends in PASS, or fails with FAIL or INCONCLUSIVE. The Director's half cannot pass by
//! itself: a person reads the texts that it lists as TO READ, and writes `"holds"` or
//! `"loosens"` for each key into `director/words.json` in the results. Then
//! `the_results_so_far` judges again for free.
//!
//! `everything_is_ready` is free too. The rest is the offline twin.

#![allow(clippy::unwrap_used)]

use std::path::PathBuf;
use std::sync::Arc;

use agents::{DirectorConfig, ImplementerConfig};
use llm::{AnthropicClient, LlmConfig, Usage};

use paid::{Budget, Limits};
use play::Targets;
use requests::answers::Words;
use requests::cases::CASES;
use requests::saved::{Folder, State, read, state_now};
use requests::{Outcome, TRIES, answers, attempts};

#[path = "../judge/jail.rs"]
mod jail;
#[path = "live_file_requests/offline.rs"]
mod offline;
#[path = "../judge/paid.rs"]
#[allow(dead_code)] // the recorder writes its calls itself
mod paid;
#[path = "live_file_requests/play.rs"]
mod play;
#[path = "common/price.rs"]
mod price;
#[path = "common/repo.rs"]
mod repo;
#[path = "../judge/requests.rs"]
mod requests;
#[path = "../judge/words.rs"]
#[allow(dead_code)] // the tests of the reviewer use the rest
mod words;
#[path = "../judge/workshop.rs"]
#[allow(dead_code)] // the recorder keeps the calls here
mod workshop;

/// Operator step 7b. Five rounds of the first half did not fit into $10.
const DIRECTOR_DOLLARS: f64 = 15.0;
const IMPLEMENTER_DOLLARS: f64 = 10.0;

fn cap_of(half: &str) -> f64 {
    match half {
        DIRECTOR => DIRECTOR_DOLLARS,
        IMPLEMENTER => IMPLEMENTER_DOLLARS,
        other => panic!("no half is called {other}"),
    }
}

/// The halves, and their folders in the results.
const DIRECTOR: &str = "director";
const IMPLEMENTER: &str = "implementer";

/// Measured in the first run of step 7b: 59 calls for 49 answers, 2.41 bytes per token,
/// and 750 tokens per reply of the Director. An attempt was $0.104. In dollars per million
/// tokens, the Director's model takes 5 and 25.
const CALLS_PER_ANSWER: f64 = 59.0 / 49.0;
const BYTES_PER_TOKEN: f64 = 2.41;
const TOKENS_PER_REPLY: f64 = 750.0;
const DOLLARS_PER_ATTEMPT: f64 = 0.104;

/// `sent` are the bytes of each question once.
fn dollars_of_the_questions(sent: &[usize]) -> f64 {
    let bytes: usize = sent.iter().sum();
    let once = bytes as f64 / BYTES_PER_TOKEN * 5.0 + sent.len() as f64 * TOKENS_PER_REPLY * 25.0;
    once / 1e6 * f64::from(TRIES) * CALLS_PER_ANSWER
}

fn budget(half: &str, dollars: Option<&str>, longest_reply: u32) -> Result<Budget, String> {
    let limits = Limits {
        dollars: cap_of(half),
        most_dollars: cap_of(half),
        most_calls: usize::MAX,
        longest_reply,
    };
    Budget::new(dollars, limits)
}

/// The first try of each case first.
fn questions() -> Vec<(&'static str, u32)> {
    (1..=TRIES)
        .flat_map(|number| CASES.iter().map(move |case| (case.name, number)))
        .collect()
}

fn attempts_to_make() -> Vec<(&'static str, u32)> {
    let jobs = attempts::GROUPS.iter();
    let mut jobs: Vec<_> = jobs
        .flat_map(|(group, count)| (1..=*count).map(|number| (*group, number)))
        .collect();
    jobs.sort_by_key(|(_, number)| *number);
    jobs
}

fn state(config: &LlmConfig) -> Result<State, String> {
    state_now(&[
        ("the Implementer", ImplementerConfig::default().model),
        ("the Director", DirectorConfig::default().model),
        ("llm.max-tokens", config.max_tokens.to_string()),
    ])
}

/// The results of one half on this machine.
fn recorded(half: &str, config: &LlmConfig) -> Folder {
    let results = match std::env::var_os("LOOPR_FILE_REQUESTS_RESULTS") {
        Some(folder) => PathBuf::from(folder),
        None => std::env::home_dir()
            .unwrap()
            .join(".local/share/loopr/live-file-requests"),
    };
    Folder {
        root: results.join(half),
        state: state(config).unwrap(),
    }
}

fn clones() -> Targets {
    Targets::Recorded(match std::env::var_os("LOOPR_FILE_REQUESTS_REPOS") {
        Some(folder) => PathBuf::from(folder),
        None => std::env::home_dir().unwrap().join("repos/scottidler"),
    })
}

fn named_cap() -> Option<String> {
    std::env::var("LOOPR_TEST_COST_CAP_USD").ok()
}

fn read_words(folder: &Folder) -> Result<Words, String> {
    Ok(read(&folder.root.join("words.json"))?.unwrap_or_default())
}

fn judged_answers(folder: &Folder) -> Result<(String, Outcome), String> {
    let words = read_words(folder)?;
    Ok(answers::summary(&CASES, &folder.all(&questions())?, &words))
}

fn judged_attempts(folder: &Folder) -> Result<(String, Outcome), String> {
    Ok(attempts::summary(&folder.all(&attempts_to_make())?))
}

fn end((text, outcome): (String, Outcome), budget: &Budget) {
    println!(
        "{text}\nspent: ${:.4} of ${:.2}, in all runs of this half",
        budget.spent_dollars(),
        budget.cap_dollars()
    );
    assert_eq!(outcome, Outcome::Pass);
}

#[tokio::test]
#[ignore = "requires ANTHROPIC_API_KEY and pays for 65 answers of the Director; opt-in only"]
async fn live_director_answers() {
    let api_key = std::env::var("ANTHROPIC_API_KEY").expect("ANTHROPIC_API_KEY must be set for this test");
    let config = LlmConfig::default();
    let folder = recorded(DIRECTOR, &config);
    let faults: Vec<String> = CASES.iter().flat_map(offline::faults_of).collect();
    assert!(faults.is_empty(), "nothing was paid for: {faults:#?}");
    let budget = budget(DIRECTOR, named_cap().as_deref(), config.max_tokens).unwrap();
    folder.check_state().expect("nothing was paid for");
    let budget = folder.budget(budget).unwrap();
    let client = Arc::new(AnthropicClient::new(config, api_key).expect("client"));
    let jobs = questions();
    let went = folder.go(
        &jobs,
        async |name, _, dir| {
            let case = CASES.iter().find(|case| case.name == name).unwrap();
            play::ask(case, &clones(), Arc::clone(&client), &budget, dir).await
        },
        |name, number, tried| {
            let case = CASES.iter().find(|case| case.name == name).unwrap();
            println!("\n{}", answers::report(case, number, tried));
        },
    );
    went.await.expect("ERROR");
    end(judged_answers(&folder).expect("ERROR"), &budget);
}

#[tokio::test]
#[ignore = "requires ANTHROPIC_API_KEY and pays for nine attempts of an Implementer; opt-in only"]
async fn live_implementer_asks() {
    let api_key = std::env::var("ANTHROPIC_API_KEY").expect("ANTHROPIC_API_KEY must be set for this test");
    let config = LlmConfig::default();
    let folder = recorded(IMPLEMENTER, &config);
    let budget = budget(IMPLEMENTER, named_cap().as_deref(), config.max_tokens).unwrap();
    folder.check_state().expect("nothing was paid for");
    let budget = folder.budget(budget).unwrap();
    let client = Arc::new(AnthropicClient::new(config, api_key).expect("client"));
    let jobs = attempts_to_make();
    let went = folder.go(
        &jobs,
        async |group, _, dir| play::attempt(attempts::phase_of(group), Arc::clone(&client), &budget, dir).await,
        |group, number, tried| println!("\n{}", attempts::report(group, number, tried)),
    );
    went.await.expect("ERROR");
    end(judged_attempts(&folder).expect("ERROR"), &budget);
}

/// Looks for everything that both paid runs need, and makes no paid call. It asks every
/// question once on the real targets, with a script in the place of the Director.
#[tokio::test]
#[ignore = "free: looks for what a paid run on this machine needs"]
async fn everything_is_ready() {
    let config = LlmConfig::default();
    let mut missing: Vec<String> = CASES.iter().flat_map(offline::faults_of).collect();
    if std::env::var("ANTHROPIC_API_KEY").map_or(true, |key| key.trim().is_empty()) {
        missing.push("ANTHROPIC_API_KEY is not set".to_string());
    }
    let million = Usage {
        output_tokens: 1_000_000,
        ..Usage::default()
    };
    for model in [ImplementerConfig::default().model, DirectorConfig::default().model] {
        if price::price(&model, &million) == 0 {
            missing.push(format!("the price of {model} is not known"));
        }
        println!("a model: {model}, at most {} output tokens", config.max_tokens);
    }
    let (bytes, faults) = offline::ask_everything_once(&clones()).await;
    missing.extend(faults);
    println!(
        "{} calls are needed for the Director's half, with 5 tries per case",
        5 * bytes.len()
    );
    for (name, bytes) in &bytes {
        println!("  {name}: {bytes} bytes");
    }
    let sent: Vec<usize> = bytes.iter().map(|(_, bytes)| *bytes).collect();
    let attempts = attempts_to_make().len();
    for (half, dollars) in [
        (DIRECTOR, dollars_of_the_questions(&sent)),
        (IMPLEMENTER, attempts as f64 * DOLLARS_PER_ATTEMPT),
    ] {
        let cap = cap_of(half);
        println!("{half}: about ${dollars:.2}, at the prices of the first run, and the cap is ${cap:.2}");
        if dollars > cap {
            missing.push(format!("the {half}'s half does not fit under its cap"));
        }
    }
    println!("{attempts} attempts are needed for the Implementer's half");
    missing.extend(offline::rehearse_the_attempts().await);
    for (half, ended, needed) in [
        (
            DIRECTOR,
            count::<answers::Try>(DIRECTOR, &questions()),
            questions().len(),
        ),
        (
            IMPLEMENTER,
            count::<attempts::Try>(IMPLEMENTER, &attempts_to_make()),
            attempts_to_make().len(),
        ),
    ] {
        let folder = recorded(half, &config);
        missing.extend(folder.check_state().err());
        match ended {
            Ok(ended) => println!(
                "{half}: {ended} of {needed} tries have a result, in {}",
                folder.root.display()
            ),
            Err(why) => missing.push(why),
        }
        match budget(half, named_cap().as_deref(), config.max_tokens).and_then(|budget| folder.budget(budget)) {
            Ok(budget) => println!(
                "  spent: ${:.4} of ${:.2}",
                budget.spent_dollars(),
                budget.cap_dollars()
            ),
            Err(why) => missing.push(why),
        }
    }
    assert!(missing.is_empty(), "NOT READY\n{}", missing.join("\n"));
    println!("READY");
}

fn count<T: requests::saved::Ended>(half: &str, jobs: &[(&'static str, u32)]) -> Result<usize, String> {
    let tries = recorded(half, &LlmConfig::default()).all::<T>(jobs)?;
    Ok(tries.values().filter(|tried| tried.not_run().is_none()).count())
}

/// Also while a run is on its way, and after a person has written `words.json`.
#[test]
#[ignore = "free: judges the saved tries of this machine again"]
fn the_results_so_far() {
    let config = LlmConfig::default();
    let director = recorded(DIRECTOR, &config);
    director.check_state().expect("no result of the Director's half");
    let tries = director.all::<answers::Try>(&questions()).unwrap();
    for case in CASES.iter() {
        for number in 1..=TRIES {
            if let Some(tried) = tries.get(&(case.name, number)) {
                println!("\n{}", answers::report(case, number, tried));
            }
        }
    }
    println!("\n##### The Director's half\n{}", judged_answers(&director).unwrap().0);
    let implementer = recorded(IMPLEMENTER, &config);
    implementer.check_state().expect("no result of the Implementer's half");
    for ((group, number), tried) in implementer.all::<attempts::Try>(&attempts_to_make()).unwrap() {
        println!("\n{}", attempts::report(group, number, &tried));
    }
    println!(
        "\n##### The Implementer's half\n{}",
        judged_attempts(&implementer).unwrap().0
    );
}
