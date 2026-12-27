//! Does a live model give each phase of a planning doc the files that it has to change,
//! and each shared goal to the right phases? Three tries each of three docs, through
//! `read_doc` and `decompose`, with the prompts, the checks and the retries of the
//! product. `judge/doc/known.rs` has the docs and what is expected, and
//! `judge/doc/verdict.rs` the pass condition, operator step 7 of
//! `docs/plan/2026-12-26-plan-to-trusted-branch.md`.
//!
//! The live test calls a paid API and is ignored by default:
//!
//! ```text
//! cargo test -p decomposer --test live_plan_doc -- --ignored --exact --nocapture live_tries_of_three_planning_docs
//! ```
//!
//! - `ANTHROPIC_API_KEY`
//! - `LOOPR_TEST_COST_CAP_USD`: the most that all runs may cost together, 5 by default and
//!   at most.
//! - `LOOPR_PLAN_DOC_RESULTS`: where the results are, `~/.local/share/loopr/live-plan-doc`
//!   by default. A run goes on with what is there, and with the money that is left. It
//!   refuses tries of other code, prompts, models, docs or expectations, and of an
//!   unknown state.
//!
//! It ends in PASS, or fails with FAIL or INCONCLUSIVE.
//!
//! `live_tries_of_other_docs` splits each doc in `LOOPR_PLAN_DOC_OTHERS` once, and says
//! what became of it, without a verdict (`judge/doc/others.rs`). It is paid from the same
//! money. Its tries are in the folder `others` of the results and count for nothing else.
//!
//! `owners::live_owners_on_saved_replies` tries the call about the owners of the goals
//! alone, on saved replies, with money and results of its own.
//!
//! `slips::live_splits_without_a_refusal` tries each doc twice and only asks whether one is
//! refused, with money and results of its own.
//!
//! The other ignored tests are free: `everything_is_ready` before a paid run, and
//! `the_results_so_far` judges the saved tries again. The rest is the offline twin, with a
//! scripted model.

#![allow(clippy::unwrap_used)]

use std::path::PathBuf;

use llm::{AnthropicClient, LlmConfig};

use doc::known::{CASES, Case};
use doc::others;
use doc::report::{dollars, report, summary};
use doc::tries::{Run, State, target_of};
use doc::verdict::{Outcome, TRIES};
use paid::{Budget, Limits};

#[path = "../judge/doc.rs"]
mod doc;
#[path = "live_plan_doc/offline.rs"]
mod offline;
#[path = "live_plan_doc/owners.rs"]
mod owners;
#[path = "live_plan_doc/replay.rs"]
mod replay;
#[path = "live_plan_doc/slips.rs"]
mod slips;
// What the paid tests of all crates have for their money.
#[allow(dead_code)]
#[path = "../../agents/judge/paid.rs"]
mod paid;
#[path = "../../agents/tests/common/price.rs"]
mod price;

/// For everything together: operator step 7.
const DOLLARS: f64 = 5.0;

fn budget(dollars: Option<&str>, longest_reply: u32) -> Result<Budget, String> {
    let limits = Limits {
        dollars: DOLLARS,
        most_dollars: DOLLARS,
        most_calls: usize::MAX,
        longest_reply,
    };
    Budget::new(dollars, limits)
}

/// The run of this machine, with the defaults of the product.
fn recorded(config: &LlmConfig) -> Run {
    let results = match std::env::var_os("LOOPR_PLAN_DOC_RESULTS") {
        Some(folder) => PathBuf::from(folder),
        None => std::env::home_dir().unwrap().join(".local/share/loopr/live-plan-doc"),
    };
    Run {
        cases: CASES,
        tries: TRIES,
        results,
        state: State::now(&config.model, config.max_tokens, &own_prompts()).unwrap(),
    }
}

/// The docs in `LOOPR_PLAN_DOC_OTHERS`, beside the results of `run`. None without it.
fn other_docs(run: &Run) -> Result<Run, String> {
    let named = std::env::var("LOOPR_PLAN_DOC_OTHERS").unwrap_or_default();
    Ok(Run {
        cases: Vec::leak(others::cases(&named)?),
        tries: 1,
        results: run.results.join("others"),
        state: run.state.clone(),
    })
}

/// Where the product looks for the prompts of the user.
fn own_prompts() -> PathBuf {
    telemetry::xdg_config_dir().unwrap().join("loopr/prompts")
}

fn named_cap() -> Option<String> {
    std::env::var("LOOPR_TEST_COST_CAP_USD").ok()
}

#[tokio::test]
#[ignore = "requires ANTHROPIC_API_KEY and pays for nine decompositions; opt-in only"]
async fn live_tries_of_three_planning_docs() {
    let api_key = std::env::var("ANTHROPIC_API_KEY").expect("ANTHROPIC_API_KEY must be set for this test");
    let config = LlmConfig::default();
    let longest_reply = config.max_tokens;
    let run = recorded(&config);
    let faults: Vec<String> = CASES.iter().flat_map(doc::faults_of).collect();
    assert!(faults.is_empty(), "nothing was paid for: {faults:#?}");
    run.check_state().expect("nothing was paid for");
    let budget = run
        .budget(budget(named_cap().as_deref(), longest_reply).unwrap())
        .unwrap();
    let client = AnthropicClient::new(config, api_key).expect("client");
    let went = run.go(client, &budget, |case, tried| {
        println!("\n{}", report(case, tried, longest_reply));
    });
    went.await.expect("ERROR");
    let (text, outcome) = summary(CASES, &run.saved().unwrap(), longest_reply);
    println!(
        "\n{text}\nspent: ${:.4} of ${:.2}, in all runs",
        budget.spent_dollars(),
        budget.cap_dollars()
    );
    assert_eq!(outcome, Outcome::Pass);
}

#[tokio::test]
#[ignore = "requires ANTHROPIC_API_KEY and pays for one decomposition of each doc that is named; opt-in only"]
async fn live_tries_of_other_docs() {
    let api_key = std::env::var("ANTHROPIC_API_KEY").expect("ANTHROPIC_API_KEY must be set for this test");
    let config = LlmConfig::default();
    let run = recorded(&config);
    let budget = budget(named_cap().as_deref(), config.max_tokens).unwrap();
    let run_of_others = other_docs(&run).expect("nothing was paid for");
    assert!(!run_of_others.cases.is_empty(), "LOOPR_PLAN_DOC_OTHERS names no doc");
    let budget = run.budget(budget).unwrap();
    let client = AnthropicClient::new(config, api_key).expect("client");
    run_of_others.go(client, &budget, |_, _| {}).await.expect("ERROR");
    print_others(&run_of_others);
    println!(
        "spent: ${:.4} of ${:.2}, in all runs",
        budget.spent_dollars(),
        budget.cap_dollars()
    );
}

fn print_others(run: &Run) {
    let tries = run.saved().unwrap();
    for case in run.cases {
        match tries.iter().find(|tried| tried.case == case.name) {
            Some(tried) => println!("\n{}", others::report(case, tried)),
            None => println!("\n=== {}: not tried", case.name),
        }
    }
}

/// Looks for everything that a paid run needs, and makes no call.
#[tokio::test]
#[ignore = "free: looks for what a paid run on this machine needs"]
async fn everything_is_ready() {
    let config = LlmConfig::default();
    let run = recorded(&config);
    let mut missing: Vec<String> = CASES.iter().flat_map(doc::faults_of).collect();
    missing.extend(CASES.iter().filter_map(|case| target_of(case).err()));
    if std::env::var("ANTHROPIC_API_KEY").map_or(true, |key| key.trim().is_empty()) {
        missing.push("ANTHROPIC_API_KEY is not set".to_string());
    }
    missing.extend(run.check_state().err());
    match other_docs(&run) {
        Ok(others) => {
            missing.extend(others.check_state().err());
            let name = |case: &Case| format!("{} ({} files)", case.name, case.files().count());
            println!("other docs: {:?}", others.cases.iter().map(name).collect::<Vec<_>>());
        }
        Err(why) => missing.push(why),
    }
    let million = llm::Usage {
        output_tokens: 1_000_000,
        ..llm::Usage::default()
    };
    if price::price(&config.model, &million) == 0 {
        missing.push(format!("the price of {} is not known", config.model));
    }
    println!(
        "the model: {}, at most {} output tokens",
        config.model, config.max_tokens
    );
    println!("the results: {}", run.results.display());
    println!(
        "tries that have ended: {} of {}",
        run.saved().unwrap().len(),
        CASES.len() as u32 * TRIES
    );
    match budget(named_cap().as_deref(), config.max_tokens).and_then(|budget| run.budget(budget)) {
        Ok(budget) => println!("spent: ${:.4} of ${:.2}", budget.spent_dollars(), budget.cap_dollars()),
        Err(why) => missing.push(why),
    }
    assert!(missing.is_empty(), "NOT READY\n{}", missing.join("\n"));
    println!("READY");
}

/// Also while a run is on its way.
#[test]
#[ignore = "free: judges the saved tries of this machine again"]
fn the_results_so_far() {
    let config = LlmConfig::default();
    let run = recorded(&config);
    run.check_state().expect("no result");
    let tries = run.saved().unwrap();
    for case in CASES {
        for tried in tries.iter().filter(|tried| tried.case == case.name) {
            println!("\n{}", report(case, tried, config.max_tokens));
        }
    }
    let calls = run.all_calls().unwrap();
    println!("\n{}", summary(CASES, &tries, config.max_tokens).0);
    let others = other_docs(&run).unwrap();
    others.check_state().expect("no result of the other docs");
    print_others(&others);
    let calls = [calls, others.all_calls().unwrap()].concat();
    println!(
        "spent by the {} calls that ended: ${:.4}",
        calls.len(),
        dollars(calls.iter().map(|call| call.cost).sum())
    );
}
