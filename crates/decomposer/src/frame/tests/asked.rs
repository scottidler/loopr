//! loopr insists once: what cannot make the build wrong is refused the first time, and
//! recorded when it comes back. The rest is refused as often as it comes.

use domain::{SentenceKind, WorkId};
use llm::RetryableReason;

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
    let result = decompose(&plan(DOC), dir.path(), &llm, config).await;
    assert!(llm.is_empty(), "a reply was not asked for");
    result.map_err(|error| error.to_string())
}

#[tokio::test]
async fn a_goal_that_stays_in_the_background_is_asked_about_once_and_then_recorded() {
    let llm = ScriptedLlm::new();
    llm.queue_tool(submitted(&without_owners()));
    let question = format!(
        "    Goals, non-goals and decisions in `background`, to look at once more: {}. Decide for each one.",
        left_out()
    );
    llm.queue_tool_keyed(&question, submitted(&without_owners()));
    let dir = TempDir::new().expect("tempdir");
    let done = decompose(&plan(DOC), dir.path(), &llm, &DecomposerConfig::default()).await;
    let Decomposition { works, background } = done.expect("the second reply");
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

/// An answer about one goal is none about another.
#[tokio::test]
async fn each_goal_is_asked_about() {
    let (goal, decision) = ("never wrong", "are integers");
    let with = |text: &str| {
        let mut reply = reply();
        let other = if text == goal { decision } else { goal };
        reply["phases"][1]["plan_requirements"][1]["items"] = json!(items(&[other]));
        put_off(&mut reply, &[text]);
        submitted(&reply)
    };
    let config = DecomposerConfig::default();
    let made = answers(vec![with(goal), with(decision), with(goal)], &config).await;
    let background = made.expect("it was asked before").background;
    assert!(
        background
            .iter()
            .any(|b| b.number == item(goal) && b.checked_by_no_work)
    );

    let last = answers(vec![with(goal), with(goal)], &config).await;
    last.expect("the same one again");
    let mut bad = reply();
    bad["phases"][1]["brief"] = json!("");
    let refused = answers(vec![with(goal), submitted(&bad), with(decision)], &config).await;
    let text = refused.expect_err("nobody asked about this one");
    assert!(
        text.contains(&format!("to look at once more: {}.", item(decision))),
        "{text}"
    );
}

/// The prompt after it has only the new error, so nobody has seen the question.
#[tokio::test]
async fn after_a_call_that_broke_off_it_is_asked_again() {
    let broken = Err(LlmError::Retryable {
        reason: RetryableReason::Overloaded,
    });
    let replies = vec![submitted(&without_owners()), broken, submitted(&without_owners())];
    let text = answers(replies, &DecomposerConfig::default()).await;
    let text = text.expect_err("refused");
    assert!(text.contains("to look at once more"), "{text}");
}

/// The owners stand at the end of the error, and its end is what gets lost.
#[tokio::test]
async fn a_question_that_was_cut_off_is_asked_again() {
    let phase = |at: usize| format!("Phase {at}: {}", "A long name for a small part ".repeat(4).trim());
    let phases = (1..=50).map(|at| format!("## {}\n- Build it\n- **Success criteria:** it is there\n", phase(at)));
    let doc = format!("# Many\n\n## Goals\n\n- It is fast\n\n{}", phases.collect::<String>());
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
    let done = decompose(&plan(&doc), dir.path(), &llm, &DecomposerConfig::default()).await;
    assert_eq!(done.expect("the third reply").works.len(), 50);
    assert!(llm.is_empty(), "it was not asked a second time");
}

#[tokio::test]
async fn an_item_with_an_owner_is_no_background_whatever_else_the_reply_says() {
    let mut twice = reply();
    put_off(&mut twice, &LEFT_OUT);
    let blank = json!({"items": items(&["lives in memory"]), "reason": " "});
    twice["background"].as_array_mut().expect("a list").push(blank);
    let Decomposition { works, background } = run(&[twice]).await.expect("accepted at once");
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
    assert_eq!(made.works[0].files, ["src/lib.rs", "src/cart.rs"]);
    assert_eq!(made.works[0].sorted_paths[2].purpose, PathUse::Read);
    assert!(made.works[0].unsorted_paths.is_empty());
}

#[tokio::test]
async fn an_old_answer_never_overrides_a_new_one() {
    let mut other = reply();
    let owned = &mut other["phases"][0]["plan_requirements"];
    // The goal is at one phase only, the non-goal at the other two, and the decision is in
    // the background.
    *owned = json!([
        {"items": items(&["People can buy"])},
        {"items": items(&["lives in memory"])},
    ]);
    other["phases"][1]["plan_requirements"] = json!([
        {"items": items(&["never wrong"])},
        {"items": items(&["No accounts"]), "part": "keep it"},
    ]);
    put_off(&mut other, &["are integers"]);
    let made = run(&[first(), other.clone(), other]).await.expect("the third reply");
    assert_eq!(is_owned_by(&made, "People can buy"), [0]);
    assert_eq!(is_owned_by(&made, "No accounts"), [1, 2]);
    assert_eq!(is_owned_by(&made, "are integers"), Vec::<usize>::new());

    let mut only_read = reply();
    only_read["phases"][0]["paths"][0]["use"] = json!("read");
    let made = run(&[first(), only_read]).await.expect("the second reply");
    assert_eq!(made.works[0].files, ["src/lib.rs"]);
}

/// The second reply answers wrongly, and the third says nothing.
#[tokio::test]
async fn a_wrong_answer_takes_the_older_one_away() {
    let mut without_a_part = reply();
    let requirement = &mut without_a_part["phases"][1]["plan_requirements"][0];
    requirement.as_object_mut().expect("an object").remove("part");
    let mut silent = reply();
    for phase in 0..2 {
        let owned = silent["phases"][phase]["plan_requirements"].as_array_mut();
        owned.expect("a list").remove(0);
    }
    let error = run(&[first(), without_a_part, silent]).await.expect_err("refused");
    let missing = format!("neither a Work nor a `background` entry: {}.", item("People can buy"));
    assert!(error.to_string().contains(&missing), "{error}");
}

/// The first reply was asked about the goal, and the second does not say a word about it.
#[tokio::test]
async fn silence_is_no_answer_to_a_question() {
    let mut silent = reply();
    silent["phases"][1]["plan_requirements"][1]["items"] = json!([]);
    let mut asked = silent.clone();
    put_off(&mut asked, &["never wrong", "are integers"]);
    let replies = vec![submitted(&asked), submitted(&silent), submitted(&silent)];
    let text = answers(replies, &DecomposerConfig::default())
        .await
        .expect_err("refused");
    assert!(text.contains("neither a Work nor a `background` entry"), "{text}");
}

/// The first reply allows the whole folder, and the second only one file in it.
#[tokio::test]
async fn a_folder_that_was_narrowed_does_not_come_back() {
    let files = ["src/cart.rs", "src/lib.rs", "docs/shop.md"];
    let mut wide = first();
    wide["phases"][0]["paths"] = json!([{"path": "src/", "use": "change"}, {"path": "docs/shop.md", "use": "read"}]);
    let mut narrow = reply();
    narrow["phases"][0]["paths"] = json!([{"path": "src/lib.rs", "use": "change"}]);
    let dir = TempDir::new().expect("tempdir");
    for file in files {
        let path = dir.path().join(file);
        std::fs::create_dir_all(path.parent().expect("a folder")).expect("the folder");
        std::fs::write(path, "").expect("the file");
    }
    let llm = ScriptedLlm::new();
    [&wide, &narrow, &narrow]
        .iter()
        .for_each(|reply| llm.queue_tool(submitted(reply)));
    let made = decompose(&plan(DOC), dir.path(), &llm, &DecomposerConfig::default()).await;
    let made = made.expect("the third reply");
    assert!(llm.is_empty(), "nobody asked for the file");
    assert_eq!(made.works[0].files, ["src/lib.rs"]);
    assert_eq!(made.works[0].unsorted_paths, ["src/cart.rs"]);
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
    let made = decompose(&plan(DOC), dir.path(), &llm, &DecomposerConfig::default()).await;
    let works = made.expect("the third reply").works;
    assert_eq!(works[0].files, ["src/lib.rs"]);
    assert_eq!(works[0].unsorted_paths, ["src/cart.rs"]);
}
