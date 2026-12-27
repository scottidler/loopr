//! loopr insists once: what cannot make the build wrong is refused the first time, and
//! recorded when it comes back. The rest is refused as often as it comes.

use domain::{SentenceKind, WorkId};

use super::*;

const LEFT_OUT: [&str; 3] = ["never wrong", "No accounts", "are integers"];

/// The reply without owners for the items `LEFT_OUT`, which are background instead.
fn without_owners() -> Value {
    let mut reply = reply();
    reply["phases"][0]["plan_requirements"][1]["items"] = json!([]);
    reply["phases"][2]["plan_requirements"] = json!([]);
    reply["phases"][1]["plan_requirements"][1]["items"] = json!([]);
    put_off(&mut reply, &LEFT_OUT);
    reply
}

fn put_off(reply: &mut Value, texts: &[&str]) {
    let background = reply["background"].as_array_mut().expect("a list");
    background.push(json!({"items": items(texts), "reason": "it is done already"}));
}

/// The numbers of `LEFT_OUT`, as an error writes them.
fn left_out() -> String {
    let [till, accounts, prices] = LEFT_OUT.map(item);
    assert_eq!(till + 1, accounts);
    format!("{till}-{accounts}, {prices}")
}

async fn answers(replies: Vec<Result<ToolCall, LlmError>>, config: &DecomposerConfig) -> Result<Decomposition, String> {
    let llm = ScriptedLlm::new();
    replies.into_iter().for_each(|reply| llm.queue_tool(reply));
    let dir = TempDir::new().expect("tempdir");
    let result = decompose(&plan(DOC), dir.path(), &OnlyPhases(&llm), config).await;
    assert!(llm.is_empty(), "a reply was not asked for");
    result.map_err(|error| error.to_string())
}

#[tokio::test]
async fn a_decision_that_stays_in_the_background_is_asked_about_once_and_then_recorded() {
    let llm = ScriptedLlm::new();
    llm.queue_tool(submitted(&without_owners()));
    // The goals are asked about in a call of their own.
    let question = format!(
        "    Decisions in `background`, to look at once more: {}. Decide for each one.",
        item("are integers")
    );
    llm.queue_tool_keyed(&question, submitted(&without_owners()));
    let dir = TempDir::new().expect("tempdir");
    let done = decompose(&plan(DOC), dir.path(), &OnlyPhases(&llm), &DecomposerConfig::default()).await;
    let Decomposition { works, background, .. } = done.expect("the second reply");
    assert!(llm.is_empty(), "nobody asked");

    let sentences = binding_sentences(DOC, &works);
    for (text, kind) in LEFT_OUT
        .into_iter()
        .zip([SentenceKind::Rule, SentenceKind::Rule, SentenceKind::Decision])
    {
        let number = item(text);
        let kept = background.iter().find(|b| b.number == number).expect(text);
        assert!(kept.checked_by_no_work, "{text}");
        assert_eq!(kept.reason, "it is done already");
        assert!(!works.iter().any(|w| w.plan_requirements.contains(&number)), "{text}");
        // This is why it may be there: the final audit looks at it all the same.
        let audited = sentences.iter().find(|s| s.number == number).expect(text);
        assert_eq!(audited.kind, kind, "{text}");
    }
    let unowned = background.iter().filter(|b| b.checked_by_no_work).count();
    assert_eq!(unowned, 4, "with the criterion that no phase can meet");
}

#[tokio::test]
async fn without_the_final_audit_a_goal_is_never_background() {
    let config = DecomposerConfig {
        final_audit: false,
        ..Default::default()
    };
    let replies = (0..3).map(|_| submitted(&without_owners())).collect();
    let text = answers(replies, &config).await.expect_err("refused");
    let fault = format!(
        "Goals, non-goals and decisions in `background`, which belong to a Work: {}.",
        left_out()
    );
    assert!(text.contains(&fault), "{text}");
}

/// The model is told only what is true for this target.
#[test]
fn the_prompt_says_whether_a_goal_can_be_background() {
    let loader = context::PromptLoader::new(None, None).expect("the prompts");
    let rules = |audited| crate::prompt::assemble_doc_system(&loader, "(empty)", audited).expect("the rules");
    let (refused, asks_for_no_work) = ("in `background` is rejected.", "A few of them ask for no work:");
    assert!(rules(true).contains(asks_for_no_work) && !rules(true).contains(refused));
    assert!(!rules(false).contains(asks_for_no_work) && rules(false).contains(refused));
}

/// The prompt after it asks the same, so the question was seen once.
#[tokio::test]
async fn after_a_call_that_broke_off_the_same_is_asked_again() {
    let llm = ScriptedLlm::new();
    llm.queue_tool(submitted(&without_owners()));
    let question = format!("to look at once more: {}.", item("are integers"));
    let broken = LlmError::Retryable {
        reason: RetryableReason::Overloaded,
    };
    llm.queue_tool_keyed(&question, Err(broken));
    llm.queue_tool_keyed(
        "Your last answer to this brought nothing:\n\n    LLM call failed",
        submitted(&json!({"phases": []})),
    );
    let dir = TempDir::new().expect("tempdir");
    let done = decompose(&plan(DOC), dir.path(), &OnlyPhases(&llm), &DecomposerConfig::default()).await;
    assert_eq!(done.expect("the third call").works.len(), 3);
    assert!(llm.is_empty());
}

/// The owners stand at the end of the error, and its end is what gets lost.
#[tokio::test]
async fn a_question_that_was_cut_off_is_asked_again() {
    let phase = |at: usize| format!("Phase {at}: {}", "A long name for a small part ".repeat(4).trim());
    let phases = (1..=50).map(|at| format!("## {}\n- Build it\n- **Success criteria:** it is there\n", phase(at)));
    let doc = format!(
        "# Many\n\n## Decisions\n\n- It is fast\n\n{}",
        phases.collect::<String>()
    );
    let filled = |brief: &str, paths: Value| {
        let entries = (1..=50).map(|at| json!({"phase": phase(at), "brief": brief, "paths": paths}));
        let background = json!([{"items": ["1"], "reason": "it is"}]);
        submitted(&json!({"phases": entries.collect::<Vec<_>>(), "background": background}))
    };
    let good = || filled("Build it.", json!([{"path": "a.rs", "use": "change"}]));
    let llm = ScriptedLlm::new();
    llm.queue_tool(filled(" ", json!([])));
    llm.queue_tool_keyed("[error truncated from", good());
    llm.queue_tool_keyed("to look at once more: 1.", good());
    let dir = TempDir::new().expect("tempdir");
    let done = decompose(&plan(&doc), dir.path(), &OnlyPhases(&llm), &DecomposerConfig::default()).await;
    assert_eq!(done.expect("the third reply").works.len(), 50);
    assert!(llm.is_empty(), "it was not asked a second time");
}

#[tokio::test]
async fn an_item_with_an_owner_is_no_background_whatever_else_the_reply_says() {
    let mut twice = reply();
    put_off(&mut twice, &LEFT_OUT);
    let blank = json!({"items": items(&["lives in memory"]), "reason": " "});
    twice["background"].as_array_mut().expect("a list").push(blank);
    let Decomposition { works, background, .. } = run(&[twice]).await.expect("accepted at once");
    let owners = |text: &str| {
        let number = item(text);
        assert!(!background.iter().any(|b| b.number == number), "{text}");
        let owners = works.iter().filter(|w| w.plan_requirements.contains(&number));
        owners.map(|w| w.id.clone()).collect::<Vec<WorkId>>()
    };
    assert_eq!(owners("never wrong"), [works[1].id.clone()]);
    assert_eq!(owners("No accounts"), [works[0].id.clone(), works[2].id.clone()]);
    assert_eq!(owners("lives in memory"), [works[0].id.clone()]);
}

#[tokio::test]
async fn a_path_that_stays_unsorted_is_asked_for_once_and_then_recorded() {
    let mut unsorted = reply();
    unsorted["phases"][0]["paths"].as_array_mut().expect("paths").pop();
    let question = format!("written as the doc has it: {CART:?}: `docs/shop.md`.");
    assert!(first_faults(unsorted.clone(), &[]).contains(&question));
    let works = run(&[unsorted.clone(), unsorted])
        .await
        .expect("the second reply")
        .works;
    assert_eq!(works[0].unsorted_paths, ["docs/shop.md"]);
    assert_eq!(works[0].files, ["src/cart.rs", "src/lib.rs"], "it has no permission");
    assert!(!works[0].sorted_paths.iter().any(|p| p.path == "docs/shop.md"));
    assert!(works[1].unsorted_paths.is_empty());
}

#[tokio::test]
async fn a_path_that_a_task_says_to_change_is_never_left_out() {
    let doc = DOC.replace("- Keep what was picked in `src/cart.rs`", "- Edit `src/cart.rs`");
    let result = run_on(&doc, &[], |reply| {
        reply["phases"][0]["paths"].as_array_mut().expect("paths").remove(0);
    });
    let text = result.await.expect_err("refused three times");
    assert!(
        text.contains(&format!("{CART:?} has a task to change `src/cart.rs`")),
        "{text}"
    );
}

/// "docs/shop.md" is in no folder of the root, and in two others.
#[tokio::test]
async fn a_name_that_can_be_several_files_is_an_example_and_no_permission() {
    let files = ["old/docs/shop.md", "new/docs/shop.md"];
    let sorted_as = |purpose: &'static str| {
        run_on(DOC, &files, move |reply| {
            reply["phases"][0]["paths"][2] = json!({"path": "docs/shop.md", "use": purpose});
        })
    };
    let works = sorted_as("example").await.expect("accepted").works;
    assert!(works[0].unsorted_paths.is_empty(), "{:?}", works[0].unsorted_paths);
    assert_eq!(works[0].sorted_paths[2].purpose, PathUse::Example);
    let text = sorted_as("change").await.expect_err("refused three times");
    assert!(
        text.contains("\"docs/shop.md\" can be `new/docs/shop.md` or `old/docs/shop.md`"),
        "{text}"
    );
}

/// The first reply for the lists below: only a brief is missing.
fn first() -> Value {
    let mut reply = reply();
    reply["phases"][1]["brief"] = json!("");
    reply
}

fn is_owned_by(made: &Decomposition, text: &str) -> Vec<usize> {
    let owners = (0..3).filter(|at| made.works[*at].plan_requirements.contains(&item(text)));
    owners.collect()
}

#[tokio::test]
async fn what_a_retry_leaves_out_keeps_the_last_answer() {
    let mut shorter = reply();
    for phase in shorter["phases"].as_array_mut().expect("phases") {
        phase["plan_requirements"] = json!([]);
        phase["plan_criteria"] = json!([]);
    }
    shorter["background"] = json!([]);
    shorter["phases"][0]["paths"] = json!([{"path": "src/lib.rs", "use": "change"}]);
    let made = run(&[first(), shorter]).await.expect("the second reply");
    assert_eq!(is_owned_by(&made, "People can buy"), [0, 1]);
    assert_eq!(is_owned_by(&made, "No accounts"), [0, 2]);
    assert_eq!(is_owned_by(&made, "never wrong"), [1]);
    let brief = made.works[0].brief.as_deref().expect("a brief");
    assert!(
        brief.contains("This Work's part: things can be picked. Also given to"),
        "{brief}"
    );
    assert!(made.works[2].plan_criteria.contains(&item("`cargo test` passes")));
    let two_shops = made.background.iter().find(|b| b.number == item("Two shops"));
    assert_eq!(
        two_shops.expect("in the background").reason,
        "it needs two repositories"
    );
    assert_eq!(made.works[0].files, ["src/cart.rs", "src/lib.rs"]);
    assert_eq!(made.works[0].sorted_paths[2].purpose, PathUse::Read);
    assert!(made.works[0].unsorted_paths.is_empty());
}

#[tokio::test]
async fn a_retry_changes_nothing_that_was_right() {
    let mut other = reply();
    other["phases"][0]["plan_requirements"] = json!([
        {"items": items(&["People can buy"])},
        {"items": items(&["lives in memory"])},
    ]);
    other["phases"][0]["paths"] = json!([
        {"path": "src/cart.rs", "use": "read"},
        {"path": "src/", "use": "change"},
        {"path": "../etc", "use": "change"},
    ]);
    other["phases"][0]["brief"] = json!("Something else.");
    other["phases"][0]["acceptance_criteria"] = json!(["it is fast"]);
    other["phases"][1]["plan_requirements"] = json!([]);
    other["phases"][2]["plan_requirements"] = json!([{"items": [item("Add up the prices").to_string(), "x", "900"]}]);
    let stranger = json!({"phase": "Phase 9", "brief": "More.", "paths": []});
    other["phases"].as_array_mut().expect("phases").push(stranger);
    put_off(&mut other, &["are integers", "Keep what was picked"]);
    let made = run(&[first(), other]).await.expect("the second reply");
    let expected = accepted().await;
    for (work, expected) in made.works.iter().zip(&expected) {
        assert_eq!(work.brief, expected.brief);
        assert_eq!(work.files, expected.files);
        assert_eq!(work.sorted_paths, expected.sorted_paths);
        assert_eq!(work.plan_requirements, expected.plan_requirements);
        assert_eq!(work.plan_criteria, expected.plan_criteria);
        assert_eq!(criteria(work), criteria(expected));
    }
}

#[tokio::test]
async fn a_new_fault_in_an_answer_is_asked_about_and_the_rest_of_the_answer_stays() {
    let mut first = reply();
    first["phases"][0]["plan_requirements"]
        .as_array_mut()
        .expect("a list")
        .remove(0);
    first["phases"][1]["plan_requirements"][0]["items"] = json!([]);
    first["phases"][1]["brief"] = json!("");
    let mut without_a_part = reply();
    let requirement = &mut without_a_part["phases"][1]["plan_requirements"][0];
    requirement.as_object_mut().expect("an object").remove("part");
    let goal = item("People can buy");
    let llm = ScriptedLlm::new();
    llm.queue_tool(submitted(&first));
    llm.queue_tool_keyed(&format!("a `background` entry: {goal}."), submitted(&without_a_part));
    let mut last = reply();
    last["phases"][1]["brief"] = json!("Another one.");
    let asks = format!(
        "This is what it says about them now:\n\n    - [{goal}]: {CART} (part: things can be picked); {TILL} (without a part)\n"
    );
    llm.queue_tool_keyed(&asks, submitted(&last));
    let dir = TempDir::new().expect("tempdir");
    let done = decompose(&plan(DOC), dir.path(), &OnlyPhases(&llm), &DecomposerConfig::default()).await;
    let works = done.expect("the third reply").works;
    let brief = works[1].brief.as_deref().expect("a brief");
    assert!(brief.contains("\n\nIt reads the cart.\n"), "{brief}");
    assert!(brief.contains("This Work's part: things can be paid."), "{brief}");
}

#[tokio::test]
async fn silence_leaves_a_decision_in_the_background_and_an_item_without_an_owner() {
    let nothing = json!({"phases": []});
    let made = run(&[without_owners(), nothing.clone()])
        .await
        .expect("the second reply");
    assert!(made.background.iter().any(|b| b.number == item("are integers")));

    let mut missing = reply();
    missing["background"] = json!([]);
    let error = run(&[missing, nothing.clone(), nothing]).await.expect_err("refused");
    let fault = format!("neither a Work nor a `background` entry: {}.", item("Two shops"));
    assert!(error.to_string().contains(&fault), "{error}");
}

/// The first reply allows a folder with a file in it that is only read. The second one names
/// the file that changes, and something that nobody asked about.
#[tokio::test]
async fn a_folder_that_allows_too_much_is_replaced_by_the_files_that_change() {
    let mut wide = reply();
    wide["phases"][0]["paths"] = json!([
        {"path": "src/", "use": "change"},
        {"path": "src/cart.rs", "use": "read"},
        {"path": "docs/shop.md", "use": "read"},
    ]);
    let mut narrow = reply();
    narrow["phases"][0]["paths"] = json!([
        {"path": "src/lib.rs", "use": "change"},
        {"path": "docs/shop.md", "use": "change"},
        {"path": "tests/", "use": "change"},
    ]);
    let made = run(&[wide.clone(), narrow]).await.expect("the second reply");
    assert_eq!(made.works[0].files, ["src/lib.rs"]);
    let read = |path: &&SortedPath| path.purpose == PathUse::Read;
    assert_eq!(made.works[0].sorted_paths.iter().filter(read).count(), 2);
    // The file that was only read is the one that changes.
    let made = run(&[wide, reply()]).await.expect("the second reply");
    assert_eq!(made.works[0].files, ["src/cart.rs", "src/lib.rs"]);
}

/// The first reply changes a file that can be one of two. The others leave it out.
#[tokio::test]
async fn a_path_that_was_refused_does_not_come_back() {
    let dir = TempDir::new().expect("tempdir");
    for folder in ["core/src", "web/src"] {
        std::fs::create_dir_all(dir.path().join(folder)).expect("the folder");
        std::fs::write(dir.path().join(folder).join("cart.rs"), "").expect("the file");
    }
    let mut silent = reply();
    silent["phases"][0]["paths"].as_array_mut().expect("paths").remove(0);
    let llm = ScriptedLlm::new();
    [&reply(), &silent, &silent]
        .iter()
        .for_each(|reply| llm.queue_tool(submitted(reply)));
    let made = decompose(&plan(DOC), dir.path(), &OnlyPhases(&llm), &DecomposerConfig::default()).await;
    let works = made.expect("the third reply").works;
    assert_eq!(works[0].files, ["src/lib.rs"]);
    assert_eq!(works[0].unsorted_paths, ["src/cart.rs"]);
}
