use std::path::Path;

use serde_json::{Value, json};
use tempfile::TempDir;

use domain::{PathUse, Plan, SortedPath, Work};
use llm::{LlmClient, LlmError, Message, RetryableReason, ScriptedLlm, ToolCall, ToolSchema, Usage};

use super::{Asked, Frame, read_doc_reply};
use crate::config::DecomposerConfig;
use crate::decompose::{Decomposition, decompose};
use crate::doc::read_doc;
use crate::error::DecomposerError;
use crate::{binding_sentences, numbered_plan, plan_items};

mod asked;
mod reasons;
mod repair;

const REPO: &str = "acme/shop";
const CART: &str = "Phase 1: Add the cart";
const TILL: &str = "Phase 2: Add the till";
const RECEIPT: &str = "Phase 2: Print a receipt";

/// Three phases, two of them with the same number, and something of every other kind.
const DOC: &str = "\
# Planning Doc: A shop

**Author:** Anna Smith
**Status:** Approved

## Goals

- People can buy things
- The till is never wrong

## Non-Goals

- No accounts

## Proposed Solution

The cart lives in memory.

## Implementation Plan

### Phase 1: Add the cart
**Model:** opus
- Keep what was picked in `src/cart.rs`, see `docs/shop.md`
- **Success criteria:**
  - `cargo test cart` passes
    - Observed on main: 0 tests

### Phase 2: Add the till
**Model:** sonnet
- Add up the prices
- **Success criteria:**

  | input | output |
  |---|---|
  | 1 + 1 | 2 |

### Phase 2: Print a receipt
- Print it
- **Success criteria:** `cargo test receipt` passes

### Operator steps

They need a printer.

#### Operator step 1: buy paper (before Phase 1)
- 80 mm

#### Operator step 2: sell something
- One thing

## Acceptance Criteria

- [ ] `cargo test` passes
  - Observed on main: it does
- [ ] Two shops use it

## Resolved Decisions

- Prices are integers

## Alternatives Considered

- Decisions by a committee

## Open Questions

None.

## References

- `docs/tills.md`
";

fn item(text: &str) -> usize {
    let mut found = plan_items(DOC).into_iter().filter(|i| i.text.contains(text));
    let number = found.next().unwrap_or_else(|| panic!("no item {text:?}")).number;
    assert!(found.next().is_none(), "two items with {text:?}");
    number
}

fn items(texts: &[&str]) -> Vec<String> {
    texts.iter().map(|text| item(text).to_string()).collect()
}

/// A good reply.
fn reply() -> Value {
    json!({
        "phases": [
            {
                "phase": CART,
                "brief": "Start from `src/lib.rs`.",
                "paths": [
                    {"path": "src/cart.rs", "use": "change"},
                    {"path": "src/lib.rs", "use": "change"},
                    {"path": "docs/shop.md", "use": "read"},
                ],
                "plan_requirements": [
                    {"items": items(&["People can buy"]), "part": "things can be picked"},
                    {"items": items(&["No accounts"]), "part": "keep it"},
                    {"items": items(&["lives in memory"])},
                ],
            },
            {
                "phase": TILL,
                "brief": "It reads the cart.",
                "paths": [{"path": "src/till.rs", "use": "change"}],
                "acceptance_criteria": ["`cargo test empty_cart` passes"],
                "plan_requirements": [
                    {"items": items(&["People can buy"]), "part": "things can be paid"},
                    {"items": items(&["never wrong", "are integers"])},
                ],
            },
            {
                "phase": RECEIPT,
                "brief": "It prints.",
                "paths": [{"path": "src/print/", "use": "change"}],
                "plan_requirements": [{"items": items(&["No accounts"]), "part": "keep it"}],
                "plan_criteria": items(&["`cargo test` passes"]),
            },
        ],
        "background": [{"items": items(&["Two shops"]), "reason": "it needs two repositories"}],
    })
}

fn plan(doc: &str) -> Plan {
    let mut plan = Plan::new(doc.to_string());
    plan.doc = Some(read_doc(doc, REPO).expect("a good doc").source(REPO));
    plan
}

fn submitted(input: &Value) -> Result<ToolCall, LlmError> {
    Ok(ToolCall {
        tool_name: "submit_phases".to_string(),
        input: input.clone(),
    })
}

/// Answers about the phases, and never about the owners of the goals. So the goals keep the
/// owners of the reply about the phases, which is what these tests look at.
struct OnlyPhases<'a>(&'a ScriptedLlm);

impl LlmClient for OnlyPhases<'_> {
    async fn complete_with_tool(
        &self,
        system: &str,
        user: &str,
        tool: ToolSchema,
        model: Option<&str>,
    ) -> Result<(ToolCall, Usage), LlmError> {
        match tool.name.as_str() {
            "submit_phases" => self.0.complete_with_tool(system, user, tool, model).await,
            _ => Err(LlmError::Retryable {
                reason: RetryableReason::Overloaded,
            }),
        }
    }

    async fn complete_free(&self, _: &str, _: &[Message], _: Option<&str>) -> Result<(String, Usage), LlmError> {
        unreachable!("the decomposer makes no such call")
    }

    fn model(&self) -> &str {
        self.0.model()
    }
}

async fn run(replies: &[Value]) -> Result<Decomposition, DecomposerError> {
    let llm = ScriptedLlm::new();
    replies.iter().for_each(|reply| llm.queue_tool(submitted(reply)));
    let dir = TempDir::new().expect("tempdir");
    let result = decompose(&plan(DOC), dir.path(), &OnlyPhases(&llm), &DecomposerConfig::default()).await;
    assert!(llm.is_empty(), "a reply was not asked for");
    result
}

async fn accepted() -> Vec<Work> {
    run(&[reply()]).await.expect("a good reply").works
}

/// The error after three such replies.
async fn refused(reply: &Value) -> String {
    let error = run(&[reply.clone(), reply.clone(), reply.clone()]).await;
    match error.expect_err("it has to be refused") {
        DecomposerError::Phases(text) => text,
        other => panic!("{other:?}"),
    }
}

/// The faults of `reply` in its paths, when it is the first one. The target has `files`.
fn first_faults(reply: Value, files: &[&str]) -> String {
    let files: Vec<String> = files.iter().map(ToString::to_string).collect();
    let frame = Frame::new(read_doc(DOC, REPO).expect("a good doc"), &files, Path::new("."));
    let reply = read_doc_reply(&reply).expect("a reply");
    frame.merge(reply, &Asked::default()).faults.join("\n")
}

fn criteria(work: &Work) -> Vec<&str> {
    work.acceptance_criteria.iter().map(|c| c.text.as_str()).collect()
}

#[tokio::test]
async fn each_phase_is_one_work_and_waits_for_the_one_before() {
    let works = accepted().await;
    let titles: Vec<&str> = works.iter().map(|w| w.title.as_str()).collect();
    assert_eq!(titles, [CART, TILL, RECEIPT]);
    assert!(works[0].dependencies.is_empty());
    assert_eq!(works[1].dependencies, [works[0].id.clone()]);
    assert_eq!(works[2].dependencies, [works[1].id.clone()]);
}

#[tokio::test]
async fn a_phase_keeps_its_tasks_and_criteria_word_for_word() {
    let works = accepted().await;
    let cart = item("`cargo test cart`");
    let place = "(Implementation Plan > Phase 1: Add the cart > **Model:** opus > **Success criteria:**)";
    assert_eq!(
        criteria(&works[0]),
        [format!("[{cart}] `cargo test cart` passes {place}")]
    );
    let brief = works[0].brief.as_deref().expect("a brief");
    let task = item("Keep what was picked");
    let line = format!("- [{task}] Keep what was picked in `src/cart.rs`, see `docs/shop.md`");
    assert!(brief.contains(&line), "{brief}");
    assert!(
        brief.contains("\n\nStart from `src/lib.rs`.\n\n## From the Plan\n"),
        "{brief}"
    );
    assert!(!brief.contains("Add up the prices"), "{brief}");
    assert_eq!(
        works[1].plan_requirements[..2],
        [item("People can buy"), item("never wrong")]
    );
}

/// The table goes into the brief, because a criterion is one line.
#[tokio::test]
async fn a_table_as_the_only_criterion_still_judges_the_work() {
    let mut reply = reply();
    reply["phases"][1]["acceptance_criteria"] = json!([]);
    let till = &run(&[reply]).await.expect("accepted").works[1];
    let table = item("| 1 + 1 | 2 |");
    let pointer =
        format!("Everything holds that the table [{table}] under \"From the Plan\" in the Brief says, line by line");
    assert_eq!(criteria(till), [pointer]);
    let brief = till.brief.as_deref().expect("a brief");
    assert!(
        brief.contains(&format!("[{table}]\n      | input | output |")),
        "{brief}"
    );
}

#[tokio::test]
async fn a_shared_goal_says_which_part_is_whose() {
    let works = accepted().await;
    let brief = works[0].brief.as_deref().expect("a brief");
    let part = format!("This Work's part: things can be picked. Also given to \"{TILL}\".");
    assert!(brief.contains(&part), "{brief}");
    assert_eq!(works[0].rules.len(), 2, "a goal and a non-goal");
}

#[tokio::test]
async fn a_brief_says_what_was_built_before_and_what_comes_after() {
    let works = accepted().await;
    let brief = works[1].brief.as_deref().expect("a brief");
    let place = format!(
        "This Work is phase 2 of 3 of a planning doc. The phases are built one after the other.\n\n\
         Merged before it:\n\n- {CART}\n\nBuilt after it, and no job of this Work:\n\n- {RECEIPT}\n\nIt reads"
    );
    assert!(brief.starts_with(&place), "{brief}");
    assert!(!works[0].brief.as_deref().expect("a brief").contains("Merged before it"));
    assert!(!works[2].brief.as_deref().expect("a brief").contains("Built after it"));
}

#[tokio::test]
async fn only_a_path_to_change_is_allowed() {
    let cart = &accepted().await[0];
    assert_eq!(cart.files, ["src/cart.rs", "src/lib.rs"]);
    let sorted = |path: &str, purpose| SortedPath {
        path: path.to_string(),
        purpose,
    };
    let expected = [
        sorted("src/cart.rs", PathUse::Change),
        sorted("src/lib.rs", PathUse::Change),
        sorted("docs/shop.md", PathUse::Read),
    ];
    assert_eq!(cart.sorted_paths, expected);
}

#[tokio::test]
async fn what_is_for_no_work_is_background_with_its_reason() {
    let background = run(&[reply()]).await.expect("accepted").background;
    let reason = |text: &str| {
        let number = item(text);
        let found = background.iter().find(|b| b.number == number);
        found
            .unwrap_or_else(|| panic!("{text:?} is not in the background"))
            .reason
            .as_str()
    };
    for (text, expected) in [
        ("**Author:**", "it is about the doc itself"),
        ("**Model:** opus", "it says something about the phase"),
        ("0 tests", "it says what was observed"),
        ("a printer", "it is about the operator steps"),
        (
            "80 mm",
            "a person does it before the first phase: Operator step 1: buy paper",
        ),
        (
            "One thing",
            "a person does it after the last phase: Operator step 2: sell something",
        ),
        ("it does", "it says what was observed"),
        ("by a committee", "an alternative that was not chosen"),
        ("None.", "there is no open question"),
        ("tills.md", "a reference"),
        ("Two shops", "it needs two repositories"),
    ] {
        assert!(reason(text).starts_with(expected), "{text}: {}", reason(text));
    }
    let unchecked: Vec<&str> = background
        .iter()
        .filter(|b| b.checked_by_no_work)
        .map(|b| b.text.as_str())
        .collect();
    assert_eq!(unchecked, ["Two shops use it"]);
}

/// The final audit reads the plan again, and names its sentences by number.
#[tokio::test]
async fn the_numbers_are_the_same_for_the_works_and_the_audit() {
    let Decomposition { works, background, .. } = run(&[reply()]).await.expect("accepted");
    let mut all: Vec<usize> = background.iter().map(|b| b.number).collect();
    for work in &works {
        all.extend(work.plan_requirements.iter().chain(&work.plan_criteria));
    }
    all.sort_unstable();
    all.dedup();
    assert_eq!(all, (1..=plan_items(DOC).len()).collect::<Vec<_>>());

    let numbered = numbered_plan(DOC);
    let sentences = binding_sentences(DOC, &works);
    for text in ["People can buy", "No accounts", "are integers", "Two shops"] {
        let number = item(text);
        assert!(
            sentences.iter().any(|s| s.number == number && s.text.contains(text)),
            "{text}"
        );
        let line = numbered.lines().find(|line| line.contains(text)).expect("the line");
        assert!(line.starts_with(&format!("[{number}] - ")), "{line}");
    }
    for work in &works {
        let brief = work.brief.as_deref().expect("a brief");
        for number in &work.plan_requirements {
            assert!(brief.contains(&format!("[{number}]")), "{number} in {brief}");
        }
    }
}

#[tokio::test]
async fn the_model_sees_only_the_numbers_that_it_assigns() {
    let frame = Frame::new(read_doc(DOC, REPO).expect("a good doc"), &[], Path::new("."));
    let text = frame.numbered(DOC);
    let goal = item("People can buy");
    assert!(
        text.contains(&format!("\n[{goal}] - People can buy things\n")),
        "{text}"
    );
    for line in [
        "\n- Keep what was picked",
        "\n**Model:** opus",
        "\nNone.\n",
        "\n- One thing\n",
    ] {
        assert!(text.contains(line), "{line:?} in {text}");
    }

    let llm = ScriptedLlm::new();
    let needle = format!(
        "- {CART}\n  - paths: `src/cart.rs`, `docs/shop.md`\n- {TILL}\n- {RECEIPT}\n\nNumbered items for you to assign: {}\n",
        frame.open_numbers()
    );
    llm.queue_tool_keyed(&needle, submitted(&reply()));
    let dir = TempDir::new().expect("tempdir");
    let done = decompose(&plan(DOC), dir.path(), &OnlyPhases(&llm), &DecomposerConfig::default()).await;
    assert_eq!(done.expect("accepted").works.len(), 3);
}

// ---------- Wrong replies ----------

#[tokio::test]
async fn a_reply_that_moves_an_item_of_a_phase_is_refused() {
    let task = item("Add up the prices");
    let moved = format!("you assign only the items with a number in front: {task}.");
    let mut to_another = reply();
    to_another["phases"][2]["plan_requirements"][0]["items"] =
        json!([item("No accounts").to_string(), task.to_string()]);
    let mut as_criterion = reply();
    as_criterion["phases"][0]["plan_criteria"] = json!([task.to_string()]);
    let mut dropped = reply();
    dropped["background"][0]["items"] = json!([item("Two shops").to_string(), task.to_string()]);
    for reply in [to_another, as_criterion, dropped] {
        let text = refused(&reply).await;
        assert!(text.contains(&moved), "{text}");
    }
}

/// A range can have an item in the middle that has its place already.
#[tokio::test]
async fn an_item_that_stays_where_it_is_does_no_harm() {
    let mut again = reply();
    let (first, last) = (item("`cargo test` passes"), item("Two shops"));
    again["phases"][2]["plan_criteria"] = json!([format!("{first}-{last}")]);
    again["phases"][1]["plan_criteria"] = json!([item("Add up the prices").to_string()]);
    again["background"] = json!([]);
    let Decomposition { works, background, .. } = run(&[again]).await.expect("accepted");
    assert_eq!(works[2].plan_criteria, [item("`cargo test receipt`"), first, last]);
    assert!(background.iter().any(|b| b.number == item("it does")));
    assert!(works[1].plan_requirements.contains(&item("Add up the prices")));
}

#[tokio::test]
async fn a_reply_with_other_phases_than_the_doc_is_refused() {
    let mut renamed = reply();
    renamed["phases"][1]["phase"] = json!("Phase 2: Build the till");
    let mut left_out = reply();
    left_out["phases"].as_array_mut().expect("phases").remove(1);
    let mut one_more = reply();
    let mut extra = one_more["phases"][2].clone();
    extra["phase"] = json!("Phase 3: Polish");
    one_more["phases"].as_array_mut().expect("phases").push(extra);
    let mut twice = reply();
    let same = twice["phases"][2].clone();
    twice["phases"].as_array_mut().expect("phases").push(same);

    let missing = format!("Phases of the doc without an entry in `phases`: {TILL:?}.");
    let unknown = "Copy each heading as it stands, and add none: ";
    for (reply, expected) in [
        (
            &renamed,
            vec![missing.clone(), format!("{unknown}\"Phase 2: Build the till\".")],
        ),
        (&left_out, vec![missing]),
        (&one_more, vec![format!("{unknown}\"Phase 3: Polish\".")]),
        (&twice, vec![format!("Phases with more than one entry: {RECEIPT:?}.")]),
    ] {
        let text = refused(reply).await;
        for part in expected {
            assert!(text.contains(&part), "{part:?} in {text}");
        }
    }
}

#[tokio::test]
async fn a_shared_goal_without_parts_is_refused() {
    let mut reply = reply();
    let requirement = reply["phases"][1]["plan_requirements"][0]
        .as_object_mut()
        .expect("an object");
    requirement.remove("part");
    let text = refused(&reply).await;
    let goal = item("People can buy");
    let fault = format!("Items with several owners, where {TILL:?} does not say its `part`: {goal}.");
    assert!(text.contains(&fault), "{text}");
}

#[tokio::test]
async fn an_item_that_nobody_owns_is_refused() {
    let mut reply = reply();
    reply["background"] = json!([]);
    let text = refused(&reply).await;
    let number = item("Two shops");
    assert!(
        text.contains(&format!("neither a Work nor a `background` entry: {number}.")),
        "{text}"
    );
    reply["background"] = json!([{"items": [number.to_string()], "reason": " "}]);
    let text = refused(&reply).await;
    assert!(text.contains("with a blank `reason`"), "{text}");
}

#[tokio::test]
async fn a_path_that_cannot_be_allowed_is_refused() {
    let mut outside = reply();
    outside["phases"][1]["paths"] = json!([{"path": "../till.rs", "use": "change"}]);
    let text = refused(&outside).await;
    assert!(
        text.contains(&format!("{TILL:?} may not change \"../till.rs\": ")),
        "{text}"
    );

    let mut only_read = reply();
    only_read["phases"][1]["paths"] = json!([{"path": "/etc/till.conf", "use": "read"}]);
    let text = refused(&only_read).await;
    assert!(
        text.contains("creates, changes or deletes: \"Phase 2: Add the till\"."),
        "{text}"
    );
    assert!(!text.contains("may not change"), "reading is no change: {text}");

    let mut twice = reply();
    twice["phases"][0]["paths"][2] = json!({"path": "src/lib.rs", "use": "read"});
    let text = refused(&twice).await;
    assert!(
        text.contains(&format!("{CART:?} sorts \"src/lib.rs\" in two ways")),
        "{text}"
    );
    let text = first_faults(twice, &[]);
    assert!(
        text.contains(&format!("as the doc has it: {CART:?}: `docs/shop.md`.")),
        "{text}"
    );
}

/// With many phases, one retry for each fault would not be enough.
#[tokio::test]
async fn all_faults_are_named_at_once_and_the_retry_repairs_them() {
    let mut wrong = reply();
    wrong["phases"][0]["brief"] = json!("  ");
    wrong["phases"][1]["paths"] = json!([]);
    wrong["phases"][2]["phase"] = json!("Phase 9");
    wrong["background"] = json!([]);
    let llm = ScriptedLlm::new();
    llm.queue_tool(submitted(&wrong));
    let two_shops = item("Two shops");
    let faults = format!(
        "    the reply does not fill the phases of the doc.\n    \
         Phases of the doc without an entry in `phases`: {RECEIPT:?}.\n    \
         Entries in `phases` that are no phase of the doc. Copy each heading as it stands, and add none: \"Phase 9\".\n    \
         Phases with a blank `brief`: {CART:?}.\n    \
         Phases without a path to change. List every file that the phase creates, changes or deletes: {TILL:?}.\n    \
         the reply does not assign the numbered items of the Plan correctly.\n    \
         Items with neither a Work nor a `background` entry: {}, {two_shops}.",
        item("`cargo test` passes")
    );
    llm.queue_tool_keyed(&faults, submitted(&reply()));
    let dir = TempDir::new().expect("tempdir");
    let done = decompose(&plan(DOC), dir.path(), &OnlyPhases(&llm), &DecomposerConfig::default()).await;
    assert_eq!(done.expect("the second reply").works.len(), 3);
}

#[tokio::test]
async fn a_reply_of_another_shape_is_refused() {
    let shape = json!({"children": []});
    let error = run(&[shape.clone(), shape.clone(), shape]).await.expect_err("refused");
    assert!(matches!(error, DecomposerError::MalformedChildren(_)), "{error:?}");
}

// ---------- What the audit of 2026-12-27 found ----------

/// The good reply to `doc`, whose phases are those of `DOC`, changed by `change`. The
/// target has `files`.
async fn run_on(doc: &str, files: &[&str], change: impl Fn(&mut Value)) -> Result<Decomposition, String> {
    let dir = TempDir::new().expect("tempdir");
    for file in files {
        let path = dir.path().join(file);
        std::fs::create_dir_all(path.parent().expect("a folder")).expect("the folder");
        std::fs::write(path, "").expect("the file");
    }
    let mut reply = reply();
    change(&mut reply);
    let llm = ScriptedLlm::new();
    (0..3).for_each(|_| llm.queue_tool(submitted(&reply)));
    let result = decompose(&plan(doc), dir.path(), &OnlyPhases(&llm), &DecomposerConfig::default()).await;
    result.map_err(|error| error.to_string())
}

/// Without a part, both Works would have to build the whole goal.
#[tokio::test]
async fn a_shared_goal_as_a_criterion_is_refused() {
    let goal = item("People can buy").to_string();
    let mut reply = reply();
    for phase in 0..2 {
        let phase = &mut reply["phases"][phase];
        phase["plan_requirements"].as_array_mut().expect("a list").remove(0);
        phase["plan_criteria"] = json!([goal]);
    }
    let text = refused(&reply).await;
    assert!(
        text.contains(&format!(
            "several owners in `plan_criteria`, which belong in `plan_requirements` with a `part` for each: {goal}."
        )),
        "{text}"
    );
}

#[test]
fn a_file_that_only_looks_like_the_named_one_is_no_use_for_it() {
    for wrong in ["src", "cart.rs"] {
        let mut reply = reply();
        reply["phases"][0]["paths"][0]["path"] = json!(wrong);
        let text = first_faults(reply, &["src/cart.rs"]);
        assert!(
            text.contains(&format!("as the doc has it: {CART:?}: `src/cart.rs`.")),
            "{wrong}: {text}"
        );
    }
}

#[tokio::test]
async fn a_folder_that_allows_what_is_only_read_is_refused() {
    let result = run_on(DOC, &[], |reply| {
        reply["phases"][0]["paths"] = json!([
            {"path": "src/", "use": "change"},
            {"path": "docs/", "use": "change"},
            {"path": "docs/shop.md", "use": "read"},
        ]);
    });
    let text = result.await.expect_err("refused");
    assert!(
        text.contains(&format!(
            "{CART:?} only reads `docs/shop.md`, and `docs/` would allow to change it"
        )),
        "{text}"
    );
}

#[tokio::test]
async fn a_path_that_can_be_two_files_is_refused() {
    let files = ["core/src/till.rs", "web/src/till.rs"];
    let text = run_on(DOC, &files, |_| {}).await.expect_err("refused");
    assert!(
        text.contains("\"src/till.rs\" can be `core/src/till.rs` or `web/src/till.rs`"),
        "{text}"
    );
}

#[tokio::test]
async fn a_file_that_a_task_says_to_change_is_not_only_read() {
    let doc = DOC.replace(
        "- Keep what was picked in `src/cart.rs`",
        "- Edit `src/cart.rs`: keep what was picked in `src/cart.rs`",
    );
    let read_only = |reply: &mut Value| reply["phases"][0]["paths"][0]["use"] = json!("read");
    let text = run_on(&doc, &[], read_only).await.expect_err("refused");
    assert!(
        text.contains(&format!(
            "{CART:?} has a task to change `src/cart.rs`, and may not change it"
        )),
        "{text}"
    );
    // Under a lead-in the same words can forbid it.
    let doc = DOC.replace(
        "- Keep what was picked in `src/cart.rs`",
        "- Never do this:\n  - Edit `src/cart.rs`\n- Keep what was picked",
    );
    let result = run_on(&doc, &[], |reply| {
        read_only(reply);
        renumber_behind(reply, item("Keep what was picked"));
    });
    result.await.expect("only read");
}

#[tokio::test]
async fn a_sentence_over_a_list_reaches_the_work_as_binding() {
    let doc = DOC.replace("- Print it", "- Print it\n- Never change these files:\n  - src/auth.rs");
    let works = run_on(&doc, &[], |reply| renumber_behind(reply, item("Print it")))
        .await
        .expect("accepted")
        .works;
    let brief = works[2].brief.as_deref().expect("a brief");
    let task = item("Print it") + 1;
    assert!(
        brief.contains(&format!(
            "- (for all below) Never change these files:\n  - [{task}] src/auth.rs"
        )),
        "{brief}"
    );
}

/// One more item stands behind the item `at`.
fn renumber_behind(reply: &mut Value, at: usize) {
    let shift = |entry: &mut Value| {
        let number: usize = entry.as_str().expect("a number").parse().expect("a number");
        if number > at {
            *entry = json!((number + 1).to_string());
        }
    };
    let shift_all = |list: &mut Value| list.as_array_mut().into_iter().flatten().for_each(shift);
    for phase in reply["phases"].as_array_mut().expect("phases") {
        phase.get_mut("plan_criteria").map(shift_all);
        for owned in phase["plan_requirements"].as_array_mut().expect("a list") {
            shift_all(&mut owned["items"]);
        }
    }
    shift_all(&mut reply["background"][0]["items"]);
}

/// "Phase 2 results" begins no phase, so its criterion is about the whole doc.
#[tokio::test]
async fn a_criterion_about_the_doc_is_shown_as_unchecked_whatever_its_heading() {
    let doc = DOC.replace(
        "- [ ] Two shops use it",
        "\n### Phase 2 results\n\n- [ ] Two shops use it",
    );
    let background = run_on(&doc, &[], |_| {}).await.expect("accepted").background;
    let unchecked: Vec<&str> = background
        .iter()
        .filter(|b| b.checked_by_no_work)
        .map(|b| b.text.as_str())
        .collect();
    assert_eq!(unchecked, ["Two shops use it"]);
}

#[tokio::test]
async fn what_was_observed_under_a_goal_is_background_and_no_rule() {
    let doc = DOC.replace(
        "- The till is never wrong",
        "- The till is never wrong\n  Observed on main: it is",
    );
    let made = run_on(&doc, &[], |reply| renumber_behind(reply, item("never wrong")))
        .await
        .expect("accepted");
    let observed = item("never wrong") + 1;
    let found = made
        .background
        .iter()
        .find(|b| b.number == observed)
        .expect("in the background");
    assert!(
        found.reason.starts_with("it says what was observed"),
        "{}",
        found.reason
    );
    assert!(
        !binding_sentences(&doc, &made.works)
            .iter()
            .any(|s| s.number == observed)
    );
    assert!(!made.works.iter().any(|w| w.rules.iter().any(|r| r.number == observed)));
}

// ---------- Many phases ----------

/// The faults of a goal fit into 2048 bytes, and those of many phases do not.
#[tokio::test]
async fn a_long_list_of_faults_reaches_the_model_to_its_end() {
    let phase = |at: usize| format!("Phase {at}: {}", "A long name for a small part ".repeat(3).trim());
    let phases = (1..=30).map(|at| format!("## {}\n- Build it\n- **Success criteria:** it is there\n", phase(at)));
    let doc = format!("# Many\n\n{}", phases.collect::<String>());
    let filled = |paths: Value| {
        let entries = (1..=30).map(|at| json!({"phase": phase(at), "brief": "Build it.", "paths": paths}));
        json!({"phases": entries.collect::<Vec<_>>()})
    };
    let llm = ScriptedLlm::new();
    llm.queue_tool(submitted(&filled(json!([]))));
    let last = format!("{:?}.\n", phase(30));
    llm.queue_tool_keyed(&last, submitted(&filled(json!([{"path": "a.rs", "use": "change"}]))));
    let dir = TempDir::new().expect("tempdir");
    let done = decompose(&plan(&doc), dir.path(), &OnlyPhases(&llm), &DecomposerConfig::default()).await;
    assert_eq!(done.expect("the second reply").works.len(), 30);
}

/// This plan without its operator steps: 24 phases, which is more than `max-children`.
#[tokio::test]
async fn a_doc_with_24_phases_gives_24_works() {
    let doc = include_str!("../../tests/fixtures/trusted-branch-plan.md");
    let start = doc.find("### Operator steps\n").expect("the operator steps");
    let end = start + doc[start..].find("\n## ").expect("the section after them");
    let doc = format!("{}{}", &doc[..start], &doc[end..]);
    let read = read_doc(&doc, "scottidler/loopr").expect("it can be built");
    let frame = Frame::new(read.clone(), &[], Path::new("."));
    let open: Vec<String> = frame.open().iter().map(ToString::to_string).collect();
    let phases = read.phases.iter().enumerate().map(|(at, phase)| {
        let named = frame.phases_to_fill()[at].paths.replace('`', "");
        let mut paths = vec![json!({"path": format!("src/p{at}.rs"), "use": "change"})];
        paths.extend(
            named
                .split(", ")
                .filter(|p| !p.is_empty())
                .map(|p| json!({"path": p, "use": "read"})),
        );
        let owned = if at == 23 { open.clone() } else { Vec::new() };
        json!({"phase": phase.heading, "brief": "Build it.", "paths": paths, "plan_requirements": [{"items": owned}]})
    });
    let reply = json!({"phases": phases.collect::<Vec<_>>()});
    let mut plan = Plan::new(doc.clone());
    plan.doc = Some(read.source("scottidler/loopr"));
    let llm = ScriptedLlm::new();
    llm.queue_tool(submitted(&reply));
    let config = DecomposerConfig::default();
    assert!(config.max_children < 24);
    let dir = TempDir::new().expect("tempdir");
    let done = decompose(&plan, dir.path(), &OnlyPhases(&llm), &config)
        .await
        .expect("accepted");
    assert_eq!(done.works.len(), 24);
    for (work, phase) in done.works.iter().zip(&read.phases) {
        assert_eq!(work.title, phase.heading);
        assert_eq!(work.plan_criteria, phase.criteria);
        assert!(phase.tasks.iter().all(|task| work.plan_requirements.contains(task)));
    }
    // 24 briefs of 250 words fill half of the default reply.
    assert_eq!(frame.brief_max_words(), 250);
}

/// The doc was fine when the Plan was made, so another loopr reads it now.
#[tokio::test]
async fn a_doc_that_is_no_longer_accepted_costs_no_call() {
    let mut plan = plan(DOC);
    plan.goal = plan.goal.replace("None.", "- Who pays?");
    let llm = ScriptedLlm::new();
    let dir = TempDir::new().expect("tempdir");
    let error = decompose(&plan, dir.path(), &OnlyPhases(&llm), &DecomposerConfig::default()).await;
    let error = error.expect_err("refused");
    assert!(matches!(error, DecomposerError::Refused(_)), "{error:?}");
    assert!(error.to_string().contains("Who pays?"), "{error}");
}
