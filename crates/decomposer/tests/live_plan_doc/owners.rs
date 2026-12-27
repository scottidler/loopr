//! The call about the owners of the goals alone, on saved replies about the phases. So a
//! change of its prompt can be tried for the price of that call.
//!
//! ```text
//! cargo test -p decomposer --test live_plan_doc -- --ignored --exact --nocapture owners::live_owners_on_saved_replies
//! ```
//!
//! - `LOOPR_OWNERS_REPLIES`: folders with results of `live_tries_of_three_planning_docs`, with
//!   a `:` between two. The first three tries of each doc that were accepted are used.
//! - `LOOPR_OWNERS_RESULTS`: a folder of its own for what this costs and says.
//! - `LOOPR_OWNERS_VERSION`: `v1`, `v2` or `v3`. There is no fourth version of the prompt.
//! - `LOOPR_TEST_COST_CAP_USD`: at most $5 for all versions together, whatever it says.
//!
//! It fails when fewer than eight of the nine tries have the right owners.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use llm::{AnthropicClient, LlmClient, LlmConfig, LlmError, Message, ToolCall, ToolSchema, Usage};
use serde_json::Value;
use tempfile::TempDir;

use crate::doc::known::{CASES, Case};
use crate::doc::report::{report, summary};
use crate::doc::tries::{Run, State};
use crate::doc::verdict::{Judged, TRIES};
use crate::offline::{good_model, own_state, owners_reply};
use crate::paid::{Budget, Limits};
use crate::{named_cap, own_prompts};

const DOLLARS: f64 = 5.0;
const VERSIONS: [&str; 3] = ["v1", "v2", "v3"];
const ENOUGH: usize = 8;

/// The replies about the phases, one after the other, of each accepted try, by the title of
/// the doc.
type Saved = BTreeMap<&'static str, Vec<Vec<Value>>>;

/// Answers about the phases from `saved` for nothing, and asks `inner` about the goals.
struct OnSaved<L> {
    inner: L,
    saved: Saved,
    /// Per doc, the try and the reply that come next, and whether the try is at its goals.
    next: Mutex<BTreeMap<&'static str, (usize, usize, bool)>>,
}

impl<L: LlmClient + Send + Sync> LlmClient for OnSaved<L> {
    async fn complete_with_tool(
        &self,
        system: &str,
        user: &str,
        tool: ToolSchema,
        model: Option<&str>,
    ) -> Result<(ToolCall, Usage), LlmError> {
        if tool.name == "submit_owners" {
            for (_, _, is_at_its_goals) in self.next.lock().unwrap().values_mut() {
                *is_at_its_goals = true;
            }
            return self.inner.complete_with_tool(system, user, tool, model).await;
        }
        let (title, tries) = self.saved.iter().find(|(title, _)| user.contains(*title)).unwrap();
        let mut next = self.next.lock().unwrap();
        let (at, reply, is_at_its_goals) = next.entry(*title).or_default();
        if std::mem::take(is_at_its_goals) {
            (*at, *reply) = (*at + 1, 0);
        }
        // The product can refuse a reply today that it took on that day.
        let replies = &tries[*at % tries.len()];
        let input = replies[(*reply).min(replies.len() - 1)].clone();
        *reply += 1;
        let tool_name = tool.name;
        Ok((ToolCall { tool_name, input }, Usage::default()))
    }

    async fn complete_free(
        &self,
        system: &str,
        messages: &[Message],
        model: Option<&str>,
    ) -> Result<(String, Usage), LlmError> {
        self.inner.complete_free(system, messages, model).await
    }

    fn model(&self) -> &str {
        self.inner.model()
    }
}

/// The accepted tries in `folders`, with the last start of each.
fn saved_replies(folders: &[PathBuf]) -> Result<Saved, String> {
    let read = |file: &Path| -> Option<Value> { serde_json::from_slice(&std::fs::read(file).ok()?).ok() };
    let mut saved = Saved::new();
    for case in CASES {
        let mut tries: Vec<Vec<Value>> = Vec::new();
        for (folder, number) in folders.iter().flat_map(|folder| (1..=TRIES).map(move |n| (folder, n))) {
            let folder = folder.join(format!("{}-{number}", case.name));
            let start = (1..)
                .take_while(|start: &u32| folder.join(start.to_string()).is_dir())
                .last();
            let Some(folder) = start.map(|start| folder.join(start.to_string())) else {
                continue;
            };
            let is_accepted = read(&folder.join("try.json")).is_some_and(|end| end["ended"].get("made").is_some());
            let calls = (1..).map_while(|n| read(&folder.join(format!("call-{n}.json"))));
            let replies: Vec<Value> = calls.filter_map(|call| call["reply"].get("Ok").cloned()).collect();
            let replies: Vec<Value> = replies
                .into_iter()
                .filter(|reply| reply.get("phases").is_some())
                .collect();
            if is_accepted && !replies.is_empty() {
                tries.push(replies);
            }
        }
        tries.truncate(TRIES as usize);
        if tries.len() < TRIES as usize {
            return Err(format!("{}: only {} accepted tries", case.name, tries.len()));
        }
        saved.insert(case.doc.lines().next().unwrap_or_default(), tries);
    }
    Ok(saved)
}

/// All versions have the same money.
fn begin(results: &Path, version: &str, state: State, dollars: Option<&str>) -> Result<(Run, Arc<Budget>), String> {
    if !VERSIONS.contains(&version) {
        return Err(format!("{version:?} is none of {VERSIONS:?}"));
    }
    let limits = Limits {
        dollars: DOLLARS,
        most_dollars: DOLLARS,
        most_calls: usize::MAX,
        longest_reply: LlmConfig::default().max_tokens,
    };
    let run = Run {
        cases: CASES,
        tries: TRIES,
        results: results.join(version),
        state,
    };
    std::fs::create_dir_all(&run.results).map_err(|e| e.to_string())?;
    let budget = Budget::new(dollars, limits)?.kept_in(&results.join("ledger.jsonl"))?;
    Ok((run, Arc::new(budget)))
}

fn right(run: &Run) -> usize {
    let tries = run.saved().unwrap();
    let is_right = |case: &Case, tried: &crate::doc::tries::Try| {
        tried.case == case.name && Judged::of(case, &tried.ended) == Judged::Passed
    };
    let count = |case: &Case| tries.iter().filter(|tried| is_right(case, tried)).count();
    CASES.iter().map(count).sum()
}

#[tokio::test]
#[ignore = "requires ANTHROPIC_API_KEY and pays for the calls about the goals of nine tries; opt-in only"]
async fn live_owners_on_saved_replies() {
    let named = |name: &str| std::env::var(name).unwrap_or_else(|_| panic!("{name} is not set; nothing was paid for"));
    let api_key = named("ANTHROPIC_API_KEY");
    let folders: Vec<PathBuf> = named("LOOPR_OWNERS_REPLIES").split(':').map(PathBuf::from).collect();
    let results = PathBuf::from(named("LOOPR_OWNERS_RESULTS"));
    let saved = saved_replies(&folders).expect("nothing was paid for");
    let config = LlmConfig::default();
    let longest_reply = config.max_tokens;
    let state = State::now(&config.model, longest_reply, &own_prompts()).unwrap();
    let begun = begin(&results, &named("LOOPR_OWNERS_VERSION"), state, named_cap().as_deref());
    let (run, budget) = begun.expect("nothing was paid for");
    let client = OnSaved {
        inner: AnthropicClient::new(config, api_key).expect("client"),
        saved,
        next: Mutex::default(),
    };
    let went = run.go(client, &budget, |case, tried| {
        println!("\n{}", report(case, tried, longest_reply));
    });
    went.await.expect("ERROR");
    println!(
        "\n{}\nspent: ${:.4} of ${:.2}, by all versions",
        summary(CASES, &run.saved().unwrap(), longest_reply).0,
        budget.spent_dollars(),
        budget.cap_dollars()
    );
    let right = right(&run);
    println!("right owners in {right} of {} tries", CASES.len() as u32 * TRIES);
    assert!(right >= ENOUGH, "not enough");
}

/// Nine tries of a scripted model, saved as a paid run would.
async fn nine_saved(folder: &Path) {
    let run = Run {
        cases: CASES,
        tries: TRIES,
        results: folder.to_path_buf(),
        state: own_state(),
    };
    let budget = run.budget(crate::budget(None, 20_000).unwrap()).unwrap();
    run.go(good_model(), &budget, |_, _| {}).await.unwrap();
}

/// Gives every goal to the first phase of the doc.
struct FirstPhase;

impl LlmClient for FirstPhase {
    async fn complete_with_tool(
        &self,
        system: &str,
        user: &str,
        tool: ToolSchema,
        _: Option<&str>,
    ) -> Result<(ToolCall, Usage), LlmError> {
        assert_eq!(tool.name, "submit_owners", "the others are saved");
        let mut headings = system.lines().map(|line| line.trim_start_matches("####").trim());
        let first = headings.find(|line| line.starts_with("Phase ")).unwrap();
        let input = owners_reply(system, user, |_| vec![first.to_string()]);
        let usage = Usage {
            input_tokens: 10_000,
            output_tokens: 2_000,
            ..Usage::default()
        };
        let tool_name = tool.name;
        Ok((ToolCall { tool_name, input }, usage))
    }

    async fn complete_free(&self, _: &str, _: &[Message], _: Option<&str>) -> Result<(String, Usage), LlmError> {
        unreachable!("the decomposer makes no such call")
    }

    fn model(&self) -> &str {
        "claude-sonnet-4-6"
    }
}

#[tokio::test]
async fn only_the_calls_about_the_goals_are_paid_for() {
    let (old, results) = (TempDir::new().unwrap(), TempDir::new().unwrap());
    nine_saved(old.path()).await;
    let saved = saved_replies(&[old.path().to_path_buf()]).unwrap();
    assert!(
        saved
            .values()
            .all(|tries| tries.len() == 3 && tries.iter().all(|t| t.len() == 1))
    );
    let (run, budget) = begin(results.path(), "v1", own_state(), None).unwrap();
    let client = OnSaved {
        inner: FirstPhase,
        saved,
        next: Mutex::default(),
    };
    run.go(client, &budget, |_, _| {}).await.unwrap();
    let calls = run.all_calls().unwrap();
    let paid: Vec<&str> = calls.iter().filter(|c| c.cost > 0).map(|c| c.tool.as_str()).collect();
    assert_eq!(paid, ["submit_owners"; 9]);
    assert!(
        (budget.spent_dollars() - 0.54).abs() < 1e-9,
        "{}",
        budget.spent_dollars()
    );
    // The other two docs have a goal of several phases. This one shares only a non-goal.
    assert_eq!(right(&run), 3, "the three tries of second-brain");
    drop(budget);

    // The next version goes on with the same money.
    let (run, budget) = begin(results.path(), "v2", own_state(), None).unwrap();
    assert!((budget.spent_dollars() - 0.54).abs() < 1e-9);
    assert_eq!(run.saved().unwrap().len(), 0);
}

#[test]
fn a_fourth_version_and_more_money_are_refused() {
    let results = TempDir::new().unwrap();
    let refused = |version: &str, dollars| begin(results.path(), version, own_state(), dollars).err().unwrap();
    assert!(refused("v4", None).contains("is none of"));
    assert!(refused("v1", Some("5.01")).contains("at most $5"));
    assert!(!results.path().join("v4").exists());
}

#[test]
fn fewer_than_three_accepted_tries_are_refused() {
    let folder = TempDir::new().unwrap();
    let why = saved_replies(&[folder.path().to_path_buf()]).unwrap_err();
    assert_eq!(why, "riki: only 0 accepted tries");
}
