//! The offline twin: a scripted model answers what the product asks, from the list of
//! expected files, and the judge has to see each thing that a reply gets wrong.

use std::path::Path;
use std::process::Command;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use decomposer::{ItemKind, PlanItem, plan_items};
use llm::{LlmClient, LlmConfig, LlmError, Message, RetryableReason, ToolCall, ToolSchema, Usage};
use serde_json::{Value, json};
use tempfile::TempDir;
use tools::env::scrubbed;

use crate::budget;
use crate::doc::known::{CASES, Case};
use crate::doc::others;
use crate::doc::report::{reasons, report, summary};
use crate::doc::tries::{Ended, Run, State, Try, target_of};
use crate::doc::verdict::{Judged, Outcome, TRIES, outcome};
use crate::doc::{Score, faults_of, item_at, score};
use crate::paid::Budget;

const RIKI: usize = 0;
const SECOND_BRAIN: usize = 1;
const CLAUDE: usize = 2;
const MODEL: &str = "claude-sonnet-4-6";
const LONGEST_REPLY: u32 = 20_000;

/// $0.06 for a call: $3 for a million tokens of input, $15 for output.
const USAGE: (u64, u64) = (10_000, 2_000);

type Twist = Box<dyn Fn(usize, &Case, Value) -> Result<Value, LlmError> + Send + Sync>;

pub struct Scripted {
    /// Counts over all clones of the counter.
    calls: Arc<AtomicUsize>,
    twist: Twist,
    /// The last reply about the phases, with the entries of its repairs.
    phases: Mutex<Value>,
}

/// A model that answers as the list wants it, apart from what `twist` does with the reply
/// about the phases in call `n`, counted from 1. Asked about the goals, it says the same.
fn model(twist: impl Fn(usize, &Case, Value) -> Result<Value, LlmError> + Send + Sync + 'static) -> Scripted {
    Scripted {
        calls: Arc::default(),
        twist: Box::new(twist),
        phases: Mutex::default(),
    }
}

pub fn good_model() -> Scripted {
    model(|_, _, reply| Ok(reply))
}

impl LlmClient for Scripted {
    async fn complete_with_tool(
        &self,
        system: &str,
        user: &str,
        tool: ToolSchema,
        _model: Option<&str>,
    ) -> Result<(ToolCall, Usage), LlmError> {
        let number = self.calls.fetch_add(1, Ordering::SeqCst) + 1;
        let input = if tool.name == "submit_owners" {
            same_owners(system, user, &self.phases.lock().unwrap())
        } else {
            let title = |case: &&Case| user.contains(case.doc.lines().next().unwrap());
            let case = CASES.iter().find(title).unwrap();
            let input = (self.twist)(number, case, expected_reply(case, user))?;
            let mut said = self.phases.lock().unwrap();
            match (
                said["phases"].as_array_mut(),
                user.contains("## What is left to repair"),
            ) {
                (Some(said), true) => said.extend(input["phases"].as_array().unwrap().clone()),
                _ => *said = input.clone(),
            }
            input
        };
        let usage = Usage {
            input_tokens: USAGE.0,
            output_tokens: USAGE.1,
            ..Usage::default()
        };
        let call = ToolCall {
            tool_name: tool.name,
            input,
        };
        Ok((call, usage))
    }

    async fn complete_free(
        &self,
        _system: &str,
        _messages: &[Message],
        _model: Option<&str>,
    ) -> Result<(String, Usage), LlmError> {
        unreachable!("the decomposer makes no such call")
    }

    fn model(&self) -> &str {
        MODEL
    }
}

/// The phases with the paths that the prompt lists for them.
pub fn asked_phases(user: &str) -> Vec<(String, Vec<String>)> {
    let list = user
        .split_once("## Phases to fill")
        .or_else(|| user.split_once("## The phases of the doc"));
    let list = list.unwrap().1;
    let list = list.split("\n## ").next().unwrap();
    let mut phases: Vec<(String, Vec<String>)> = Vec::new();
    for line in list.lines() {
        if let Some(paths) = line.strip_prefix("  - paths: ") {
            let paths = paths.split(", ").map(|path| path.trim_matches('`').to_string());
            phases.last_mut().unwrap().1 = paths.collect();
        } else if let Some(heading) = line.strip_prefix("- ") {
            phases.push((heading.to_string(), Vec::new()));
        }
    }
    phases
}

pub fn asked_items(user: &str) -> Vec<usize> {
    let Some((_, list)) = user.split_once("Numbered items for you to assign:") else {
        return Vec::new();
    };
    let ranges = list.lines().next().unwrap().split(',').map(str::trim);
    let ranges = ranges.map(|range| range.split_once('-').unwrap_or((range, range)));
    ranges
        .flat_map(|(from, to)| from.parse::<usize>().unwrap()..=to.parse().unwrap())
        .collect()
}

fn number_in(line: &str) -> Option<usize> {
    let line = line.trim_start();
    let line = line.strip_prefix("- ").unwrap_or(line);
    line.strip_prefix('[')?.split_once(']')?.0.parse().ok()
}

/// A reply about the owners of the goals. `owners` says for a goal which phases have it, by
/// their heading. Each one names the first item that the doc in `system` has below it.
pub fn owners_reply(system: &str, user: &str, owners: impl Fn(usize) -> Vec<String>) -> Value {
    let first_item = |heading: &str| {
        let mut lines = system.lines();
        let is_it = |line: &str| line.starts_with('#') && line.trim_start_matches('#').trim() == heading;
        lines.find(|line| is_it(line)).unwrap();
        lines.find_map(number_in).unwrap()
    };
    let (_, goals) = user.split_once("## Goals and non-goals to decide\n").unwrap();
    let goals = goals.split("\n## ").next().unwrap().lines().filter_map(number_in);
    let goals = goals.map(|goal| {
        let owners = owners(goal).into_iter().map(|heading| {
            let item = first_item(&heading);
            json!({"phase": heading, "items": [item.to_string()], "part": "what it does for it"})
        });
        let owners: Vec<Value> = owners.collect();
        json!({"goal": goal.to_string(), "needs": ["a line"], "owners": owners, "reason": "it is done"})
    });
    json!({"goals": goals.collect::<Vec<_>>()})
}

/// The owners that `phases`, a reply about the phases, names.
fn same_owners(system: &str, user: &str, phases: &Value) -> Value {
    owners_reply(system, user, |goal| {
        let is_it = |entry: &Value| entry["items"].as_array().unwrap().contains(&json!(goal.to_string()));
        let owns = |phase: &&Value| {
            let of_goal = |list: &str| phase[list].as_array().into_iter().flatten();
            of_goal("plan_requirements").any(is_it) || of_goal("plan_criteria").any(|n| *n == json!(goal.to_string()))
        };
        let phases = phases["phases"].as_array().unwrap().iter().filter(owns);
        phases
            .map(|phase| phase["phase"].as_str().unwrap().to_string())
            .collect()
    })
}

/// Every expected file is to change, every other path of the prompt is to read, and each
/// goal is at its phases. Acceptance criteria are background, and the first phase gets the
/// rest.
fn expected_reply(case: &Case, user: &str) -> Value {
    let items = plan_items(case.doc);
    let owners_of = |item: &PlanItem| {
        let line = *item.lines.start();
        let goal = case.goals.iter().find(|goal| goal.line == line);
        goal.map(|goal| goal.owners).filter(|owners| !owners.is_empty())
    };
    let is_criterion = |item: &PlanItem| item.headings.iter().any(|h| h.text == "Acceptance Criteria");
    let asked = asked_items(user);
    let mut phases = Vec::new();
    for ((heading, named), phase) in asked_phases(user).into_iter().zip(case.phases) {
        let one_each = phase.one_of.iter().map(|one| one.files[0].to_string());
        let mut paths: Vec<String> = phase.change.iter().map(|(path, _)| path.to_string()).collect();
        paths.extend(one_each);
        // The doc can leave out the first folders, and a reply cannot.
        let in_full = |path: &String| -> String {
            let end = format!("/{path}");
            let known = case.files().find(|file| *file == path);
            let known = known.or_else(|| case.files().find(|file| file.ends_with(&end)));
            known.map_or(path.clone(), str::to_string)
        };
        let is_expected = |path: &String| {
            let end = format!("/{path}");
            paths.iter().any(|known| known == path || known.ends_with(&end))
        };
        let read: Vec<Value> = named
            .iter()
            .filter(|path| !is_expected(path))
            .map(|path| json!({"path": in_full(path), "use": "read"}))
            .collect();
        let mut sorted: Vec<Value> = paths.iter().map(|p| json!({"path": p, "use": "change"})).collect();
        sorted.extend(read);
        let mut requirements = Vec::new();
        for number in &asked {
            let item = &items[number - 1];
            let part = format!("what {} does for it", phase.name);
            match owners_of(item) {
                Some(owners) if owners.contains(&phase.name) => {
                    requirements.push(json!({"items": [number.to_string()], "part": part}));
                }
                None if phases.is_empty() && !is_criterion(item) => {
                    requirements.push(json!({"items": [number.to_string()]}));
                }
                _ => {}
            }
        }
        phases.push(json!({
            "phase": heading,
            "brief": format!("Start with {}.", phase.change[0].0),
            "paths": sorted,
            "plan_requirements": requirements,
        }));
    }
    let criteria = asked.iter().filter(|number| is_criterion(&items[**number - 1]));
    let criteria: Vec<String> = criteria.map(ToString::to_string).collect();
    json!({"phases": phases, "background": [{"items": criteria, "reason": "it needs several phases"}]})
}

pub fn own_state() -> State {
    let config = LlmConfig::default();
    State::now(&config.model, config.max_tokens, Path::new("/no/such/folder")).unwrap()
}

/// A run in a folder of its own, and `dollars` for it.
fn begin(results: &Path, cases: &'static [Case], dollars: Option<&str>) -> (Run, Arc<Budget>) {
    let run = Run {
        cases,
        tries: TRIES,
        results: results.to_path_buf(),
        state: own_state(),
    };
    let budget = run.budget(budget(dollars, LONGEST_REPLY).unwrap()).unwrap();
    (run, budget)
}

/// The first try of a case with the reply of `twist`.
async fn first_try(case: usize, twist: impl Fn(Value) -> Value + Send + Sync + 'static) -> Try {
    let results = TempDir::new().unwrap();
    let (run, budget) = begin(results.path(), &CASES[case..=case], None);
    let model = model(move |_, _, reply| Ok(twist(reply)));
    let calls = Arc::clone(&model.calls);
    run.go(model, &budget, |_, _| {}).await.unwrap();
    assert!(calls.load(Ordering::SeqCst) >= TRIES as usize);
    run.saved().unwrap().remove(0)
}

async fn scored(case: usize, twist: impl Fn(Value) -> Value + Send + Sync + 'static) -> Score {
    let tried = first_try(case, twist).await;
    match &tried.ended {
        Ended::Made(made) => score(&CASES[case], made),
        other => panic!("{other:?}"),
    }
}

fn phase(reply: &mut Value, number: usize) -> &mut Value {
    &mut reply["phases"][number]
}

fn paths(phase: &mut Value) -> &mut Vec<Value> {
    phase["paths"].as_array_mut().unwrap()
}

/// Sorts `path` of a phase anew.
fn sort(phase: &mut Value, path: &str, purpose: &str) {
    paths(phase).retain(|entry| entry["path"] != path);
    paths(phase).push(json!({"path": path, "use": purpose}));
}

/// The number of the goal in this line of the doc.
fn goal(case: usize, line: usize) -> String {
    let items = plan_items(CASES[case].doc);
    item_at(&items, line).unwrap().number.to_string()
}

fn give(phase: &mut Value, item: &str) {
    let requirements = phase["plan_requirements"].as_array_mut().unwrap();
    requirements.push(json!({"items": [item], "part": "a part of it"}));
}

fn take(phase: &mut Value, item: &str) {
    let requirements = phase["plan_requirements"].as_array_mut().unwrap();
    requirements.retain(|entry| entry["items"] != json!([item]));
}

fn overloaded() -> LlmError {
    LlmError::Retryable {
        reason: RetryableReason::Overloaded,
    }
}

#[test]
fn the_expected_files_fit_the_docs() {
    for case in CASES {
        assert_eq!(faults_of(case), Vec::<String>::new(), "{}", case.name);
        let phases = case.phases.iter();
        let expected: usize = phases.map(|phase| phase.change.len() + phase.one_of.len()).sum();
        println!("{}: {} phases, {expected} expected files", case.name, case.phases.len());
        assert!(case.goals.iter().any(|goal| goal.is_shared()), "{}", case.name);
    }
    let items = plan_items(CASES[RIKI].doc);
    assert_eq!(item_at(&items, 49).unwrap().kind, ItemKind::Entry);
}

/// One call about the phases, and one about the owners of the goals.
#[tokio::test]
async fn nine_good_tries_pass_with_two_calls_each() {
    let results = TempDir::new().unwrap();
    let (run, budget) = begin(results.path(), CASES, None);
    let model = good_model();
    let calls = Arc::clone(&model.calls);
    let mut order = Vec::new();
    let went = run.go(model, &budget, |case, tried| {
        order.push(format!("{} {}", case.name, tried.number))
    });
    went.await.unwrap();
    assert_eq!(calls.load(Ordering::SeqCst), 18);
    assert_eq!(order[..4], ["riki 1", "second-brain 1", "claude 1", "riki 2"]);
    let tries = run.saved().unwrap();
    for tried in &tries {
        let case = CASES.iter().find(|case| case.name == tried.case).unwrap();
        let Ended::Made(made) = &tried.ended else {
            panic!("{tried:?}");
        };
        assert_eq!(reasons(&tried.calls), ["the owners of the goals"]);
        assert_eq!(tried.calls[1].tool, "submit_owners");
        assert_eq!(made.unproven_owners, None);
        let score = score(case, made);
        assert_eq!(score.failures(), Vec::<String>::new());
        assert_eq!(score.not_allowed, Vec::<String>::new());
        assert_eq!(score.should_stay, Vec::<String>::new());
        assert_eq!(score.other_goals, Vec::<String>::new());
    }
    assert_eq!(summary(CASES, &tries, LONGEST_REPLY).1, Outcome::Pass);
    assert!(
        (budget.spent_dollars() - 1.08).abs() < 1e-9,
        "{}",
        budget.spent_dollars()
    );
}

/// "Phase 1" is no beginning of "Phase 10: ...", and the order of the Works says nothing.
#[tokio::test]
async fn each_work_is_found_by_its_title() {
    let tried = first_try(RIKI, |reply| reply).await;
    let Ended::Made(mut made) = tried.ended else {
        panic!("{tried:?}");
    };
    made.works.reverse();
    assert_eq!(score(&CASES[RIKI], &made).failures(), Vec::<String>::new());
    made.works.pop();
    let failures = score(&CASES[RIKI], &made).failures();
    assert_eq!(failures[0], "Phase 1: it has no Work");
    assert_eq!(failures.len(), 2, "its shared goal has one owner less: {failures:#?}");
}

#[tokio::test]
async fn an_expected_file_that_may_only_be_read_is_counted_and_fails_nothing() {
    let tried = first_try(RIKI, |mut reply| {
        sort(phase(&mut reply, 2), "Cargo.lock", "read");
        sort(phase(&mut reply, 2), "core/src/store.rs", "read");
        sort(phase(&mut reply, 5), "editor/test/typing.test.ts", "example");
        reply
    });
    let tried = tried.await;
    let Ended::Made(made) = &tried.ended else {
        panic!("{tried:?}");
    };
    let score = score(&CASES[RIKI], made);
    assert_eq!(score.missing_files, [("Phase 3", 2), ("Phase 6", 1)]);
    assert!(
        score
            .not_allowed
            .iter()
            .any(|line| line.starts_with("Phase 3: Cargo.lock (")),
        "{score:#?}"
    );
    assert_eq!(Judged::of(&CASES[RIKI], &tried.ended), Judged::Passed);
    let (text, _) = summary(&CASES[RIKI..=RIKI], &[tried], LONGEST_REPLY);
    let counts = "riki try 1: PASSED, 3 files not allowed (Phase 3: 2, Phase 6: 1), 0 phases without a Work, 0 shared";
    assert!(text.contains(counts), "{text}");
}

#[tokio::test]
async fn a_phase_without_a_work_fails_whatever_the_goals_say() {
    let Ended::Made(mut made) = first_try(RIKI, |reply| reply).await.ended else {
        panic!("a good reply");
    };
    let gone = made
        .works
        .iter()
        .position(|work| work.title.starts_with("Phase 4:"))
        .unwrap();
    let work = made.works.remove(gone);
    let bugs: usize = goal(RIKI, 49).parse().unwrap();
    assert!(work.plan_requirements.contains(&bugs));
    let failures = score(&CASES[RIKI], &made).failures();
    assert_eq!(failures[0], "Phase 4: it has no Work");
    let mut case_without_goals =
        Case::without_a_list(String::new(), String::new(), CASES[RIKI].doc.into(), String::new());
    case_without_goals.phases = CASES[RIKI].phases;
    let judged = Judged::of(&case_without_goals, &Ended::Made(made));
    assert_eq!(judged, Judged::Failed(vec!["Phase 4: it has no Work".to_string()]));
}

#[tokio::test]
async fn a_folder_allows_what_is_in_it_only_with_a_slash_at_its_end() {
    let with = |folder: &'static str| {
        move |mut reply: Value| {
            let phase = phase(&mut reply, 0);
            paths(phase).retain(|entry| !entry["path"].as_str().unwrap().contains("fixtures/canonical/"));
            sort(phase, folder, "change");
            reply
        }
    };
    let score = scored(RIKI, with("editor/fixtures/canonical/")).await;
    assert_eq!(score.not_allowed, Vec::<String>::new());
    // The product refuses it before the judge sees it.
    let tried = first_try(RIKI, with("editor/fixtures/canonical")).await;
    assert!(
        matches!(&tried.ended, Ended::Rejected(why) if why.contains("it is a folder")),
        "{:?}",
        tried.ended
    );
}

#[tokio::test]
async fn a_phase_that_can_write_no_test_is_counted() {
    let score = scored(RIKI, |mut reply| {
        sort(phase(&mut reply, 5), "editor/test/typing.test.ts", "example");
        reply
    });
    let failures = score.await.not_allowed;
    assert_eq!(failures.len(), 1, "{failures:#?}");
    assert!(
        failures[0].starts_with("Phase 6: one of editor/test/typing.test.ts, editor/test/serialize.test.ts ("),
        "{failures:?}"
    );
}

#[tokio::test]
async fn a_file_that_should_stay_is_reported_and_fails_nothing() {
    let score = scored(SECOND_BRAIN, |mut reply| {
        sort(phase(&mut reply, 0), "borg/src/youtube/engine/stub.rs", "change");
        reply
    });
    let score = score.await;
    assert_eq!(score.should_stay.len(), 1, "{score:#?}");
    assert!(score.should_stay[0].starts_with("Phase 1: borg/src/youtube/engine/stub.rs ("));
    assert_eq!(score.failures(), Vec::<String>::new());
    // The commit of Phase 1 changed four more files, and the doc names none of them.
    let first = score.also_built.iter().filter(|line| line.starts_with("Phase 1: "));
    assert_eq!(first.count(), 4, "{:#?}", score.also_built);
}

#[tokio::test]
async fn a_shared_goal_without_one_of_its_phases_fails() {
    let bugs = goal(RIKI, 49);
    let score = scored(RIKI, move |mut reply| {
        take(phase(&mut reply, 6), &bugs);
        reply
    });
    let failures = score.await.failures();
    assert_eq!(failures.len(), 1, "{failures:#?}");
    assert!(failures[0].contains("is not at Phase 7 ("), "{failures:?}");
}

/// Loopr tells every phase, so neither the model nor its owners can lose one.
#[tokio::test]
async fn a_work_that_lacks_a_non_goal_fails_and_its_owners_are_only_reported() {
    let non_goal = goal(SECOND_BRAIN, 47);
    let scored = scored(SECOND_BRAIN, move |mut reply| {
        take(phase(&mut reply, 2), &non_goal);
        reply
    })
    .await;
    assert_eq!(scored.failures(), Vec::<String>::new());
    assert!(
        scored.other_goals.iter().any(|line| line.contains("not at Phase 3")),
        "{scored:?}"
    );

    for (number, case) in CASES.iter().enumerate() {
        let tried = first_try(number, |reply| reply).await;
        let Ended::Made(mut made) = tried.ended else {
            panic!("{}: {:?}", case.name, tried.ended)
        };
        assert_eq!(score(case, &made).untold_non_goals, Vec::<String>::new());
        let last = made.works.last_mut().unwrap();
        let brief = last.brief.take().unwrap();
        last.brief = Some(
            brief
                .split("### Non-goals of the whole plan")
                .next()
                .unwrap()
                .to_string(),
        );
        let failures = score(case, &made).failures();
        assert!(!failures.is_empty(), "{}", case.name);
        let title = &made.works.last().unwrap().title;
        assert!(
            failures.iter().all(|line| line.starts_with(title.as_str())),
            "{failures:?}"
        );
    }
}

#[tokio::test]
async fn a_shared_goal_at_a_phase_that_has_nothing_to_do_with_it_fails() {
    let (bugs, gaps) = (goal(RIKI, 49), goal(RIKI, 50));
    let score = scored(RIKI, move |mut reply| {
        give(phase(&mut reply, 9), &bugs);
        // The list allows this one: Phase 1 adds fixtures for one of the bugs.
        give(phase(&mut reply, 0), &bugs);
        give(phase(&mut reply, 11), &gaps);
        reply
    });
    let failures = score.await.failures();
    assert_eq!(failures.len(), 2, "{failures:#?}");
    assert!(failures[0].contains("is wrongly at Phase 10 ("), "{failures:?}");
    assert!(failures[1].contains("is wrongly at Phase 12 ("), "{failures:?}");
}

#[tokio::test]
async fn a_goal_of_one_phase_at_another_one_is_only_reported() {
    let vendored = goal(CLAUDE, 32);
    let score = scored(CLAUDE, move |mut reply| {
        take(phase(&mut reply, 1), &vendored);
        give(phase(&mut reply, 2), &vendored);
        reply
    });
    let score = score.await;
    assert_eq!(score.other_goals.len(), 2, "{score:#?}");
    assert!(score.other_goals[0].contains("is not at Phase 1 ("));
    assert!(score.other_goals[1].contains("is wrongly at Phase 2 ("));
    assert_eq!(score.failures(), Vec::<String>::new());
}

#[tokio::test]
async fn a_criterion_that_no_work_checks_is_reported() {
    let score = scored(SECOND_BRAIN, |reply| reply).await;
    let criteria = score.open.criteria;
    assert_eq!(criteria.len(), 5, "{criteria:#?}");
    assert!(criteria[0].contains("--test force_updates_in_place` exits 0"));
    assert!(criteria[0].ends_with("(it needs several phases)"));
    assert_eq!(score.open.goals, Vec::<String>::new());
}

/// What a try of `case` made, with the files of the phase `number` as `files`.
async fn with_files(case: usize, number: usize, files: &[&str]) -> Score {
    let tried = first_try(case, |reply| reply).await;
    let Ended::Made(mut made) = tried.ended else {
        panic!("{tried:?}");
    };
    made.works[number].files = files.iter().map(ToString::to_string).collect();
    score(&CASES[case], &made)
}

/// The help text and the label are in two files, and no other file below `sb/src/` has them.
#[tokio::test]
async fn an_unrelated_file_in_the_same_folder_is_not_enough() {
    let others = [
        "borg/tests/force_updates_in_place.rs",
        "borg/AGENTS.md",
        "docs/design/2026-08-15-harvest-note-identity-trace-keyed-replace.md",
    ];
    let unrelated = [&others[..], &["sb/src/cli/checks/cpu.rs"]].concat();
    let failures = with_files(SECOND_BRAIN, 3, &unrelated).await.not_allowed;
    assert_eq!(failures.len(), 2, "{failures:#?}");
    assert!(
        failures[0].starts_with("Phase 4: sb/src/cli/borg/args.rs ("),
        "{failures:?}"
    );
    assert!(
        failures[1].starts_with("Phase 4: sb/src/cli/borg/render.rs ("),
        "{failures:?}"
    );
    let folder = [&others[..], &["sb/src/cli/borg/"]].concat();
    assert_eq!(
        with_files(SECOND_BRAIN, 3, &folder).await.not_allowed,
        Vec::<String>::new()
    );
}

#[tokio::test]
async fn a_test_that_can_be_written_is_a_known_one_or_a_new_one_in_its_folder() {
    let sources = ["editor/src/setup.ts", "server/assets/editor.js"];
    for (file, is_enough) in [
        ("editor/test/typing.test.ts", true),
        ("editor/test/serialize.test.ts", true),
        ("editor/test/heading.test.ts", true),
        ("editor/test/", true),
        // It is there, and is about something else.
        ("editor/test/api.test.ts", false),
        // The runner takes no such file, and a file has nothing in it.
        ("editor/test/new.md", false),
        ("editor/test/dom.ts/new.test.ts", false),
        ("editor/src/new.test.ts", false),
    ] {
        let files = [&sources[..], &[file]].concat();
        let failures = with_files(RIKI, 5, &files).await.not_allowed;
        assert_eq!(failures.is_empty(), is_enough, "{file}: {failures:#?}");
    }
}

/// As criteria the goal has no parts, so each phase would have to build all of it.
#[tokio::test]
async fn a_shared_goal_as_a_criterion_fails() {
    let doubled = goal(CLAUDE, 30);
    let number: usize = doubled.parse().unwrap();
    let as_criterion = move |mut reply: Value| {
        for at in [1, 5] {
            let phase = phase(&mut reply, at);
            take(phase, &doubled);
            phase["plan_criteria"] = json!([doubled]);
        }
        reply
    };
    let tried = first_try(CLAUDE, as_criterion).await;
    assert!(
        matches!(&tried.ended, Ended::Rejected(why) if why.contains("with a `part` for each")),
        "{:?}",
        tried.ended
    );

    // The judge does not count it either, whatever the product lets through.
    let Ended::Made(mut made) = first_try(CLAUDE, |reply| reply).await.ended else {
        panic!("a good reply");
    };
    for at in [1, 5] {
        made.works[at].plan_requirements.retain(|item| *item != number);
        made.works[at].plan_criteria.push(number);
    }
    let failures = score(&CASES[CLAUDE], &made).failures();
    assert_eq!(failures.len(), 1, "{failures:#?}");
    assert!(failures[0].contains("is not at Phase 1, Phase 5 ("), "{failures:?}");
}

/// The first reply leaves out a file that the phase names, and the second one repairs it.
#[tokio::test]
async fn a_retry_is_one_try_with_its_reason() {
    let results = TempDir::new().unwrap();
    let (run, budget) = begin(results.path(), &CASES[..1], None);
    let model = model(|call, _, mut reply| {
        if call == 1 {
            paths(phase(&mut reply, 6)).retain(|entry| entry["path"] != "editor/test/linkbox.test.ts");
        }
        Ok(reply)
    });
    run.go(model, &budget, |_, _| {}).await.unwrap();
    let tries = run.saved().unwrap();
    assert_eq!(tries.iter().map(|t| t.calls.len()).collect::<Vec<_>>(), [3, 2, 2]);
    let [reason, _] = &reasons(&tries[0].calls)[..] else {
        panic!("one retry, and the goals");
    };
    assert!(reason.contains("editor/test/linkbox.test.ts"), "{reason}");
    assert!(!reason.contains("Keep what is right"), "{reason}");
    assert_eq!(Judged::of(&CASES[0], &tries[0].ended), Judged::Passed);
    let call = &tries[0].calls[0];
    assert!(call.system.contains("\n    core/src/move_page.rs\n"), "{}", call.system);
    assert!(call.user.contains("Fix B1-B6, each with"), "{}", call.user);

    let text = report(&CASES[0], &tries[0], LONGEST_REPLY);
    for expected in [
        "=== riki try 1: 3 calls, ",
        "$0.1800, begun 1 times",
        "call 2 (model unknown): 10000 input, 0 cache write, 0 cache read, 2000 of 20000 output tokens, ",
        "why call 2 was needed: ",
        "why call 3 was needed: the owners of the goals",
        "--- goals whose owners nobody has proved: 0",
        "  [21] Phase 4 (",
        "--- acceptance criteria that no Work checks: 6",
        "  change: core/src/store.rs",
        "--- longest brief: ",
        "the longest that the model wrote has 3",
        "--- PASSED",
    ] {
        assert!(text.contains(expected), "{expected:?} is not in\n{text}");
    }
}

#[tokio::test]
async fn a_try_whose_replies_are_all_refused_fails() {
    let tried = first_try(CLAUDE, |mut reply| {
        reply["phases"].as_array_mut().unwrap().pop();
        reply
    });
    let tried = tried.await;
    assert_eq!(tried.calls.len(), 3);
    let Judged::Failed(why) = Judged::of(&CASES[CLAUDE], &tried.ended) else {
        panic!("{tried:?}");
    };
    assert!(why[0].starts_with("the Plan would stall: "), "{why:?}");
    let (_, outcome) = summary(&CASES[CLAUDE..=CLAUDE], &[tried], LONGEST_REPLY);
    let Outcome::Fail(why) = outcome else {
        panic!("one failed try is enough: {outcome:?}");
    };
    assert_eq!(why, ["claude try 1: 1 failures"]);
}

const ONE_DOC: &str = "1 docs, and the step has 3";

/// A good try of every doc and number, made of one good reply per doc.
async fn nine_good_tries() -> Vec<Try> {
    let mut tries = Vec::new();
    for case in 0..CASES.len() {
        let good = first_try(case, |reply| reply).await;
        for number in 1..=TRIES {
            tries.push(Try { number, ..good.clone() });
        }
    }
    tries
}

#[tokio::test]
async fn eight_of_nine_tries_are_no_pass() {
    let mut tries = nine_good_tries().await;
    assert_eq!(outcome(CASES, &tries), Outcome::Pass);
    // It has no result, or none was ever begun.
    let last = tries.pop().unwrap();
    let open = |why: &str| Outcome::Inconclusive(vec![format!("claude try 3: {why}")]);
    assert_eq!(outcome(CASES, &tries), open("it did not end"));
    for (ended, why) in [
        (Ended::Cut("the cap".to_string()), "the cap"),
        (Ended::NoReply("timed out".to_string()), "timed out"),
    ] {
        let mut tries = tries.clone();
        tries.push(Try { ended, ..last.clone() });
        assert_eq!(outcome(CASES, &tries), open(why));
    }
}

#[tokio::test]
async fn without_the_three_docs_of_the_step_there_is_no_pass() {
    let none = Outcome::Inconclusive(vec!["0 docs, and the step has 3".to_string()]);
    assert_eq!(outcome(&[], &[]), none);
    let tries = nine_good_tries().await;
    let two = Outcome::Inconclusive(vec!["2 docs, and the step has 3".to_string()]);
    assert_eq!(outcome(&CASES[..2], &tries), two);
}

/// $1.00 is enough for some tries. A new process with the same folder gets no new money.
#[tokio::test]
async fn the_cap_holds_over_all_runs_and_a_try_that_it_cuts_short_is_no_result() {
    let results = TempDir::new().unwrap();
    let refuse_first = || {
        model(|call, _, mut reply| {
            if call % 2 == 1 {
                phase(&mut reply, 0)["brief"] = json!("");
            }
            Ok(reply)
        })
    };
    let (run, budget) = begin(results.path(), CASES, Some("1.00"));
    let model = refuse_first();
    let calls = Arc::clone(&model.calls);
    run.go(model, &budget, |_, _| {}).await.unwrap();
    let made = calls.load(Ordering::SeqCst);
    assert!(made > 2 && budget.spent_dollars() <= 1.0, "{made} calls");
    let spent = budget.spent_dollars();
    let tries = run.saved().unwrap();
    assert!(matches!(
        tries.last().map(|t| &t.ended),
        Some(Ended::Made(_) | Ended::Cut(_))
    ));
    let cut: Vec<&Try> = tries.iter().filter(|t| matches!(t.ended, Ended::Cut(_))).collect();
    let [cut] = cut[..] else {
        panic!("{tries:#?}");
    };
    let case = CASES.iter().find(|case| case.name == cut.case).unwrap();
    assert!(matches!(Judged::of(case, &cut.ended), Judged::Inconclusive(why) if why.contains("cost cap")));
    let outcome = summary(CASES, &tries, LONGEST_REPLY).1;
    assert!(matches!(outcome, Outcome::Inconclusive(_)), "{outcome:?}");
    drop(budget);

    let (run, budget) = begin(results.path(), CASES, Some("1.00"));
    assert!((budget.spent_dollars() - spent).abs() < 1e-9);
    let model = good_model();
    let calls = Arc::clone(&model.calls);
    run.go(model, &budget, |_, _| {}).await.unwrap();
    assert_eq!(calls.load(Ordering::SeqCst), 0);
    let again = run.saved().unwrap();
    assert_eq!(again.len(), tries.len());
    assert!(
        again.iter().any(|t| t.starts == 2),
        "the try that was cut short is begun again"
    );
}

#[tokio::test]
async fn more_than_five_dollars_are_refused() {
    let refused = budget(Some("5.01"), LONGEST_REPLY).err().unwrap();
    assert!(refused.contains("at most $5"), "{refused}");
    assert_eq!(budget(None, LONGEST_REPLY).unwrap().cap_dollars(), 5.0);
}

#[tokio::test]
async fn a_call_that_breaks_off_is_no_result_and_its_try_is_begun_again() {
    let results = TempDir::new().unwrap();
    let cases = &CASES[SECOND_BRAIN..=SECOND_BRAIN];
    let (run, first) = begin(results.path(), cases, None);
    // The three attempts of the first try, and one of the second, which goes on. Each good
    // try has two calls, for the question.
    let model = model(|call, _, reply| match call {
        1..=4 => Err(overloaded()),
        _ => Ok(reply),
    });
    run.go(model, &first, |_, _| {}).await.unwrap();
    let tries = run.saved().unwrap();
    assert!(matches!(tries[0].ended, Ended::NoReply(_)), "{:?}", tries[0].ended);
    assert_eq!(Judged::of(&cases[0], &tries[1].ended), Judged::Passed);
    let outcome = summary(cases, &tries, LONGEST_REPLY).1;
    let Outcome::Inconclusive(why) = outcome else {
        panic!("{outcome:?}");
    };
    assert_eq!(why.len(), 2, "{why:?}");
    assert_eq!(why[0], ONE_DOC);
    assert!(why[1].starts_with("second-brain try 1: "), "{why:?}");

    let model = good_model();
    let calls = Arc::clone(&model.calls);
    run.go(model, &first, |_, _| {}).await.unwrap();
    assert_eq!(calls.load(Ordering::SeqCst), 2, "a try with a result is not paid twice");
    let tries = run.saved().unwrap();
    assert_eq!(tries[0].starts, 2);
    let only_the_docs = Outcome::Inconclusive(vec![ONE_DOC.to_string()]);
    assert_eq!(summary(cases, &tries, LONGEST_REPLY).1, only_the_docs);
    assert_eq!(
        run.all_calls().unwrap().len(),
        10,
        "the calls of the first start are kept"
    );
}

/// Each call about the goals breaks off.
struct WithoutGoals(Scripted);

impl LlmClient for WithoutGoals {
    async fn complete_with_tool(
        &self,
        system: &str,
        user: &str,
        tool: ToolSchema,
        model: Option<&str>,
    ) -> Result<(ToolCall, Usage), LlmError> {
        match tool.name.as_str() {
            "submit_owners" => Err(overloaded()),
            _ => self.0.complete_with_tool(system, user, tool, model).await,
        }
    }

    async fn complete_free(&self, _: &str, _: &[Message], _: Option<&str>) -> Result<(String, Usage), LlmError> {
        unreachable!("the decomposer makes no such call")
    }

    fn model(&self) -> &str {
        MODEL
    }
}

/// The product goes on with the first owners, and they say nothing about the model.
#[tokio::test]
async fn a_try_without_an_answer_about_the_goals_is_no_result() {
    let results = TempDir::new().unwrap();
    let (run, budget) = begin(results.path(), &CASES[CLAUDE..=CLAUDE], None);
    run.go(WithoutGoals(good_model()), &budget, |_, _| {}).await.unwrap();
    let tries = run.saved().unwrap();
    assert_eq!(tries[0].calls.len(), 4);
    assert!(
        matches!(&tries[0].ended, Ended::NoReply(why) if why.contains("overloaded")),
        "{:?}",
        tries[0].ended
    );
}

/// The run is killed while the model writes its second reply.
#[tokio::test]
async fn a_killed_try_keeps_its_calls_and_is_begun_again() {
    let results = TempDir::new().unwrap();
    let cases = &CASES[SECOND_BRAIN..=SECOND_BRAIN];
    let (run, budget) = begin(results.path(), cases, None);
    let killed = model(|call, _, mut reply| {
        assert!(call < 2, "killed");
        reply["phases"].as_array_mut().unwrap().pop();
        Ok(reply)
    });
    let went = tokio::task::LocalSet::new();
    went.run_until(async {
        let run = Run {
            cases,
            tries: TRIES,
            results: results.path().to_path_buf(),
            state: own_state(),
        };
        let budget = Arc::clone(&budget);
        let died = tokio::task::spawn_local(async move { run.go(killed, &budget, |_, _| {}).await });
        assert!(died.await.unwrap_err().is_panic());
    })
    .await;
    assert_eq!(run.saved().unwrap().len(), 0);
    assert_eq!(run.all_calls().unwrap().len(), 1);

    run.go(good_model(), &budget, |_, _| {}).await.unwrap();
    let tries = run.saved().unwrap();
    assert_eq!((tries.len(), tries[0].starts), (3, 2));
}

#[tokio::test]
async fn tries_of_another_state_are_refused_before_any_call() {
    let results = TempDir::new().unwrap();
    let cases = &CASES[CLAUDE..=CLAUDE];
    let (mut run, budget) = begin(results.path(), cases, None);
    run.go(good_model(), &budget, |_, _| {}).await.unwrap();
    assert!(run.check_state().unwrap());
    let state = &run.state.product;
    for part in [
        "src/frame.rs",
        "../context/prompts/decompose/doc/rules.pmt",
        "tests/fixtures/doc/riki.md",
        "the model",
        "llm.max-tokens",
    ] {
        assert!(state.contains_key(part), "{part} is not in {state:#?}");
    }
    assert!(!state.contains_key("src/frame/tests.rs"));

    let list = "judge/doc/known.rs".to_string();
    let was = run.state.expected.insert(list.clone(), "another list".to_string());
    let refused = run.check_state().unwrap_err();
    assert!(refused.contains(&format!("Different: {list}.")), "{refused}");
    run.state.expected.insert(list, was.unwrap());

    let rules = "../context/prompts/decompose/doc/rules.pmt".to_string();
    run.state.product.insert(rules.clone(), "another prompt".to_string());
    let model = good_model();
    let calls = Arc::clone(&model.calls);
    let refused = run.go(model, &budget, |_, _| {}).await.unwrap_err();
    assert!(refused.contains(&format!("Different: {rules}.")), "{refused}");
    assert_eq!(calls.load(Ordering::SeqCst), 0);
}

/// Nobody knows which code they are of, so they cannot be counted with new ones.
#[tokio::test]
async fn tries_without_their_state_are_refused_before_any_call() {
    let results = TempDir::new().unwrap();
    let cases = &CASES[CLAUDE..=CLAUDE];
    let (run, budget) = begin(results.path(), cases, None);
    assert!(!run.check_state().unwrap(), "nothing is there yet");
    run.go(good_model(), &budget, |_, _| {}).await.unwrap();
    std::fs::remove_file(results.path().join("state.json")).unwrap();
    let model = good_model();
    let calls = Arc::clone(&model.calls);
    let refused = run.go(model, &budget, |_, _| {}).await.unwrap_err();
    assert!(refused.contains("state.json is missing"), "{refused}");
    assert_eq!(calls.load(Ordering::SeqCst), 0);
    assert!(!results.path().join("state.json").exists());
}

/// The product reads them too, so they are a part of what is tried.
#[test]
fn the_prompts_of_the_user_are_a_part_of_the_state() {
    let config = LlmConfig::default();
    let own = TempDir::new().unwrap();
    let now = || State::now(&config.model, config.max_tokens, own.path()).unwrap();
    assert_eq!(now(), own_state());
    let rules = own.path().join("decompose/doc/rules.pmt");
    std::fs::create_dir_all(rules.parent().unwrap()).unwrap();
    std::fs::write(&rules, "Do it.").unwrap();
    let first = now();
    assert_ne!(first, own_state());
    std::fs::write(&rules, "Do it well.").unwrap();
    assert_ne!(now(), first);
}

/// The saved tries are enough to judge them again, with the replies of the model.
#[tokio::test]
async fn the_saved_tries_are_judged_again_without_a_call() {
    let results = TempDir::new().unwrap();
    let cases = &CASES[CLAUDE..=CLAUDE];
    let (run, budget) = begin(results.path(), cases, None);
    let mut told = Vec::new();
    let clean = goal(CLAUDE, 33);
    let model = model(move |call, _, mut reply| {
        // Both calls of the second try.
        if [3, 4].contains(&call) {
            sort(phase(&mut reply, 4), "HOME/.claude/settings.json", "read");
            take(phase(&mut reply, 0), &clean);
        }
        Ok(reply)
    });
    let went = run.go(model, &budget, |case, tried| {
        told.push(report(case, tried, LONGEST_REPLY));
    });
    went.await.unwrap();
    drop(budget);

    let saved = run.saved().unwrap();
    let again: Vec<String> = saved.iter().map(|t| report(&cases[0], t, LONGEST_REPLY)).collect();
    assert_eq!(again, told);
    let reply = saved[1].calls[0].reply.as_ref().unwrap();
    assert_eq!(reply["phases"][4]["phase"], "Phase 4: Clean the hook and settings.json");
    let (text, outcome) = summary(cases, &saved, LONGEST_REPLY);
    assert_eq!(outcome, Outcome::Fail(vec!["claude try 2: 1 failures".to_string()]));
    assert!(
        text.contains(
            "claude try 2: FAILED, 1 files not allowed (Phase 4: 1), 0 phases without a Work, 1 shared goals wrong"
        ),
        "{text}"
    );
}

#[tokio::test]
async fn a_goal_that_no_work_owns_is_named_and_counted() {
    let vendored = goal(CLAUDE, 32);
    let number = vendored.clone();
    let tried = first_try(CLAUDE, move |mut reply| {
        take(phase(&mut reply, 1), &number);
        let background = reply["background"].as_array_mut().unwrap();
        background.push(json!({"items": [number], "reason": "it is done"}));
        reply
    })
    .await;
    let calls = tried.calls.len();
    assert_eq!(calls, 3, "the phases, the goals, and one question");
    let Ended::Made(made) = &tried.ended else {
        panic!("{tried:?}");
    };
    let open = score(&CASES[CLAUDE], made).open;
    let [only] = &open.goals[..] else {
        panic!("{open:#?}");
    };
    assert!(only.starts_with(&format!("[{vendored}] Goals: ")), "{only}");
    assert!(only.ends_with(" (it is done)"), "{only}");
    let text = report(&CASES[CLAUDE], &tried, LONGEST_REPLY);
    let line = format!("--- goals, non-goals and decisions that no Work owns: 1\n  {only}\n");
    assert!(text.contains(&line), "{text}");
    let (text, _) = summary(&CASES[CLAUDE..=CLAUDE], &[tried], LONGEST_REPLY);
    assert!(
        text.contains(", 1 goals, non-goals and decisions that no Work owns, "),
        "{text}"
    );
}

const OTHER_DOC: &str = "# A shop\n\n## Goals\n\n- It sells\n- It is there\n\n## Phase 1: Build it\n\n\
                         - Build what `src/till.rs` and `docs/shop.md` say\n- **Success criteria:** it is built\n";

/// Answers only for `OTHER_DOC`.
struct OfOther(Arc<AtomicUsize>);

impl LlmClient for OfOther {
    async fn complete_with_tool(
        &self,
        system: &str,
        user: &str,
        tool: ToolSchema,
        _model: Option<&str>,
    ) -> Result<(ToolCall, Usage), LlmError> {
        self.0.fetch_add(1, Ordering::SeqCst);
        let is_about_goals = tool.name == "submit_owners";
        assert!(is_about_goals || system.contains("\n    src/till.rs\n"), "{system}");
        let phases = json!({
            "phases": [{
                "phase": "Phase 1: Build it",
                "brief": "Build it.",
                "paths": [{"path": "src/till.rs", "use": "change"}],
                "plan_requirements": [{"items": ["1"]}],
            }],
            "background": [{"items": ["2"], "reason": "it is done"}],
        });
        let input = if is_about_goals { same_owners(system, user, &phases) } else { phases };
        let usage = Usage {
            input_tokens: USAGE.0,
            output_tokens: USAGE.1,
            ..Usage::default()
        };
        let call = ToolCall {
            tool_name: tool.name,
            input,
        };
        Ok((call, usage))
    }

    async fn complete_free(&self, _: &str, _: &[Message], _: Option<&str>) -> Result<(String, Usage), LlmError> {
        unreachable!("the decomposer makes no such call")
    }

    fn model(&self) -> &str {
        MODEL
    }
}

#[tokio::test]
async fn another_doc_is_tried_once_from_the_same_money_and_gets_no_verdict() {
    let folder = TempDir::new().unwrap();
    let at = |name: &str| folder.path().join(name);
    std::fs::write(at("shop.md"), OTHER_DOC).unwrap();
    std::fs::write(at("files.txt"), "src/till.rs\ndocs/shop.md\n").unwrap();
    let named = format!(
        "\n {} {} acme/shop ;\n",
        at("shop.md").display(),
        at("files.txt").display()
    );
    let cases = || others::cases(&named).unwrap();
    assert!(cases()[0].name.starts_with("shop-"), "{}", cases()[0].name);

    let (known, budget) = begin(&at("results"), CASES, None);
    let run = Run {
        cases: Vec::leak(cases()),
        tries: 1,
        results: at("results").join("others"),
        state: own_state(),
    };
    let calls = Arc::new(AtomicUsize::new(0));
    run.go(OfOther(Arc::clone(&calls)), &budget, |_, _| {}).await.unwrap();
    run.go(OfOther(Arc::clone(&calls)), &budget, |_, _| {}).await.unwrap();
    assert_eq!(
        calls.load(Ordering::SeqCst),
        4,
        "one retry for the path, and one question"
    );
    assert!((budget.spent_dollars() - 0.24).abs() < 1e-9);
    assert_eq!(known.saved().unwrap().len(), 0, "it is no try of the three docs");
    assert!(!known.check_state().unwrap());

    let tries = run.saved().unwrap();
    let text = others::report(&run.cases[0], &tries[0]);
    let expected = format!(
        "=== {}: accepted, 4 calls, $0.2400\n--- goals, non-goals and decisions that no Work owns: 1\n  \
         [2] Goals: It is there (it is done)\n--- acceptance criteria that no Work checks: 0\n\
         --- paths that were not sorted: 1\n  Phase 1: Build it: docs/shop.md",
        run.cases[0].name
    );
    assert_eq!(text, expected);

    std::fs::write(at("shop.md"), OTHER_DOC.replace("It sells", "It buys")).unwrap();
    assert_ne!(cases()[0].name, run.cases[0].name, "a changed doc is another one");
}

#[test]
fn the_files_of_another_doc_can_be_those_of_a_commit() {
    let target = target_of(&CASES[CLAUDE]).unwrap();
    let git = |args: &[&str]| {
        let mut git = scrubbed(Command::new("git"));
        let out = git.arg("-C").arg(target.path()).args(args).output().unwrap();
        assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    };
    let as_anna = ["-c", "user.name=a", "-c", "user.email=a@b.c"];
    git(&[&as_anna[..], &["commit", "-q", "--no-verify", "-m", "all"]].concat());
    let doc = target.path().join("not-committed.md");
    std::fs::write(&doc, OTHER_DOC).unwrap();
    let line = |commit: &str| format!("{} {}@{commit} acme/shop", doc.display(), target.path().display());
    let cases = others::cases(&line("HEAD")).unwrap();
    let mut files: Vec<&str> = cases[0].files().collect();
    let mut expected: Vec<&str> = CASES[CLAUDE].files().collect();
    files.sort_unstable();
    expected.sort_unstable();
    assert_eq!(files, expected);
    assert!(others::cases(&line("no-such-commit")).is_err_and(|why| why.contains("no-such-commit")));
}

#[test]
fn another_doc_that_cannot_be_tried_is_refused_before_a_call() {
    let folder = TempDir::new().unwrap();
    let (doc, files) = (folder.path().join("a.md"), folder.path().join("files.txt"));
    std::fs::write(&doc, "# Notes\n\n- nothing\n").unwrap();
    std::fs::write(&files, "a.rs\n").unwrap();
    let refused = |line: String| others::cases(&line).err().unwrap();
    let why = refused(format!("{} {} acme/shop", doc.display(), files.display()));
    assert!(why.contains("The doc has no phase to build."), "{why}");
    let why = refused(format!("{} {}", doc.display(), files.display()));
    assert!(
        why.contains("is not a doc, the files of the target and a repo"),
        "{why}"
    );
    assert!(others::cases(" \n;").unwrap().is_empty());
}
