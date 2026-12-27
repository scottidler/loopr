//! A reason in the background that names the phase that builds it. The doc is made up, and
//! has another shape than those of operator step 7: letters for phases, and labels only at
//! some goals.

use std::sync::Mutex;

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
        if tool.name == "submit_phases" {
            self.prompts.lock().expect("the prompts").push(user.to_string());
        }
        OnlyPhases(&self.llm)
            .complete_with_tool(system, user, tool, model)
            .await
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
        .filter_map(|user| user.split_once("## What is left to repair"));
    let errors = errors.map(|(_, error)| error.to_string());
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
    // Code moves them, and nobody is asked about the background.
    let (made, errors) = split_all(&[&reply]).await;
    assert_eq!(errors, Vec::<String>::new());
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

/// The decision is asked about, and then it is recorded. The goal is recorded at once, because
/// a call of its own asks about it.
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
        reply["phases"][1]["plan_requirements"] = json!([]);
        reply["background"] = json!([put_off(&["high tide"], reason), put_off(&["is round"], reason)]);
        let (made, errors) = split_all(&[&reply, &reply]).await;
        for text in ["high tide", "is round"] {
            assert_eq!(owners(&made, text), "", "{reason}");
            assert!(made.background.iter().any(|b| b.number == at(text)), "{reason}");
        }
        let asked = format!("Decisions in `background`, to look at once more: {}.", at("is round"));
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

/// An answer about one decision is none about another.
#[tokio::test]
async fn each_decision_is_asked_about() {
    let mut first = good();
    first["phases"][0]["plan_requirements"] = json!([owns(&["R1-R2"], "R1 is gone")]);
    first["phases"][1]["plan_requirements"] = json!([owns(&["high tide"], "")]);
    first["background"] = json!([put_off(&["in UTC"], "it is done"), put_off(&["is round"], "it is said")]);
    let mut second = json!({"phases": [], "background": []});
    second["phases"] = json!([{
        "phase": "Phase B: Draw the face", "brief": "", "paths": [], "plan_requirements": [owns(&["is round"], "")],
    }]);
    let (made, errors) = split_all(&[&first, &second]).await;
    let both = format!("to look at once more: {}-{}.", at("in UTC"), at("is round"));
    assert!(errors[0].contains(&both), "{errors:#?}");
    assert_eq!(owners(&made, "is round"), "B");
    assert_eq!(owners(&made, "in UTC"), "");
    assert!(
        made.background
            .iter()
            .any(|b| b.number == at("in UTC") && b.reason == "it is done")
    );
}

/// A drawing of the solution is never background, and the reason says who builds it.
#[tokio::test]
async fn a_drawing_goes_to_the_phase_that_its_reason_names() {
    let doc = DOC.replace("The cart lives in memory.", "```\ncart -> till\n```");
    let number = item("lives in memory");
    let drawn = |reason: &'static str| {
        run_on(&doc, &[], move |reply| {
            let owned = reply["phases"][0]["plan_requirements"].as_array_mut();
            owned.expect("a list").remove(2);
            let entry = json!({"items": [number.to_string()], "reason": reason});
            reply["background"].as_array_mut().expect("a list").push(entry);
        })
    };
    let made = drawn("history; the design is in item 9, built by Phase 1")
        .await
        .expect("accepted");
    assert!(made.works[0].plan_requirements.contains(&number));
    let text = drawn("it is history").await.expect_err("refused three times");
    assert!(
        text.contains(&format!("Fenced blocks of the proposed solution in `background`, which belong to the Work that builds what they show: {number}.")),
        "{text}"
    );
}

/// The call about the goals decides this, so the big prompt does not ask for it.
#[test]
fn the_prompt_about_the_phases_does_not_speak_about_sharing_goals() {
    let loader = context::PromptLoader::new(None, None).expect("the prompts");
    let rules = crate::prompt::assemble_doc_system(&loader, "(empty)", true).expect("the rules");
    for gone in ["When several phases change something for a goal", "A non-goal"] {
        assert!(!rules.contains(gone), "{gone}");
    }
    assert!(rules.contains("A rule that every change has to keep goes to each phase that could break it"));
}
