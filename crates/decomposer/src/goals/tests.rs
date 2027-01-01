//! The call about the owners of the goals, with a doc of a shape that none of operator step
//! 7 has: its phases stand before its goals, its non-goals under a sentence, and some of its
//! goals are only labels.

use std::collections::VecDeque;
use std::sync::Mutex;

use llm::{FatalReason, LlmError, Message, RetryableReason, ToolCall, ToolSchema, Usage};
use serde_json::{Value, json};
use tempfile::TempDir;

use domain::{Plan, Work};

use super::*;
use crate::config::DecomposerConfig;
use crate::decompose::{Decomposition, decompose};
use crate::doc::read_doc;
use crate::plan_items;

const REPO: &str = "acme/seeds";
const LIST: &str = "Phase 1: A list of all bags";
const LEND: &str = "Phase 2: Lend them";
const DOOR: &str = "Phase 3: Open the door";

const SEEDS: &str = "\
# Planning Doc: A seed library

## Why

- **W1: seeds get lost.** Nobody writes down who took them
- **W2: old seeds are handed out.** The year is not on the bag
- W3 nobody knows what is there
- W4 it is cold in the cellar

## Phase 1: A list of all bags

They are in the cellar:

1. Write each bag into `bags.csv` with its year
2. Count them twice

### Success criteria

- `wc -l bags.csv` prints the number of bags

## Phase 2: Lend them

- Take down who takes a bag
  - with the day
- Refuse a bag that is older than four years
- **Success criteria:** `check-loans` passes

## Phase 3: Open the door

- Paint the door
- **Success criteria:** the door is green

## Goals

- W1-W2 are gone
- Everybody can see what is there (W3)
- It is open on Sundays

## Non-goals

Never build these:

- a shop
- a web page

## Resolved Decisions

- The list is a CSV file
";

const LOST: &str = "are gone";
const SEEN: &str = "Everybody can see";
const SUNDAYS: &str = "on Sundays";
const SHOP: &str = "a shop";
const PAGE: &str = "a web page";
const GOALS: [&str; 5] = [LOST, SEEN, SUNDAYS, SHOP, PAGE];

fn at(text: &str) -> usize {
    let items = plan_items(SEEDS);
    let mut found = items.iter().filter(|item| item.text.contains(text));
    let number = found.next().unwrap_or_else(|| panic!("no item {text:?}")).number;
    assert!(found.next().is_none(), "two items with {text:?}");
    number
}

/// The reply about the phases. The first one owns everything.
fn phases() -> Value {
    let all: Vec<String> = GOALS
        .iter()
        .chain(&["is a CSV"])
        .map(|text| at(text).to_string())
        .collect();
    let phase = |heading: &str, owned: Value| {
        json!({
            "phase": heading,
            "brief": "Do it.",
            "paths": [{"path": "bags.csv", "use": "change"}],
            "plan_requirements": owned,
        })
    };
    let why: Vec<String> = ["seeds get lost", "old seeds", "nobody knows", "it is cold"]
        .map(|text| at(text).to_string())
        .to_vec();
    json!({
        "phases": [
            phase(LIST, json!([{"items": all}])),
            phase(LEND, json!([])),
            phase(DOOR, json!([])),
        ],
        "background": [{"items": why, "reason": "it is why"}],
    })
}

fn owner(phase: &str, items: &[&str], part: &str) -> Value {
    let items: Vec<String> = items.iter().map(|text| at(text).to_string()).collect();
    match part {
        "" => json!({"phase": phase, "items": items}),
        part => json!({"phase": phase, "items": items, "part": part}),
    }
}

fn owned(goal: &str, owners: Vec<Value>) -> Value {
    json!({"goal": at(goal).to_string(), "needs": ["something"], "owners": owners})
}

fn nobody(goal: &str) -> Value {
    json!({"goal": at(goal).to_string(), "needs": ["nothing"], "owners": [], "reason": "no task comes near it"})
}

const BAG: &str = "Write each bag";
const TAKES: &str = "Take down who";
const REFUSE: &str = "Refuse a bag";
const PAINT: &str = "Paint the door";

/// A good reply where each goal has an owner.
fn good() -> Value {
    json!({"goals": [
        owned(LOST, vec![owner(LIST, &[BAG], "the year is there"), owner(LEND, &[TAKES, REFUSE], "loans are kept")]),
        owned(SEEN, vec![owner(LIST, &[BAG], "")]),
        owned(SUNDAYS, vec![owner(DOOR, &[PAINT], "")]),
        owned(SHOP, vec![owner(LEND, &[TAKES], "")]),
        owned(PAGE, vec![owner(LIST, &[BAG], "")]),
    ]})
}

/// `good()` with another entry for `goal`.
fn with(goal: &str, entry: Value) -> Value {
    let mut reply = good();
    let place = GOALS.iter().position(|known| *known == goal).expect("a goal");
    reply["goals"][place] = entry;
    reply
}

type Reply = Result<Value, LlmError>;

fn overloaded() -> LlmError {
    LlmError::Retryable {
        reason: RetryableReason::Overloaded,
    }
}

/// Gives the reply about the phases, and then `owners` one after the other.
struct Model {
    phases: Value,
    /// How often nobody can read that reply, before it is a good one.
    slips: Mutex<u32>,
    owners: Mutex<VecDeque<Reply>>,
    /// The prompts about the owners, with the number of the call in the trace.
    prompts: Mutex<Vec<(u32, String, String)>>,
}

impl LlmClient for Model {
    async fn complete_with_tool(
        &self,
        system: &str,
        user: &str,
        tool: ToolSchema,
        _: Option<&str>,
    ) -> Result<(ToolCall, Usage), LlmError> {
        let input = if tool.name == "submit_phases" {
            let mut slips = self.slips.lock().expect("the slips");
            let is_slip = *slips > 0;
            *slips = slips.saturating_sub(1);
            if is_slip { json!({"phases": "[{"}) } else { self.phases.clone() }
        } else {
            assert_eq!(tool.name, "submit_owners");
            let call = CallContext::current()
                .iteration
                .load(std::sync::atomic::Ordering::Relaxed);
            let prompt = (call, system.to_string(), user.to_string());
            self.prompts.lock().expect("the prompts").push(prompt);
            let next = self.owners.lock().expect("the replies").pop_front();
            next.expect("one call too many")?
        };
        let tool_name = tool.name;
        Ok((ToolCall { tool_name, input }, Usage::default()))
    }

    async fn complete_free(&self, _: &str, _: &[Message], _: Option<&str>) -> Result<(String, Usage), LlmError> {
        unreachable!("the decomposer makes no such call")
    }

    fn model(&self) -> &str {
        "scripted"
    }
}

struct Split {
    made: Decomposition,
    /// The prompts of the calls about the owners.
    prompts: Vec<String>,
    systems: Vec<String>,
    /// The numbers of these calls in the trace.
    numbers: Vec<u32>,
}

async fn split_with(phases: Value, replies: Vec<Reply>, final_audit: bool) -> Split {
    split_after(0, phases, replies, final_audit).await
}

async fn split_after(slips: u32, phases: Value, replies: Vec<Reply>, final_audit: bool) -> Split {
    let model = Model {
        phases,
        slips: Mutex::new(slips),
        owners: Mutex::new(replies.into()),
        prompts: Mutex::default(),
    };
    let mut plan = Plan::new(SEEDS.to_string());
    plan.doc = Some(read_doc(SEEDS, REPO).expect("a good doc").source(REPO));
    let dir = TempDir::new().expect("tempdir");
    let config = DecomposerConfig {
        final_audit,
        ..Default::default()
    };
    let context = CallContext::default();
    let made = CallContext::scope(context, decompose(&plan, dir.path(), &model, &config)).await;
    assert!(
        model.owners.lock().expect("the replies").is_empty(),
        "a reply was not asked for"
    );
    let mut split = Split {
        made: made.expect("the call about the owners never costs a Plan"),
        prompts: Vec::new(),
        systems: Vec::new(),
        numbers: Vec::new(),
    };
    for (number, system, user) in model.prompts.into_inner().expect("the prompts") {
        split.numbers.push(number);
        split.systems.push(system);
        split.prompts.push(user);
    }
    split
}

async fn split(replies: Vec<Value>) -> Split {
    split_with(phases(), replies.into_iter().map(Ok).collect(), true).await
}

impl Split {
    /// The numbers of the phases that own the goal, as "12".
    fn owners(&self, goal: &str) -> String {
        let is_owner = |work: &&Work| work.plan_requirements.contains(&at(goal));
        let works = self.made.works.iter().zip(1..);
        works
            .filter(|(work, _)| is_owner(work))
            .map(|(_, n)| n.to_string())
            .collect()
    }

    fn proof(&self, phase: usize, goal: &str) -> Vec<usize> {
        let mut known = self.made.works[phase - 1].rule_items.iter();
        let proof = known.find(|proof| proof.rule == at(goal));
        proof
            .map(|proof| proof.items.iter().map(|item| item.number).collect())
            .unwrap_or_default()
    }

    fn reason(&self, goal: &str) -> Option<&str> {
        let mut background = self.made.background.iter();
        background.find(|b| b.number == at(goal)).map(|b| b.reason.as_str())
    }

    /// What the prompt of the second call says about the first reply.
    fn fault(&self) -> &str {
        self.prompts[1]
            .split_once("## Previous Attempt Failed")
            .expect("a second call")
            .1
    }
}

// ---------- The call ----------

#[tokio::test]
async fn one_call_decides_the_owners_and_names_their_items() {
    let split = split(vec![good()]).await;
    for (goal, expected) in [(LOST, "12"), (SEEN, "1"), (SUNDAYS, "3"), (SHOP, "2"), (PAGE, "1")] {
        assert_eq!(split.owners(goal), expected, "{goal}");
        assert_eq!(split.reason(goal), None, "{goal}");
    }
    assert_eq!(split.proof(2, LOST), [at(TAKES), at(REFUSE)]);
    let kept = &split.made.works[1].rule_items[0].items[0];
    assert_eq!(kept.text, "Take down who takes a bag");
    assert_eq!(split.made.unproven_owners, None);
    let brief = |phase: usize| split.made.works[phase].brief.as_deref().expect("a brief");
    assert!(
        brief(1).contains("This Work's part: loans are kept. Also given to"),
        "{}",
        brief(1)
    );
    assert!(!brief(2).contains("This Work's part"), "one owner builds all of it");
    let rules: Vec<usize> = split.made.works[2].rules.iter().map(|rule| rule.number).collect();
    assert_eq!(rules, [at(SUNDAYS)], "what the reviewer asks about");
    // The decision stays with the reply about the phases.
    assert!(split.made.works[0].plan_requirements.contains(&at("is a CSV")));
    // The call for the phases was the first one of the split.
    assert_eq!(split.numbers, [2]);
}

/// The rest of the doc explains the numbered items: what "W2" is, and why a phase is there.
#[tokio::test]
async fn the_prompt_has_the_goals_and_the_doc_with_numbers_for_them_and_the_items() {
    let split = split(vec![good()]).await;
    let list = format!(
        "## Goals and non-goals to decide\n\n- [{}] (Goals) W1-W2 are gone\n",
        at(LOST)
    );
    assert!(split.prompts[0].contains(&list), "{}", split.prompts[0]);
    let shop = format!("- [{}] (Non-goals > Never build these:) a shop\n", at(SHOP));
    assert!(split.prompts[0].contains(&shop), "{}", split.prompts[0]);
    assert!(!split.prompts[0].contains("Previous Attempt"));
    for expected in [
        "\n- **W2: old seeds are handed out.** The year is not on the bag\n".to_string(),
        "\n- The list is a CSV file\n".to_string(),
        format!("\nThey are in the cellar:\n\n[{}] 1. Write each bag", at(BAG)),
        format!("\n  [{}] - with the day\n", at("with the day")),
        format!("\n[{}] - `wc -l bags.csv` prints", at("wc -l")),
        format!("\n[{}] - a shop\n", at(SHOP)),
        "You are asked once more about it.".to_string(),
    ] {
        assert!(
            split.systems[0].contains(&expected),
            "{expected:?} is not in\n{}",
            split.systems[0]
        );
    }
}

#[tokio::test]
async fn a_doc_without_goals_makes_no_such_call() {
    let doc = "# Seeds\n\n## Phase 1: Sow\n\n- Sow\n- **Success criteria:** it grows\n";
    let model = Model {
        slips: Mutex::default(),
        phases: json!({"phases": [{
            "phase": "Phase 1: Sow", "brief": "Sow.", "paths": [{"path": "a", "use": "change"}],
        }]}),
        owners: Mutex::default(),
        prompts: Mutex::default(),
    };
    let mut plan = Plan::new(doc.to_string());
    plan.doc = Some(read_doc(doc, REPO).expect("a good doc").source(REPO));
    let dir = TempDir::new().expect("tempdir");
    let made = decompose(&plan, dir.path(), &model, &DecomposerConfig::default()).await;
    assert_eq!(made.expect("accepted").unproven_owners, None);
}

// ---------- The proof ----------

#[tokio::test]
async fn an_owner_without_an_item_of_its_own_is_none() {
    let of_others = with(
        LOST,
        owned(
            LOST,
            vec![
                owner(LEND, &[REFUSE, PAINT, LOST], "loans are kept"),
                // Both are items of other phases, or of none.
                owner(DOOR, &[TAKES, "seeds get lost"], "the door"),
                json!({"phase": LIST, "items": ["all", "999"], "part": "the list"}),
            ],
        ),
    );
    let split = split(vec![of_others]).await;
    assert_eq!(split.owners(LOST), "2");
    assert_eq!(split.proof(2, LOST), [at(REFUSE)], "only its own");
    let brief = split.made.works[1].brief.as_deref().expect("a brief");
    assert!(!brief.contains("This Work's part"), "it is the only owner now: {brief}");
}

#[tokio::test]
async fn a_goal_whose_owners_all_fall_away_is_asked_for_again() {
    let wrong = with(SEEN, owned(SEEN, vec![owner(DOOR, &[BAG], "")]));
    let split = split(vec![
        wrong,
        json!({"goals": [owned(SEEN, vec![owner(LIST, &[BAG], "")])]}),
    ])
    .await;
    let fault = format!(
        "The entry of {}: {DOOR:?} names no task and no success criterion of its own in `items`",
        at(SEEN)
    );
    assert!(split.fault().contains(&fault), "{}", split.fault());
    assert_eq!(split.owners(SEEN), "1");
}

/// Two entries of one phase are one owner.
#[tokio::test]
async fn a_phase_that_is_named_twice_is_one_owner() {
    let twice = with(
        LOST,
        owned(
            LOST,
            vec![owner(LEND, &[TAKES], "who has it"), owner(LEND, &[REFUSE], "")],
        ),
    );
    let split = split(vec![twice]).await;
    assert_eq!((split.owners(LOST).as_str(), split.proof(2, LOST).len()), ("2", 2));
}

// ---------- Wrong replies ----------

/// Only the goals without an answer are asked about again.
#[tokio::test]
async fn a_wrong_entry_is_asked_for_again_and_the_others_keep_their_answer() {
    let without_part = owned(LOST, vec![owner(LIST, &[BAG], "the year"), owner(LEND, &[TAKES], " ")]);
    let renamed = owned(LOST, vec![owner("Phase 2: Lend", &[TAKES], "")]);
    let mut left_out = good();
    left_out["goals"].as_array_mut().expect("goals").remove(0);
    let mut doubled = good();
    let again = doubled["goals"][0].clone();
    doubled["goals"].as_array_mut().expect("goals").push(again);
    let mut unknown = left_out.clone();
    let of_a_decision = json!({"goal": at("is a CSV").to_string(), "owners": [owner(LIST, &[BAG], "")]});
    unknown["goals"].as_array_mut().expect("goals").push(of_a_decision);
    let lost = at(LOST);
    for (first, fault) in [
        (
            with(LOST, without_part),
            format!("The entry of {lost}: it has several owners, and {LEND:?} does not say its `part`."),
        ),
        (
            with(LOST, renamed),
            format!("The entry of {lost}: \"Phase 2: Lend\" is no phase of the doc."),
        ),
        (
            with(LOST, json!({"goal": lost.to_string()})),
            format!("The entry of {lost}: it has neither an owner nor a `reason`."),
        ),
        (left_out, format!("Goals without an entry in `goals`: {lost}.")),
        (doubled, format!("Goals with more than one entry: {lost}.")),
        (
            unknown,
            format!("Entries that are no goal of the list: \"{}\".", at("is a CSV")),
        ),
    ] {
        // It answers what it was asked, and says something else about a settled goal.
        let second = json!({"goals": [
            owned(LOST, vec![owner(LEND, &[TAKES], "")]),
            owned(SEEN, vec![owner(DOOR, &[PAINT], "")]),
        ]});
        let split = split(vec![first, second]).await;
        assert!(split.fault().contains(&fault), "{fault:?} is not in {}", split.fault());
        let list = split.prompts[1].split_once("## Previous").expect("a fault").0;
        assert!(
            list.contains(&format!("[{lost}]")) && !list.contains(&format!("[{}]", at(SEEN))),
            "{list}"
        );
        assert_eq!((split.owners(LOST).as_str(), split.owners(SEEN).as_str()), ("2", "1"));
        assert_eq!(split.made.unproven_owners, None);
    }
}

/// An entry that is one too many does no harm when all goals have their answer.
#[tokio::test]
async fn an_unknown_goal_beside_all_others_costs_no_call() {
    let mut reply = good();
    let more = json!({"goal": "999", "owners": []});
    reply["goals"].as_array_mut().expect("goals").push(more);
    let split = split(vec![reply]).await;
    assert_eq!(split.owners(LOST), "12");
}

#[tokio::test]
async fn a_call_that_fails_is_made_again() {
    let cut_off = || LlmError::Truncated {
        text: String::new(),
        limit: 20_000,
        usage: Usage::default(),
    };
    for (failed, fault) in [
        (Err(overloaded()), "server overloaded"),
        (
            Err(cut_off()),
            "the reply was cut off at the limit of 20000 output tokens",
        ),
        (Ok(json!({"goals": "none"})), "`goals` has to be an array"),
        (Ok(json!({"phases": []})), "missing field `goals`"),
    ] {
        let split = split_with(phases(), vec![failed, Ok(good())], true).await;
        assert!(split.fault().contains(fault), "{}", split.fault());
        assert_eq!(split.owners(LOST), "12");
        assert_eq!(split.numbers, [2, 3], "each call has its own number in the trace");
    }
}

#[tokio::test]
async fn after_three_replies_that_cannot_be_used_the_first_owners_stand() {
    let refused = || {
        Err(LlmError::Fatal {
            reason: FatalReason::ConfigInvalid("the cost cap".to_string()),
        })
    };
    let split = split_with(phases(), vec![Ok(json!(7)), Err(overloaded()), refused()], true).await;
    for goal in GOALS {
        assert_eq!(split.owners(goal), "1", "{goal}");
        assert!(split.proof(1, goal).is_empty());
    }
    let why = split.made.unproven_owners.expect("it is said");
    let goals = format!("{}-{}: the call that decides who owns a goal", at(LOST), at(PAGE));
    assert!(why.starts_with(&goals) && why.contains("the cost cap"), "{why}");
}

/// Two replies without a price for the whole split. After them, each one counts.
#[tokio::test]
async fn replies_that_cannot_be_read_have_the_same_two_as_those_about_the_phases() {
    let cut_off = || LlmError::Truncated {
        text: String::new(),
        limit: 20_000,
        usage: Usage::default(),
    };
    let broken = || Ok(json!({"goals": "[{"}));
    let replies = vec![
        broken(),
        Err(cut_off()),
        Err(overloaded()),
        Err(overloaded()),
        Ok(good()),
    ];
    let split = split_after(0, phases(), replies, true).await;
    assert_eq!(split.owners(LOST), "12");
    assert_eq!(split.made.unproven_owners, None);
    assert_eq!(split.numbers, [2, 3, 4, 5, 6]);
    // One of the two was for the phases, and then both.
    for (slips, calls) in [(0, 5), (1, 4), (2, 3)] {
        let replies = (0..calls).map(|_| broken()).collect();
        let split = split_after(slips, phases(), replies, true).await;
        assert_eq!(split.numbers.first(), Some(&(slips + 2)));
        let why = split.made.unproven_owners.expect("the first owners stand");
        assert!(why.contains("It is a string, and its text cannot be read"), "{why}");
    }
}

/// The next call would end in the same way.
#[tokio::test]
async fn after_an_error_that_no_prompt_can_change_the_first_owners_stand_at_once() {
    let refused = FatalReason::Refused {
        message: "the model refused to answer".to_string(),
        usage: Usage::default(),
    };
    for (reason, said) in [
        (
            FatalReason::ConfigInvalid("the cost cap is reached".to_string()),
            "the cost cap is reached",
        ),
        (refused, "the model refused to answer"),
    ] {
        let split = split_with(phases(), vec![Err(LlmError::Fatal { reason })], true).await;
        assert_eq!(split.owners(LOST), "1");
        let why = split.made.unproven_owners.expect("why");
        assert!(why.contains(said), "{why}");
    }
}

/// One goal is wrong three times. The others have their answer all the same.
#[tokio::test]
async fn only_a_goal_without_an_answer_keeps_its_first_owners() {
    let wrong = || with(LOST, owned(LOST, vec![owner(DOOR, &[TAKES], "")]));
    let split = split(vec![wrong(), wrong(), wrong()]).await;
    assert_eq!(
        (split.owners(LOST).as_str(), split.owners(SUNDAYS).as_str()),
        ("1", "3")
    );
    let why = split.made.unproven_owners.as_deref().expect("it is said");
    assert!(why.starts_with(&format!("{}: ", at(LOST))), "{why}");
}

// ---------- A goal without an owner ----------

#[tokio::test]
async fn a_goal_without_an_owner_is_asked_about_once_and_then_recorded() {
    let mut first = with(SHOP, nobody(SHOP));
    first["goals"][4] = nobody(PAGE);
    let second = json!({"goals": [nobody(SHOP), owned(PAGE, vec![owner(LIST, &[BAG], "")])]});
    let split = split(vec![first, second]).await;
    let question = format!("without an owner, to look at once more: {}-{}.", at(SHOP), at(PAGE));
    assert!(split.fault().contains(&question), "{}", split.fault());
    assert_eq!(split.owners(SHOP), "");
    assert_eq!(split.reason(SHOP), Some("no task comes near it"));
    let kept = split
        .made
        .background
        .iter()
        .find(|b| b.number == at(SHOP))
        .expect("it is there");
    assert!(kept.checked_by_no_work, "the audit is told");
    assert_eq!(split.owners(PAGE), "1", "the second look found one");
    assert_eq!(split.made.unproven_owners, None);
}

/// The question is worth a call. When no answer comes, the first one stands.
#[tokio::test]
async fn a_question_without_an_answer_keeps_the_reason() {
    let first = || Ok(with(SHOP, nobody(SHOP)));
    let split = split_with(phases(), vec![first(), Err(overloaded()), Err(overloaded())], true).await;
    assert!(split.prompts[2].contains("to look at once more"), "it is asked again");
    assert_eq!((split.owners(SHOP).as_str(), split.owners(LOST).as_str()), ("", "12"));
    assert_eq!(split.reason(SHOP), Some("no task comes near it"));
    assert_eq!(split.made.unproven_owners, None);
}

/// The question about it was in no prompt, so nobody was asked whether it was overlooked.
#[tokio::test]
async fn a_goal_that_only_the_last_reply_leaves_without_an_owner_keeps_its_first_ones() {
    let without_the_shop = || {
        let mut reply = good();
        reply["goals"].as_array_mut().expect("a list").remove(3);
        Ok(reply)
    };
    let last = Ok(json!({"goals": [nobody(SHOP)]}));
    let split = split_with(phases(), vec![without_the_shop(), without_the_shop(), last], true).await;
    assert!(!split.prompts[2].contains("to look at once more"));
    assert_eq!((split.owners(SHOP).as_str(), split.owners(LOST).as_str()), ("1", "12"));
    assert_eq!(split.reason(SHOP), None);
    let why = split.made.unproven_owners.as_deref().expect("it is said");
    let told = format!(
        "{}: only the last reply about the owners said that nobody owns it, so there was no second look",
        at(SHOP)
    );
    assert!(why.starts_with(&told), "{why}");
    assert!(!why.contains("The last fault"), "{why}");
}

/// Two goals keep their first owners, and each for its own reason.
#[tokio::test]
async fn goals_that_keep_their_first_owners_are_named_with_the_reason_of_each() {
    let only = |entry: Value| Ok(json!({"goals": [entry]}));
    let mut first = good();
    first["goals"].as_array_mut().expect("a list").drain(3..);
    let replies = vec![Ok(first), only(owned(PAGE, vec![])), only(nobody(SHOP))];
    let split = split_with(phases(), replies, true).await;
    assert_eq!((split.owners(SHOP).as_str(), split.owners(PAGE).as_str()), ("1", "1"));
    let why = split.made.unproven_owners.as_deref().expect("it is said");
    let of_page = format!(
        "{}: the call that decides who owns a goal gave no usable answer",
        at(PAGE)
    );
    let of_shop = format!("{}: only the last reply about the owners said", at(SHOP));
    assert!(why.contains(&of_page) && why.contains(&of_shop), "{why}");
    let fault = format!("The last fault: Goals without an entry in `goals`: {}.", at(PAGE));
    assert!(why.contains(&fault), "{why}");
}

/// A range that ends behind the last item is none, however long it is. The short one comes
/// first, so that a reader without the limit fails here and does not go through the other.
#[tokio::test]
async fn a_range_that_ends_behind_the_doc_names_no_item() {
    let count = plan_items(SEEDS).len();
    for last in [count + 1, usize::MAX] {
        let mut entry = owned(SEEN, vec![owner(LIST, &[], "")]);
        entry["owners"][0]["items"] = json!([format!("1-{last}")]);
        let answer = json!({"goals": [owned(SEEN, vec![owner(LIST, &[BAG], "")])]});
        let split = split_with(phases(), vec![Ok(with(SEEN, entry)), Ok(answer)], true).await;
        assert!(
            split.fault().contains(&format!("The entry of {}: ", at(SEEN))),
            "{last}"
        );
        assert_eq!(split.proof(1, SEEN), [at(BAG)]);
    }
    let mut entry = owned(SEEN, vec![owner(LIST, &[], "")]);
    entry["owners"][0]["items"] = json!([format!("1-{count}")]);
    let split = split_with(phases(), vec![Ok(with(SEEN, entry))], true).await;
    assert!(
        split.proof(1, SEEN).contains(&at(BAG)),
        "the last item is still in the doc"
    );
}

/// Without the final audit nobody else would look at it.
#[tokio::test]
async fn without_the_final_audit_each_goal_needs_an_owner() {
    let first = || Ok(with(SHOP, nobody(SHOP)));
    let split = split_with(phases(), vec![first(), first(), first()], false).await;
    assert!(split.systems[0].contains("Every goal and non-goal needs an owner here."));
    assert!(
        split
            .fault()
            .contains(&format!("The entry of {}: it needs an owner.", at(SHOP)))
    );
    assert_eq!(split.owners(SHOP), "1", "the owner of the reply about the phases");
    assert!(split.made.unproven_owners.is_some());
}

// ---------- What the reply about the phases said ----------

/// A goal that it put into the background, or among the criteria, gets its owner here.
#[tokio::test]
async fn the_call_replaces_whatever_the_first_reply_said() {
    let mut first = phases();
    let numbers = |texts: &[&str]| texts.iter().map(|text| at(text).to_string()).collect::<Vec<_>>();
    first["phases"][0]["plan_requirements"] = json!([{"items": numbers(&["is a CSV", SHOP, PAGE])}]);
    first["phases"][0]["plan_criteria"] = json!(numbers(&[SEEN, LOST]));
    let sundays = json!({"items": numbers(&[SUNDAYS]), "reason": "it is no work"});
    first["background"].as_array_mut().expect("a list").push(sundays);
    // Without a second reply about the phases.
    let split = split_with(
        first,
        vec![Ok(with(SEEN, owned(SEEN, vec![owner(LEND, &[TAKES], "")])))],
        true,
    )
    .await;
    assert_eq!((split.owners(SUNDAYS).as_str(), split.reason(SUNDAYS)), ("3", None));
    assert_eq!(split.owners(SEEN), "2");
    assert_eq!(
        split.numbers,
        [2],
        "no phase was written again for a goal in the background"
    );
    assert!(
        split
            .made
            .works
            .iter()
            .all(|work| !work.plan_criteria.contains(&at(SEEN)))
    );
    let criteria = &split.made.works[0].acceptance_criteria;
    assert!(
        criteria.iter().all(|c| !c.text.contains("what is there")),
        "{criteria:?}"
    );
}
