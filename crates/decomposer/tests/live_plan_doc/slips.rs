//! Does a slip in a reply still cost a plan? Two tries of each of the three docs, with the
//! strict schemas of the product and its forced `tool_choice`. No judge looks at the Works:
//! operator step 7 does that.
//!
//! ```text
//! cargo test -p decomposer --test live_plan_doc -- --ignored --exact --nocapture slips::live_splits_without_a_refusal
//! ```
//!
//! - `ANTHROPIC_API_KEY`
//! - `LOOPR_SLIPS_RESULTS`: a folder of its own. A run goes on with what is there.
//! - `LOOPR_TEST_COST_CAP_USD`: at most $4, whatever it says.
//! - `LOOPR_SLIPS_DOC`: only this one of the docs. All of them by default.
//!
//! It fails when a doc was refused, when the API did not take a schema, or when a list came as
//! a string although the schema is strict.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use llm::{AnthropicClient, LlmConfig};
use serde_json::json;
use tempfile::TempDir;

use crate::doc::known::{CASES, Case};
use crate::doc::report::{dollars, report};
use crate::doc::tries::{Ended, Run, State, Try};
use crate::offline::{good_model, own_state};
use crate::paid::{Budget, Limits};
use crate::{named_cap, own_prompts};

const DOLLARS: f64 = 4.0;
const TRIES: u32 = 2;

fn begin(
    results: &Path,
    cases: &'static [Case],
    state: State,
    dollars: Option<&str>,
) -> Result<(Run, Arc<Budget>), String> {
    let limits = Limits {
        dollars: DOLLARS,
        most_dollars: DOLLARS,
        most_calls: usize::MAX,
        longest_reply: LlmConfig::default().max_tokens,
    };
    let run = Run {
        cases,
        tries: TRIES,
        results: results.to_path_buf(),
        state,
    };
    let budget = run.budget(Budget::new(dollars, limits)?)?;
    Ok((run, budget))
}

/// What speaks against the fix, and a line about each try.
fn judge(cases: &[Case], tries: &[Try]) -> (Vec<String>, String) {
    let mut faults = Vec::new();
    let mut lines = Vec::new();
    for tried in tries {
        let name = format!("{} try {}", tried.case, tried.number);
        let ended = match &tried.ended {
            Ended::Made(_) => "accepted".to_string(),
            Ended::Rejected(why) => format!("REFUSED: {why}"),
            Ended::Cut(why) | Ended::NoReply(why) => format!("NO RESULT: {why}"),
        };
        if ended != "accepted" {
            faults.push(format!("{name}: {ended}"));
        }
        for (call, number) in tried.calls.iter().zip(1..) {
            let list = if call.tool == "submit_owners" { "goals" } else { "phases" };
            if call.reply.as_ref().is_ok_and(|reply| !reply[list].is_array()) {
                faults.push(format!("{name}, call {number}: `{list}` is no array"));
            }
        }
        let output: Vec<String> = tried.calls.iter().map(|call| call.output_tokens.to_string()).collect();
        lines.push(format!(
            "{name}: {} calls with {} output tokens, ${:.4}, {:.0} seconds, {ended}",
            tried.calls.len(),
            output.join(" + "),
            dollars(tried.calls.iter().map(|call| call.cost).sum()),
            tried.seconds,
        ));
    }
    let expected = cases.len() * TRIES as usize;
    if tries.len() < expected {
        faults.push(format!("{} of {expected} tries", tries.len()));
    }
    (faults, lines.join("\n"))
}

#[tokio::test]
#[ignore = "requires ANTHROPIC_API_KEY and pays for six decompositions; opt-in only"]
async fn live_splits_without_a_refusal() {
    let named = |name: &str| std::env::var(name).unwrap_or_else(|_| panic!("{name} is not set; nothing was paid for"));
    let api_key = named("ANTHROPIC_API_KEY");
    let results = PathBuf::from(named("LOOPR_SLIPS_RESULTS"));
    let cases = match std::env::var("LOOPR_SLIPS_DOC") {
        Ok(name) => {
            let at = CASES.iter().position(|case| case.name == name).expect("no such doc");
            &CASES[at..=at]
        }
        Err(_) => CASES,
    };
    let config = LlmConfig::default();
    let longest_reply = config.max_tokens;
    let state = State::now(&config.model, longest_reply, &own_prompts()).unwrap();
    let (run, budget) = begin(&results, cases, state, named_cap().as_deref()).expect("nothing was paid for");
    let client = AnthropicClient::new(config, api_key).expect("client");
    let went = run.go(client, &budget, |case, tried| {
        println!("\n{}", report(case, tried, longest_reply));
    });
    went.await.expect("ERROR");
    let (faults, lines) = judge(cases, &run.saved().unwrap());
    println!(
        "\n{lines}\nspent: ${:.4} of ${:.2}, in all runs",
        budget.spent_dollars(),
        budget.cap_dollars()
    );
    assert!(faults.is_empty(), "{faults:#?}");
}

#[tokio::test]
async fn six_accepted_tries_have_no_faults_and_a_slip_is_named() {
    let results = TempDir::new().unwrap();
    let (run, budget) = begin(results.path(), CASES, own_state(), None).unwrap();
    run.go(good_model(), &budget, |_, _| {}).await.unwrap();
    let mut tries = run.saved().unwrap();
    let (faults, lines) = judge(CASES, &tries);
    assert_eq!(faults, Vec::<String>::new());
    let shown = "claude try 2: 2 calls with 2000 + 2000 output tokens, $0.1200, ";
    assert!(lines.contains(shown), "{lines}");

    // The product can read such a list, and with a strict schema it cannot come.
    tries[0].calls[0].reply = Ok(json!({"phases": "[]"}));
    tries[1].ended = Ended::Rejected("a fault".to_string());
    tries[2].ended = Ended::NoReply("the API does not take the schema".to_string());
    tries.pop();
    let expected = [
        "riki try 1, call 1: `phases` is no array",
        "riki try 2: REFUSED: a fault",
        "second-brain try 1: NO RESULT: the API does not take the schema",
        "5 of 6 tries",
    ];
    assert_eq!(judge(CASES, &tries).0, expected);
}

#[test]
fn more_than_four_dollars_are_refused() {
    let results = TempDir::new().unwrap();
    let refused = begin(results.path(), CASES, own_state(), Some("4.01")).err().unwrap();
    assert!(refused.contains("at most $4"), "{refused}");
}
