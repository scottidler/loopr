//! The replies of the first two runs of operator step 7 on 2026-12-27, once more through
//! the product: what each of them says about the goals, the non-goals and the decisions, and
//! which files its phases may change. The rest of a reply is filled in here. The calls about
//! the owners of the goals are younger than these runs, so they fail or are scripted.
//!
//! `tests/fixtures/replies.json` has the last reply of each of the 18 splits, and two about
//! `docs/plan/2026-11-28-lokr-ease-of-use.md` of the public repository `scottidler/lokr`
//! at `d26a8e5`. Of the briefs and the other parts, only the labels are left. The docs are public as well.

use std::collections::{BTreeSet, VecDeque};
use std::sync::Mutex;

use decomposer::{DecomposerConfig, Decomposition, decompose, doc_sentences, read_doc};
use domain::{Plan, Work};
use llm::{LlmClient, LlmError, Message, RetryableReason, ToolCall, ToolSchema, Usage};
use serde::Deserialize;
use serde_json::{Value, json};

use crate::doc::known::{CASES, Case};
use crate::doc::tries::target_of;
use crate::doc::{Made, item_at, score};
use crate::offline::{asked_items, asked_phases, owners_reply};

#[derive(Deserialize)]
struct Recorded {
    split: String,
    doc: String,
    phases: Vec<RecordedPhase>,
    background: Vec<Value>,
}

#[derive(Deserialize)]
struct RecordedPhase {
    phase: String,
    change: Vec<String>,
    #[serde(default)]
    labels: String,
    owns: Vec<Value>,
    #[serde(default)]
    criteria: Vec<String>,
}

fn recorded() -> Vec<Recorded> {
    serde_json::from_str(include_str!("../fixtures/replies.json")).unwrap()
}

fn numbers(entries: &[Value]) -> Vec<usize> {
    let ranges = entries.iter().filter_map(Value::as_str);
    let ranges = ranges.map(|range| range.split_once('-').unwrap_or((range, range)));
    let numbers = ranges.flat_map(|(first, last)| first.parse::<usize>().unwrap()..=last.parse().unwrap());
    numbers.collect()
}

impl Recorded {
    /// The answer to the first prompt. A path that the record does not have is an example,
    /// and an item that it does not have goes to the first phase.
    fn reply(&self, user: &str) -> Value {
        let lists = self.phases.iter().flat_map(|phase| &phase.owns).chain(&self.background);
        let lists = lists.map(|entry| numbers(entry["items"].as_array().unwrap()));
        let criteria = self.phases.iter().flat_map(|phase| &phase.criteria).cloned();
        let criteria = numbers(&criteria.map(Value::from).collect::<Vec<_>>());
        let known: BTreeSet<usize> = lists.flatten().chain(criteria).collect();
        let others = asked_items(user).into_iter().filter(|number| !known.contains(number));
        let others: Vec<String> = others.map(|number| number.to_string()).collect();
        let mut others = Some(json!({"items": others}));
        let phases = asked_phases(user).into_iter().zip(&self.phases);
        let phases = phases.map(|((heading, named), phase)| {
            assert_eq!(heading, phase.phase);
            let is_change = |path: &&String| {
                let is_it = |file: &String| file == *path || file.ends_with(&format!("/{path}"));
                phase.change.iter().any(is_it)
            };
            let changes = phase.change.iter().map(|path| json!({"path": path, "use": "change"}));
            let examples = named.iter().filter(|path| !is_change(path));
            let examples = examples.map(|path| json!({"path": path, "use": "example"}));
            json!({
                "phase": heading,
                "brief": format!("Build it. {}", phase.labels),
                "paths": changes.chain(examples).collect::<Vec<_>>(),
                "plan_requirements": phase.owns.iter().cloned().chain(others.take()).collect::<Vec<_>>(),
                "plan_criteria": phase.criteria,
            })
        });
        json!({"phases": phases.collect::<Vec<_>>(), "background": self.background})
    }
}

/// The headings of the phases that own a goal, by its number.
type OwnersOf<'a> = &'a (dyn Fn(usize) -> Vec<String> + Sync);

/// Says the same about the phases again, whatever it is asked. Without `owners`, each call
/// about the goals breaks off.
struct Insists<'a> {
    recorded: &'a Recorded,
    owners: Option<OwnersOf<'a>>,
    /// Those about the phases.
    prompts: Mutex<Vec<String>>,
}

impl LlmClient for &Insists<'_> {
    async fn complete_with_tool(
        &self,
        system: &str,
        user: &str,
        tool: ToolSchema,
        _model: Option<&str>,
    ) -> Result<(ToolCall, Usage), LlmError> {
        let input = match (tool.name.as_str(), self.owners) {
            ("submit_owners", Some(owners)) => owners_reply(system, user, owners),
            ("submit_owners", None) => {
                let reason = RetryableReason::Overloaded;
                return Err(LlmError::Retryable { reason });
            }
            _ => {
                self.prompts.lock().unwrap().push(user.to_string());
                self.recorded.reply(user)
            }
        };
        let tool_name = tool.name;
        Ok((ToolCall { tool_name, input }, Usage::default()))
    }

    async fn complete_free(&self, _: &str, _: &[Message], _: Option<&str>) -> Result<(String, Usage), LlmError> {
        unreachable!("the decomposer makes no such call")
    }

    fn model(&self) -> &str {
        "recorded"
    }
}

/// What the product makes of a reply that comes back unchanged, and what it asked about it.
async fn replay(case: &Case, recorded: &Recorded, owners: Option<OwnersOf<'_>>) -> (Made, Vec<String>) {
    let target = target_of(case).unwrap();
    let mut plan = Plan::new(case.doc.to_string());
    plan.doc = Some(read_doc(case.doc, case.repo).unwrap().source(case.repo));
    let llm = Insists {
        recorded,
        owners,
        prompts: Mutex::default(),
    };
    let made = decompose(&plan, target.path(), &&llm, &DecomposerConfig::default()).await;
    let made = made.unwrap_or_else(|e| panic!("{}: {e}", recorded.split));
    let Decomposition {
        works,
        background,
        unproven_owners,
    } = made;
    assert_eq!(unproven_owners.is_some(), owners.is_none(), "{}", recorded.split);
    let prompts = llm.prompts.into_inner().unwrap();
    let errors = prompts
        .iter()
        .filter_map(|user| user.split_once("## What is left to repair"));
    let errors = errors.map(|(_, error)| error.to_string());
    let made = Made {
        works,
        background,
        unproven_owners,
    };
    (made, errors.collect())
}

/// Which phases lack a goal that several of them share, by its number.
fn missing(case: &Case, works: &[Work]) -> Vec<(usize, &'static str)> {
    let items = decomposer::plan_items(case.doc);
    let mut missing = Vec::new();
    for goal in case.goals.iter().filter(|goal| goal.is_shared()) {
        let number = item_at(&items, goal.line).unwrap().number;
        let has_it = |phase: &str| {
            let mut works = works.iter().filter(|work| work.plan_requirements.contains(&number));
            works.any(|work| work.title.starts_with(&format!("{phase}:")))
        };
        missing.extend(
            goal.owners
                .iter()
                .filter(|phase| !has_it(phase))
                .map(|phase| (number, *phase)),
        );
    }
    missing
}

/// Eleven of these replies lack a shared goal at one of its phases. The call about the goals
/// is made after each of them, and what it says counts.
#[tokio::test]
async fn the_owners_of_a_goal_do_not_depend_on_the_reply_about_the_phases() {
    let mut lacked = Vec::new();
    for recorded in recorded().iter().filter(|recorded| recorded.doc != "lokr") {
        let split = recorded.split.as_str();
        let case = CASES.iter().find(|case| case.name == recorded.doc).unwrap();
        let (made, _) = replay(case, recorded, None).await;
        lacked.push((split.to_string(), missing(case, &made.works).len()));

        let items = decomposer::plan_items(case.doc);
        let expected = |number: usize| {
            let line = *items[number - 1].lines.start();
            let goal = case.goals.iter().find(|goal| goal.line == line);
            let owners = goal.into_iter().flat_map(|goal| goal.owners);
            let named = owners.map(|name| {
                let is_it = |phase: &&RecordedPhase| phase.phase.starts_with(&format!("{name}:"));
                recorded.phases.iter().find(is_it).unwrap().phase.clone()
            });
            named.collect()
        };
        let (made, _) = replay(case, recorded, Some(&expected)).await;
        assert_eq!(missing(case, &made.works), [], "{split}");
        let score = score(case, &made);
        assert_eq!(score.shared_goals, Vec::<String>::new(), "{split}");
        assert_eq!(score.other_goals, Vec::<String>::new(), "{split}");
    }
    let counts: Vec<(&str, usize)> = lacked.iter().map(|(split, count)| (split.as_str(), *count)).collect();
    assert_eq!(counts, LACKED);
}

/// How many phases lack a shared goal in each split without the call about the goals, after
/// they went where their reasons say. "second run, claude try 1" had one more before that.
const LACKED: [(&str, usize); 18] = [
    ("first run, claude try 1", 2),
    ("first run, claude try 2", 2),
    ("first run, claude try 3", 2),
    ("first run, riki try 1", 0),
    ("first run, riki try 2", 11),
    ("first run, riki try 3", 1),
    ("first run, second-brain try 1", 0),
    ("first run, second-brain try 2", 0),
    ("first run, second-brain try 3", 1),
    ("second run, claude try 1", 1),
    ("second run, claude try 2", 2),
    ("second run, claude try 3", 2),
    ("second run, riki try 1", 0),
    ("second run, riki try 2", 0),
    ("second run, riki try 3", 1),
    ("second run, second-brain try 1", 1),
    ("second run, second-brain try 2", 0),
    ("second run, second-brain try 3", 1),
];

/// The goals of a doc that nobody has judged, by their label, with the places of the phases
/// that the reasons of the model name.
const GOALS_OF_LOKR: [(&str, &[usize]); 9] = [
    ("G1 names", &[2]),
    ("G2 `lokr ls`", &[4]),
    ("G3 `lokr get`", &[5]),
    ("G4 honest", &[6]),
    ("G5 checkin", &[6]),
    ("G6 errors", &[3]),
    ("G7 local", &[3]),
    ("G9 locks", &[1]),
    ("G10 house", &[7, 8]),
];

/// The nine goals of `made` that were in the background are at the phases that build them.
fn assert_goals_of_lokr(recorded: &Recorded, doc: &str, made: &Made) {
    let sentences = doc_sentences(doc);
    for (goal, phases) in GOALS_OF_LOKR {
        let sentence = sentences.iter().find(|s| s.text.starts_with(goal)).unwrap();
        let (number, split) = (sentence.number, &recorded.split);
        let of_record = recorded
            .background
            .iter()
            .find(|entry| entry["items"] == json!([number.to_string()]));
        assert!(of_record.is_some(), "{split}: {goal} was in the background");
        assert!(
            !made.background.iter().any(|item| item.number == number),
            "{split}: {goal}"
        );
        let owners = made.works.iter().enumerate();
        let owners = owners.filter(|(_, work)| work.plan_requirements.contains(&number));
        let owners: Vec<usize> = owners.map(|(at, _)| at + 1).collect();
        assert_eq!(owners, phases, "{split}: {goal}");
        // No request for a file can serve it: it is no task of the phase.
        assert!(sentence.is_rule, "{goal}");
    }
}

/// Without a usable answer about the goals, the reasons of the first reply are followed.
/// With one, it decides, and here it is scripted: no model has answered it for this doc.
#[tokio::test]
async fn the_goals_of_the_lokr_doc_reach_the_phases_that_build_them() {
    let (doc, files) = (
        include_str!("../fixtures/lokr.md"),
        include_str!("../fixtures/lokr.txt"),
    );
    let case = Case::without_a_list("lokr".into(), "scottidler/lokr".into(), doc.into(), files.into());
    let replies: Vec<Recorded> = recorded()
        .into_iter()
        .filter(|recorded| recorded.doc == "lokr")
        .collect();
    assert_eq!(replies.len(), 2);
    let sentences = doc_sentences(doc);
    for recorded in &replies {
        let (made, errors) = replay(&case, recorded, None).await;
        // Decision 158 is the only one whose reason names no phase.
        let in_background = errors
            .iter()
            .filter_map(|error| error.split_once("in `background`, to look at once more: "));
        let in_background: Vec<&str> = in_background.filter_map(|(_, rest)| rest.split('.').next()).collect();
        assert_eq!(in_background, ["158"], "{errors:#?}");
        assert_goals_of_lokr(recorded, doc, &made);

        let scripted = |number: usize| {
            let text = &sentences.iter().find(|s| s.number == number).unwrap().text;
            let known = GOALS_OF_LOKR.iter().find(|(goal, _)| text.starts_with(goal));
            let places = known.into_iter().flat_map(|(_, places)| *places);
            places.map(|at| recorded.phases[at - 1].phase.clone()).collect()
        };
        let (made, _) = replay(&case, recorded, Some(&scripted)).await;
        assert_goals_of_lokr(recorded, doc, &made);
        let proved = made.works.iter().flat_map(|work| &work.rule_items);
        assert_eq!(proved.count(), 10, "G10 has two owners");
    }
}

/// A split of the fourth run that was refused, with its three replies about the phases.
#[derive(Deserialize)]
struct Refused {
    split: String,
    doc: String,
    replies: Vec<Value>,
}

/// Gives the replies one after the other. The calls about the goals break off.
struct OneByOne {
    replies: Mutex<VecDeque<Value>>,
    prompts: Mutex<Vec<String>>,
}

impl LlmClient for OneByOne {
    async fn complete_with_tool(
        &self,
        _: &str,
        user: &str,
        tool: ToolSchema,
        _: Option<&str>,
    ) -> Result<(ToolCall, Usage), LlmError> {
        if tool.name == "submit_owners" {
            let reason = RetryableReason::Overloaded;
            return Err(LlmError::Retryable { reason });
        }
        self.prompts.lock().unwrap().push(user.to_string());
        let input = self.replies.lock().unwrap().pop_front().expect("one call too many");
        let tool_name = tool.name;
        Ok((ToolCall { tool_name, input }, Usage::default()))
    }

    async fn complete_free(&self, _: &str, _: &[Message], _: Option<&str>) -> Result<(String, Usage), LlmError> {
        unreachable!("the decomposer makes no such call")
    }

    fn model(&self) -> &str {
        "recorded"
    }
}

/// `tests/fixtures/refused.json` has both. Of the briefs and the parts only a word is
/// left. Of the reply that nobody could read, it has the phase with the fault. `replies`
/// are the ones that the model gives, counted from 1.
async fn refused_split(doc: &str, replies: &[usize]) -> (Decomposition, Vec<String>) {
    let recorded: Vec<Refused> = serde_json::from_str(include_str!("../fixtures/refused.json")).unwrap();
    let split = recorded.into_iter().find(|split| split.doc == doc).unwrap();
    let case = CASES.iter().find(|case| case.name == split.doc).unwrap();
    let target = target_of(case).unwrap();
    let mut plan = Plan::new(case.doc.to_string());
    plan.doc = Some(read_doc(case.doc, case.repo).unwrap().source(case.repo));
    let llm = OneByOne {
        replies: Mutex::new(replies.iter().map(|at| split.replies[at - 1].clone()).collect()),
        prompts: Mutex::default(),
    };
    let made = decompose(&plan, target.path(), &llm, &DecomposerConfig::default()).await;
    let made = made.unwrap_or_else(|e| panic!("{}: {e}", split.split));
    (made, llm.prompts.into_inner().unwrap())
}

/// The third reply was refused for "settings.json", which it had sorted in full as well.
#[tokio::test]
async fn the_split_of_claude_that_was_refused_is_accepted() {
    let (made, prompts) = refused_split("claude", &[1, 2, 3]).await;
    assert_eq!(made.works.len(), 6);
    assert_eq!(prompts.len(), 3);
    assert!(
        prompts[1].contains("its text cannot be read: expected `,` or `}`"),
        "{}",
        prompts[1]
    );
    assert!(prompts[2].contains("What is left to repair") && prompts[2].contains("`SKILL.md`"));
    let hook = &made.works[4];
    assert_eq!(
        hook.files,
        ["HOME/.claude/hooks/block-draft-pr.sh", "HOME/.claude/settings.json"]
    );

    // Its last reply alone has no fault in its paths, and one decision to look at again.
    let (made, prompts) = refused_split("claude", &[3, 3]).await;
    let (_, faults) = prompts[1].split_once("What is left to repair").unwrap();
    assert!(
        faults.contains("look at once more: 95.") && !faults.contains("settings.json"),
        "{faults}"
    );
    assert_eq!(made.works[4].files, hook.files);
}

/// It was refused three times for one drawing, whose reason names the phase that builds it.
#[tokio::test]
async fn the_split_of_riki_that_was_refused_is_accepted_after_one_repair() {
    let (made, prompts) = refused_split("riki", &[1, 2]).await;
    assert_eq!(made.works.len(), 12);
    assert_eq!(prompts.len(), 2);
    for fault in [
        "entry: 21-23, 69.",
        "look at once more: 152.",
        "builds what they show: 30.",
    ] {
        assert!(prompts[1].contains(fault), "{fault} in {}", prompts[1]);
    }
    let owners = made.works.iter().filter(|work| work.plan_requirements.contains(&30));
    let owners: Vec<&str> = owners.map(|work| work.title.as_str()).collect();
    assert_eq!(owners, ["Phase 4: Error bodies"]);
}
