//! Who owns a goal when the reply does not say it well. The doc is made up, and has another
//! shape than those of operator step 7: letters for phases, labels only at some goals, and
//! goals in a table of their own words.

use std::sync::Mutex;

use llm::{LlmClient, Message, RetryableReason, ToolSchema, Usage};

use super::*;
use crate::doc_sentences;

const TIDES: &str = "\
# A tide clock

## What it is for

### Goals

1. The next high tide is on the face
2. R1-R2 are gone
3. One battery lasts a year

### Non-goals

- No alarm
- No radio

## Decisions

- Times are in UTC
- The face is round

## Phase A: Read the table

- Read what the harbour sends (R1)
- **Acceptance criteria:** `make table` passes

## Phase B: Draw the face

- Draw the hands
- **Acceptance criteria:** `make face` passes

## Phase C: Sleep between two minutes

- Stop the motor (R2)
- **Acceptance criteria:** `make sleep` passes

## Phase D: Put it in a box

- Cut the wood
- **Acceptance criteria:** the lid closes
";

fn at(text: &str) -> usize {
    let items = plan_items(TIDES);
    let found = items.iter().find(|item| item.text.contains(text));
    found.unwrap_or_else(|| panic!("no item {text:?}")).number
}

fn owns(texts: &[&str], part: &str) -> Value {
    let numbers: Vec<String> = texts.iter().map(|text| at(text).to_string()).collect();
    match part {
        "" => json!({"items": numbers}),
        part => json!({"items": numbers, "part": part}),
    }
}

fn put_off(texts: &[&str], reason: &str) -> Value {
    let numbers: Vec<String> = texts.iter().map(|text| at(text).to_string()).collect();
    json!({"items": numbers, "reason": reason})
}

/// Phases A and B share no file with another one. C and D share the case.
fn tides(owned: [Vec<Value>; 4], background: Vec<Value>) -> Value {
    let phases = [
        ("Phase A: Read the table", vec!["table.c"]),
        ("Phase B: Draw the face", vec!["face.c"]),
        ("Phase C: Sleep between two minutes", vec!["sleep.c", "case/lid.scad"]),
        ("Phase D: Put it in a box", vec!["case/"]),
    ];
    let phases = phases.into_iter().zip(owned).map(|((heading, files), owned)| {
        let paths: Vec<Value> = files
            .iter()
            .map(|path| json!({"path": path, "use": "change"}))
            .collect();
        json!({"phase": heading, "brief": "Build it.", "paths": paths, "plan_requirements": owned})
    });
    json!({"phases": phases.collect::<Vec<_>>(), "background": background})
}

/// Every goal is where it belongs.
fn good() -> Value {
    tides(
        [
            vec![owns(&["R1-R2"], "R1 is gone"), owns(&["in UTC"], "")],
            vec![owns(&["high tide", "is round"], "")],
            vec![
                owns(&["R1-R2"], "R2 is gone"),
                owns(&["One battery"], "it sleeps"),
                owns(&["No alarm", "No radio"], "keep it"),
            ],
            vec![
                owns(&["One battery"], "it fits"),
                owns(&["No alarm", "No radio"], "keep it"),
            ],
        ],
        Vec::new(),
    )
}

type Reply = Result<ToolCall, LlmError>;

/// Keeps the prompts of a scripted model.
struct Recorder {
    llm: ScriptedLlm,
    prompts: Mutex<Vec<String>>,
}

impl Recorder {
    fn new(replies: impl IntoIterator<Item = Reply>) -> Self {
        let llm = ScriptedLlm::new();
        replies.into_iter().for_each(|reply| llm.queue_tool(reply));
        Self {
            llm,
            prompts: Mutex::default(),
        }
    }

    fn prompts(self) -> Vec<String> {
        assert!(self.llm.is_empty(), "a reply was not asked for");
        self.prompts.into_inner().expect("the prompts")
    }
}

impl LlmClient for Recorder {
    async fn complete_with_tool(
        &self,
        system: &str,
        user: &str,
        tool: ToolSchema,
        model: Option<&str>,
    ) -> Result<(ToolCall, Usage), LlmError> {
        self.prompts.lock().expect("the prompts").push(user.to_string());
        self.llm.complete_with_tool(system, user, tool, model).await
    }

    async fn complete_free(&self, _: &str, _: &[Message], _: Option<&str>) -> Result<(String, Usage), LlmError> {
        unreachable!("the decomposer makes no such call")
    }

    fn model(&self) -> &str {
        self.llm.model()
    }
}

/// What became of the doc, and the errors in the prompts after the first one.
async fn split(replies: Vec<Reply>, config: &DecomposerConfig) -> (Result<Decomposition, String>, Vec<String>) {
    let llm = Recorder::new(replies);
    let mut plan = Plan::new(TIDES.to_string());
    plan.doc = Some(read_doc(TIDES, REPO).expect("a good doc").source(REPO));
    let dir = TempDir::new().expect("tempdir");
    let made = decompose(&plan, dir.path(), &llm, config).await;
    let prompts = llm.prompts();
    let errors = prompts
        .iter()
        .filter_map(|user| user.split_once("## Previous Attempt Failed"));
    let errors = errors.map(|(_, error)| {
        error
            .rsplit_once("It was rejected:")
            .unwrap_or(("", error))
            .1
            .to_string()
    });
    (made.map_err(|error| error.to_string()), errors.collect())
}

async fn split_all(replies: &[&Value]) -> (Decomposition, Vec<String>) {
    let replies = replies.iter().map(|reply| submitted(reply)).collect();
    let (made, errors) = split(replies, &DecomposerConfig::default()).await;
    (made.expect("accepted"), errors)
}

/// The phases that own the item, as "AC".
fn owners(made: &Decomposition, text: &str) -> String {
    let works = "ABCD".chars().zip(&made.works);
    let owners = works.filter(|(_, work)| work.plan_requirements.contains(&at(text)));
    owners.map(|(name, _)| name).collect()
}

fn part_in(made: &Decomposition, phase: usize, part: &str) -> bool {
    let brief = made.works[phase].brief.as_deref().unwrap_or_default();
    brief.contains(&format!("This Work's part: {part}."))
}

const ASKS: &str = "Goals and non-goals that can lack one of their phases, to look at once more.";

// ---------- A goal in the background goes to the phase that its reason names ----------

#[tokio::test]
async fn a_good_reply_is_taken_at_once() {
    let (made, errors) = split_all(&[&good()]).await;
    assert_eq!(errors, Vec::<String>::new());
    assert_eq!(owners(&made, "R1-R2"), "AC");
    assert_eq!(owners(&made, "One battery"), "CD");
}

#[tokio::test]
async fn a_goal_in_the_background_goes_to_the_phases_that_its_reason_names() {
    let mut reply = good();
    reply["phases"][1]["plan_requirements"] = json!([]);
    reply["phases"][2]["plan_requirements"] = json!([]);
    reply["phases"][3]["plan_requirements"] = json!([]);
    reply["phases"][0]["plan_requirements"] = json!([owns(&["in UTC"], "")]);
    reply["background"] = json!([
        put_off(&["high tide"], "Only a label, built by Phase B under its own tasks"),
        put_off(&["R1-R2"], "Covered by Phases A and C"),
        put_off(
            &["One battery"],
            "Phase C sleeps, and in Phase D it gets a box; built by Phases C-D"
        ),
        put_off(&["No alarm", "No radio"], "Excluded. The box of Phase D keeps it"),
        put_off(&["is round"], "The rationale of a decision that Phase B implements"),
    ]);
    let (made, errors) = split_all(&[&reply, &reply]).await;
    // Code moves them, and nobody is asked about the background. Phase C changes the lid of
    // the box too, which is a question of its own.
    let [error] = &errors[..] else {
        panic!("one question: {errors:#?}");
    };
    assert!(!error.contains("in `background`"), "{error}");
    let line = format!(
        "- {}-{}: only at Phase D. Also at Phase C?\n",
        at("No alarm"),
        at("No radio")
    );
    assert!(
        error.contains(&line) && error.matches("only at").count() == 1,
        "{error}"
    );
    for (text, expected) in [
        ("high tide", "B"),
        ("R1-R2", "AC"),
        ("One battery", "CD"),
        ("No alarm", "D"),
        ("No radio", "D"),
        ("is round", "B"),
    ] {
        assert_eq!(owners(&made, text), expected, "{text}");
        assert!(!made.background.iter().any(|b| b.number == at(text)), "{text}");
    }
    let part = "what the tasks and success criteria of \"Phase C: Sleep between two minutes\" do for it";
    assert!(part_in(&made, 2, part), "{:?}", made.works[2].brief);
    // A task is what the Director may allow a file for, and a goal is none.
    let rules = doc_sentences(TIDES);
    let is_rule = |number: &usize| rules.iter().any(|s| s.number == *number && s.is_rule);
    let tasks = |work: &Work| work.plan_requirements.iter().filter(|n| !is_rule(n)).count();
    assert_eq!(made.works.iter().map(tasks).collect::<Vec<_>>(), [1, 1, 1, 1]);
}

/// Every one of them is asked about, as before, and then it is recorded.
#[tokio::test]
async fn a_reason_that_names_no_phase_for_sure_moves_nothing() {
    for reason in [
        "Phase B does not build it",
        "it was done before Phase B",
        "built by Phase F",
        "built by Phase B or Phase D",
        "it is done",
    ] {
        let mut reply = good();
        reply["phases"][1]["plan_requirements"] = json!([owns(&["is round"], "")]);
        reply["background"] = json!([put_off(&["high tide"], reason)]);
        let (made, errors) = split_all(&[&reply, &reply]).await;
        assert_eq!(owners(&made, "high tide"), "", "{reason}");
        let asked = format!("in `background`, to look at once more: {}.", at("high tide"));
        assert!(errors[0].contains(&asked), "{reason}: {errors:#?}");
    }
}

/// "Built by Phases B and C" can mean one phase for each of two goals.
#[tokio::test]
async fn several_goals_with_several_phases_are_not_dealt_out_by_code() {
    let mut reply = good();
    reply["phases"][1]["plan_requirements"] = json!([]);
    reply["background"] = json!([put_off(&["high tide", "is round"], "built by Phases B and C")]);
    let (made, errors) = split_all(&[&reply, &reply]).await;
    assert_eq!(owners(&made, "high tide"), "");
    assert!(
        errors[0].contains("in `background`, to look at once more"),
        "{errors:#?}"
    );
    reply["background"][0]["reason"] = json!("built by Phase B");
    let (made, _) = split_all(&[&reply]).await;
    assert_eq!(owners(&made, "high tide"), "B");
    assert_eq!(owners(&made, "is round"), "B");
}

/// The design text can be background, whoever builds it, and so can an item with an owner.
#[tokio::test]
async fn only_a_goal_without_an_owner_is_moved() {
    let doc = DOC.replace("The cart lives in memory.", "The cart lives in memory, to be short.");
    let made = run_on(&doc, &[], |reply| {
        reply["phases"][0]["plan_requirements"]
            .as_array_mut()
            .expect("a list")
            .remove(2);
        let entry = json!({"items": items(&["lives in memory"]), "reason": "built by Phase 1"});
        reply["background"].as_array_mut().expect("a list").push(entry);
    });
    let made = made.await.expect("accepted");
    assert!(made.background.iter().any(|b| b.number == item("lives in memory")));

    let mut twice = good();
    twice["background"] = json!([put_off(&["in UTC"], "a decision, implemented in Phase C")]);
    let (made, _) = split_all(&[&twice]).await;
    assert_eq!(owners(&made, "in UTC"), "A");
}

/// Without the final audit a goal is never background, and code finds its phase all the same.
#[tokio::test]
async fn without_the_final_audit_a_goal_still_goes_to_its_phase() {
    let config = DecomposerConfig {
        final_audit: false,
        ..Default::default()
    };
    let mut reply = good();
    reply["phases"][1]["plan_requirements"] = json!([owns(&["is round"], "")]);
    reply["background"] = json!([put_off(&["high tide"], "built by Phase B")]);
    let (made, _) = split(vec![submitted(&reply)], &config).await;
    assert_eq!(owners(&made.expect("accepted"), "high tide"), "B");
}

/// The second reply does not mention the goal, and code has given it to its phase before.
#[tokio::test]
async fn a_retry_that_drops_a_moved_goal_keeps_it_at_its_phase() {
    let mut first = good();
    first["phases"][1]["plan_requirements"] = json!([owns(&["is round"], "")]);
    first["phases"][0]["brief"] = json!("");
    first["background"] = json!([put_off(&["high tide"], "built by Phase B")]);
    let mut second = first.clone();
    second["phases"][0]["brief"] = json!("Build it.");
    second["background"] = json!([]);
    let (made, errors) = split_all(&[&first, &second]).await;
    assert!(errors[0].contains("Phases with a blank `brief`"), "{errors:#?}");
    assert_eq!(owners(&made, "high tide"), "B");
}

// ---------- A goal that can lack a phase is asked about once ----------

/// The battery is only at Phase C, and Phase D can change the same lid.
fn without_the_box() -> Value {
    let mut reply = good();
    let of_box = reply["phases"][3]["plan_requirements"].as_array_mut().expect("a list");
    of_box.remove(0);
    reply
}

#[tokio::test]
async fn a_goal_that_lacks_a_phase_is_asked_for_with_the_phase_named() {
    let (made, errors) = split_all(&[&without_the_box(), &good()]).await;
    let [error] = &errors[..] else {
        panic!("one question: {errors:#?}");
    };
    assert!(
        error.contains("the reply fills the phases of the doc. One question is left."),
        "{error}"
    );
    let line = format!("- {}: only at Phase C. Also at Phase D?\n", at("One battery"));
    assert!(error.contains(ASKS) && error.contains(&line), "{error}");
    assert_eq!(error.matches("only at").count(), 1, "nothing else is asked: {error}");
    assert_eq!(owners(&made, "One battery"), "CD");
    assert!(part_in(&made, 3, "it fits"), "{:?}", made.works[3].brief);
}

/// The second reply is still missing the phase. That is its answer.
#[tokio::test]
async fn a_model_that_insists_is_not_asked_again() {
    let (made, errors) = split_all(&[&without_the_box(), &without_the_box()]).await;
    assert_eq!(errors.len(), 1);
    assert_eq!(owners(&made, "One battery"), "C");
}

/// The label of a goal says more than a file: "(R1)" is in Phase A.
#[tokio::test]
async fn a_phase_that_names_the_label_of_a_goal_is_named() {
    let mut reply = good();
    reply["phases"][0]["plan_requirements"] = json!([owns(&["in UTC"], "")]);
    let (made, errors) = split_all(&[&reply, &good()]).await;
    // Phase D changes a file of Phase C, and has nothing to do with R1 and R2.
    let line = format!("- {}: only at Phase C. Also at Phase A?\n", at("R1-R2"));
    assert!(errors[0].contains(&line), "{errors:#?}");
    assert_eq!(owners(&made, "R1-R2"), "AC");
}

#[tokio::test]
async fn a_phase_that_the_reply_names_beside_the_owner_is_asked_for() {
    let line = format!("- {}: only at Phase B. Also at Phase A?\n", at("high tide"));
    let mut in_a_part = good();
    in_a_part["phases"][1]["plan_requirements"] = json!([
        owns(&["high tide"], "draw it, from what is read in Phase A"),
        owns(&["is round"], "built by Phase C"),
    ]);
    let mut in_a_reason = good();
    in_a_reason["background"] = json!([put_off(&["high tide"], "built by Phases A and B")]);
    for reply in [in_a_part, in_a_reason] {
        let (made, errors) = split_all(&[&reply, &reply]).await;
        assert!(errors[0].contains(&line), "{errors:#?}");
        // A decision has one builder, so it is not asked about.
        assert_eq!(errors[0].matches("only at").count(), 1, "{errors:#?}");
        assert_eq!(owners(&made, "high tide"), "B");
    }
}

/// One call for both, because there are only three.
#[tokio::test]
async fn the_question_stands_behind_the_faults_of_the_same_reply() {
    let mut wrong = without_the_box();
    wrong["phases"][0]["brief"] = json!(" ");
    let (made, errors) = split_all(&[&wrong, &without_the_box()]).await;
    assert!(
        errors[0].contains("the reply does not fill the phases of the doc."),
        "{errors:#?}"
    );
    assert!(
        errors[0].contains("Phases with a blank `brief`: \"Phase A: Read the table\"."),
        "{errors:#?}"
    );
    assert!(errors[0].contains("only at Phase C. Also at Phase D?"), "{errors:#?}");
    assert_eq!(owners(&made, "One battery"), "C");
}

/// The answer to the question drops an item that the first reply had.
#[tokio::test]
async fn an_answer_that_drops_another_goal_keeps_its_old_owner() {
    let mut second = good();
    second["phases"][1]["plan_requirements"] = json!([]);
    let (made, errors) = split_all(&[&without_the_box(), &second]).await;
    assert_eq!(errors.len(), 1);
    assert_eq!(owners(&made, "high tide"), "B");
    assert_eq!(owners(&made, "One battery"), "CD");
}

/// A question is worth a reply and never the Plan.
#[tokio::test]
async fn when_no_later_reply_can_be_taken_the_one_with_the_question_is() {
    let mut worse = good();
    worse["phases"].as_array_mut().expect("phases").pop();
    let broken = || {
        Err(LlmError::Retryable {
            reason: RetryableReason::Overloaded,
        })
    };
    let first = || submitted(&without_the_box());
    for (second, third) in [
        (submitted(&worse), submitted(&worse)),
        (broken(), broken()),
        (submitted(&worse), broken()),
        // Nobody has seen the question, so it is asked again, and there is no fourth call.
        (broken(), first()),
    ] {
        let (made, _) = split(vec![first(), second, third], &DecomposerConfig::default()).await;
        let made = made.expect("the first reply was fine");
        assert_eq!(made.works.len(), 4);
        assert_eq!(owners(&made, "One battery"), "C");
    }
    // A reply that was never fine is still refused.
    let (made, _) = split(
        (0..3).map(|_| submitted(&worse)).collect(),
        &DecomposerConfig::default(),
    )
    .await;
    assert!(made.expect_err("refused").contains("without an entry in `phases`"));
}

/// With 60 phases, all their questions are longer than what a retry shows.
#[tokio::test]
async fn a_question_that_does_not_fit_is_left_out_and_asked_later() {
    let count = 60;
    let phases = (1..=count).map(|at| format!("## Phase {at}: Part {at}\n- Build it\n- **Success criteria:** it is\n"));
    let goals = (1..=count).map(|at| format!("- It has part number {at}\n"));
    let doc = format!(
        "# Many\n\n## Goals\n\n{}\n{}",
        goals.collect::<String>(),
        phases.collect::<String>()
    );
    let filled = (1..=count).map(|at| {
        json!({
            "phase": format!("Phase {at}: Part {at}"),
            "brief": "Build it.",
            "paths": [{"path": "a.rs", "use": "change"}],
            "plan_requirements": [{"items": [at.to_string()]}],
        })
    });
    let reply = json!({"phases": filled.collect::<Vec<_>>()});
    let llm = Recorder::new((0..3).map(|_| submitted(&reply)));
    let dir = TempDir::new().expect("tempdir");
    let made = decompose(&plan(&doc), dir.path(), &llm, &DecomposerConfig::default()).await;
    assert_eq!(made.expect("it was fine from the start").works.len(), count);
    let asked = |user: &String| -> Vec<String> {
        let lines = user.lines().filter_map(|line| line.trim().strip_prefix("- "));
        let goals = lines.filter_map(|line| line.split_once(": only at "));
        goals.map(|(goal, _)| goal.to_string()).collect()
    };
    let prompts = llm.prompts();
    let (first, second) = (asked(&prompts[1]), asked(&prompts[2]));
    assert!(!first.is_empty() && !second.is_empty());
    assert!(first.iter().all(|goal| !second.contains(goal)), "each one once");
    assert!(prompts.iter().all(|user| !user.contains("[error truncated from")));
}

#[test]
fn the_prompt_says_which_phases_own_a_goal() {
    let loader = context::PromptLoader::new(None, None).expect("the prompts");
    let rules = crate::prompt::assemble_doc_system(&loader, "(empty)", true).expect("the rules");
    for sentence in [
        "A goal that a phase builds is no such item, also when other items of that phase say the same",
        "When several phases change something for a goal, such as one that builds a part and one that puts it to use, \
         each of them owns it.",
    ] {
        assert!(rules.contains(sentence), "{sentence}");
    }
}
