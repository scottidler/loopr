//! The replies of both runs of operator step 7 on 2026-12-27, once more through the
//! product: what each of them says about the goals, the non-goals and the decisions, and
//! which files its phases may change. The rest of a reply is filled in here.
//!
//! `tests/fixtures/replies.json` has the last reply of each of the 18 splits, and two about
//! `docs/plan/2026-11-28-lokr-ease-of-use.md` of the public repository `scottidler/lokr`
//! at `d26a8e5`. Of the briefs and the other parts, only the labels are left. The docs are public as well.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Mutex;

use decomposer::{DecomposerConfig, Decomposition, decompose, doc_sentences, read_doc};
use domain::{Plan, Work};
use llm::{LlmClient, LlmError, Message, ToolCall, ToolSchema, Usage};
use serde::Deserialize;
use serde_json::{Value, json};

use crate::doc::known::{CASES, Case};
use crate::doc::tries::{Ended, target_of};
use crate::doc::verdict::Judged;
use crate::doc::{Made, item_at};
use crate::offline::{asked_items, asked_phases};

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

/// Says the same again, whatever it is asked.
struct Insists<'a> {
    recorded: &'a Recorded,
    prompts: Mutex<Vec<String>>,
}

impl LlmClient for &Insists<'_> {
    async fn complete_with_tool(
        &self,
        _system: &str,
        user: &str,
        tool: ToolSchema,
        _model: Option<&str>,
    ) -> Result<(ToolCall, Usage), LlmError> {
        self.prompts.lock().unwrap().push(user.to_string());
        let call = ToolCall {
            tool_name: tool.name,
            input: self.recorded.reply(user),
        };
        Ok((call, Usage::default()))
    }

    async fn complete_free(&self, _: &str, _: &[Message], _: Option<&str>) -> Result<(String, Usage), LlmError> {
        unreachable!("the decomposer makes no such call")
    }

    fn model(&self) -> &str {
        "recorded"
    }
}

/// What the product makes of a reply that comes back unchanged, and what it asked.
async fn replay(case: &Case, recorded: &Recorded) -> (Made, Vec<String>) {
    let target = target_of(case).unwrap();
    let mut plan = Plan::new(case.doc.to_string());
    plan.doc = Some(read_doc(case.doc, case.repo).unwrap().source(case.repo));
    let llm = Insists {
        recorded,
        prompts: Mutex::default(),
    };
    let made = decompose(&plan, target.path(), &&llm, &DecomposerConfig::default()).await;
    let Decomposition { works, background } = made.unwrap_or_else(|e| panic!("{}: {e}", recorded.split));
    let prompts = llm.prompts.into_inner().unwrap();
    let errors = prompts
        .iter()
        .filter_map(|user| user.split_once("## Previous Attempt Failed"));
    let errors = errors.map(|(_, error)| error.rsplit_once("It was rejected:").unwrap().1.to_string());
    (Made { works, background }, errors.collect())
}

/// By the number of a goal, the phases that the question names: "- 14: only at Phase 5.
/// Also at Phase 0, Phase 1?".
fn asked_for(errors: &[String]) -> BTreeMap<usize, BTreeSet<String>> {
    let mut asked: BTreeMap<usize, BTreeSet<String>> = BTreeMap::new();
    for line in errors.iter().flat_map(|error| error.lines()) {
        let Some((goals, phases)) = line.trim().strip_prefix("- ").and_then(|l| l.split_once(": only at ")) else {
            continue;
        };
        let phases = phases.split_once(". Also at ").unwrap().1.trim_end_matches('?');
        let goals: Vec<Value> = goals.split(", ").map(Value::from).collect();
        for goal in numbers(&goals) {
            let known = asked.entry(goal).or_default();
            for phase in phases.split(", ") {
                assert!(
                    known.insert(phase.to_string()),
                    "{goal} is asked for twice: {errors:#?}"
                );
            }
        }
    }
    asked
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

#[tokio::test]
async fn each_shared_goal_that_was_missing_is_asked_for() {
    let mut lacked = Vec::new();
    let mut unnamed = Vec::new();
    for recorded in recorded().iter().filter(|recorded| recorded.doc != "lokr") {
        let split = recorded.split.as_str();
        let case = CASES.iter().find(|case| case.name == recorded.doc).unwrap();
        let (made, errors) = replay(case, recorded).await;
        assert!(errors.len() <= 2, "{split}: three calls are the most");
        let asked = asked_for(&errors);
        let missing = missing(case, &made.works);
        for (goal, phase) in &missing {
            let phases = asked
                .get(goal)
                .unwrap_or_else(|| panic!("{split}: nobody asked about {goal}"));
            if !phases.contains(*phase) {
                unnamed.push((split.to_string(), *goal, *phase));
            }
        }
        lacked.push((split.to_string(), missing.len()));
        // The same reply again is taken, and the judge sees what it still lacks.
        let judged = Judged::of(case, &Ended::Made(made));
        assert!(
            missing.is_empty() || matches!(judged, Judged::Failed(_)),
            "{split}: {judged:?}"
        );
    }
    let counts: Vec<(&str, usize)> = lacked.iter().map(|(split, count)| (split.as_str(), *count)).collect();
    assert_eq!(counts, LACKED);
    // Nothing in the doc or in that reply says that these two phases have to do with the
    // goal. It is asked about, with the phases that name its other bugs.
    let split = "first run, riki try 2".to_string();
    assert_eq!(unnamed, [(split.clone(), 21, "Phase 4"), (split, 22, "Phase 3")]);
}

/// How many phases lack a shared goal in each split, after the goals went where their
/// reasons say. "second run, claude try 1" had one more before that.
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

#[tokio::test]
async fn the_goals_of_the_lokr_doc_go_to_the_phases_that_their_reasons_name() {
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
    for recorded in &replies {
        let (made, errors) = replay(&case, recorded).await;
        // Decision 158 is the only one whose reason names no phase.
        let in_background = errors
            .iter()
            .filter_map(|error| error.split_once("in `background`, to look at once more: "));
        let in_background: Vec<&str> = in_background.filter_map(|(_, rest)| rest.split('.').next()).collect();
        assert_eq!(in_background, ["158"], "{errors:#?}");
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
}
