//! A slip in a reply costs one small answer, and never the plan.

use std::sync::Mutex;

use llm::FatalReason;

use super::*;

fn broken() -> Result<ToolCall, LlmError> {
    // The quotation marks inside the text are not escaped, as in two recorded replies.
    submitted(&json!({"phases": "[{\"phase\": \"Phase 1: Add the cart\", \"brief\": \"drop \"this\" now\"}]"}))
}

fn cut_off() -> Result<ToolCall, LlmError> {
    Err(LlmError::Truncated {
        text: "SECRET-TEXT".to_string(),
        limit: 20_000,
        usage: Usage::default(),
    })
}

/// `reply()` without the brief of the till.
fn without_a_brief() -> Value {
    let mut reply = reply();
    reply["phases"][1]["brief"] = json!("");
    reply
}

/// What is missing in `without_a_brief()`, and nothing else.
fn only_the_brief() -> Value {
    json!({"phases": [{"phase": TILL, "brief": "It reads the cart.", "paths": []}], "background": []})
}

/// Gives `replies` one after the other and keeps the prompts.
struct Script {
    llm: ScriptedLlm,
    prompts: Mutex<Vec<String>>,
}

impl LlmClient for Script {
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
        "scripted"
    }
}

/// What becomes of `DOC`, and the prompts. Every reply has to be asked for.
async fn split(
    replies: Vec<Result<ToolCall, LlmError>>,
    files: &[&str],
) -> (Result<Decomposition, DecomposerError>, Vec<String>) {
    let llm = Script {
        llm: ScriptedLlm::new(),
        prompts: Mutex::default(),
    };
    replies.into_iter().for_each(|reply| llm.llm.queue_tool(reply));
    let dir = TempDir::new().expect("tempdir");
    for file in files {
        let path = dir.path().join(file);
        std::fs::create_dir_all(path.parent().expect("a folder")).expect("the folder");
        std::fs::write(path, "").expect("the file");
    }
    let made = decompose(&plan(DOC), dir.path(), &llm, &DecomposerConfig::default()).await;
    assert!(llm.llm.is_empty(), "a reply was not asked for");
    (made, llm.prompts.into_inner().expect("the prompts"))
}

// ---------- Replies that nobody can read ----------

/// Two of them, and all three attempts are left for the faults of the others.
#[tokio::test]
async fn broken_json_twice_is_none_of_the_three_attempts() {
    let replies = vec![
        broken(),
        submitted(&without_a_brief()),
        broken(),
        submitted(&json!({"phases": []})),
        submitted(&only_the_brief()),
    ];
    let (made, prompts) = split(replies, &[]).await;
    assert_eq!(made.expect("the fifth call").works.len(), 3);
    // Before anything could be read, the whole reply is asked for again.
    assert!(prompts[1].contains("One entry in `phases` for each of these headings"));
    assert!(
        prompts[1].contains("its text cannot be read: expected `,` or `}`"),
        "{}",
        prompts[1]
    );
    // After that, only what is missing, and why the last answer brought nothing.
    let fault = format!("Phases with a blank `brief`: {TILL:?}.");
    for prompt in &prompts[2..] {
        assert!(prompt.contains(&fault), "{prompt}");
        assert!(!prompt.contains("One entry in `phases` for each"), "{prompt}");
    }
    let why = "Your last answer to this brought nothing:\n\n    tool_call input didn't deserialize";
    assert!(
        !prompts[2].contains("brought nothing") && prompts[3].contains(why),
        "{}",
        prompts[3]
    );
    assert!(
        !prompts[4].contains("brought nothing"),
        "it was read, and answered nothing"
    );
}

#[tokio::test]
async fn the_third_reply_that_cannot_be_read_ends_it_with_the_error_of_the_parser() {
    let (made, _) = split(vec![broken(), broken(), broken()], &[]).await;
    let error = made.expect_err("three are too many");
    assert!(matches!(error, DecomposerError::MalformedChildren(_)), "{error:?}");
    assert!(
        error.to_string().contains("expected `,` or `}` at line 1 column"),
        "{error}"
    );
    let replies = vec![broken(), submitted(&without_a_brief()), broken(), broken()];
    let (made, _) = split(replies, &[]).await;
    assert!(matches!(made, Err(DecomposerError::MalformedChildren(_))), "{made:?}");
}

#[tokio::test]
async fn a_reply_that_was_cut_off_is_one_that_cannot_be_read() {
    let replies = vec![
        cut_off(),
        submitted(&without_a_brief()),
        cut_off(),
        submitted(&only_the_brief()),
    ];
    let (made, prompts) = split(replies, &[]).await;
    made.expect("the fourth call");
    assert!(prompts[1].contains("cut off at the limit of 20000 output tokens"));
    assert!(prompts[3].contains("cut off at the limit of 20000 output tokens"));
    assert!(!prompts.iter().any(|prompt| prompt.contains("SECRET-TEXT")));
    let (made, _) = split(vec![cut_off(), cut_off(), cut_off()], &[]).await;
    assert!(
        made.expect_err("three are too many")
            .to_string()
            .contains("was cut off")
    );
}

/// The cost cap, a key that is wrong, a schema that the API does not take, a refusal.
#[tokio::test]
async fn an_error_that_no_prompt_can_change_ends_it_at_once() {
    for reason in [
        FatalReason::ConfigInvalid("the cost cap is reached".to_string()),
        FatalReason::BadRequest("the API does not take the strict schema".to_string()),
        FatalReason::Auth("no".to_string()),
        FatalReason::Refused {
            message: "the model refused to answer".to_string(),
            usage: Usage::default(),
        },
    ] {
        let says = format!("{reason:?}");
        let (made, _) = split(
            vec![submitted(&without_a_brief()), Err(LlmError::Fatal { reason })],
            &[],
        )
        .await;
        let error = made.expect_err("no third call");
        assert!(error.to_string().contains(&says), "{error}");
    }
}

// ---------- What a retry asks for, and what it takes ----------

#[tokio::test]
async fn a_retry_shows_only_what_is_left_and_what_the_reply_says_about_it() {
    let mut first = without_a_brief();
    first["phases"][0]["paths"][1]["path"] = json!("../lib.rs");
    first["background"] = json!([]);
    let answer = json!({
        "phases": [
            {"phase": TILL, "brief": "It reads the cart.", "paths": []},
            {"phase": CART, "brief": "", "paths": [{"path": "src/lib.rs", "use": "change"}]},
        ],
        "background": [{"items": items(&["Two shops"]), "reason": "it needs two repositories"}],
    });
    let (made, prompts) = split(vec![submitted(&first), submitted(&answer)], &[]).await;
    let made = made.expect("the second reply");
    let kept = format!(
        "This is what it says about them now:\n\n    \
         - {CART}: change `src/cart.rs`, `../lib.rs`; read `docs/shop.md`\n    \
         - {TILL}: change `src/till.rs`\n\nCall submit_phases with the answers"
    );
    assert!(prompts[1].contains(&kept), "{}", prompts[1]);
    assert!(!prompts[1].contains("It prints."), "no other phase is shown");
    let asked = format!("Numbered items for you to assign: {}\n", item("Two shops"));
    assert!(prompts[1].contains(&asked), "{}", prompts[1]);
    let briefs = format!("- `brief` is asked for from {TILL:?}, below");
    assert!(prompts[1].contains(&briefs), "{}", prompts[1]);
    let paths = format!("- `paths` are asked for from {CART:?}: only those");
    assert!(prompts[1].contains(&paths), "{}", prompts[1]);
    for (work, expected) in made.works.iter().zip(&accepted().await) {
        assert_eq!(work.brief, expected.brief);
        assert_eq!(work.files, expected.files);
        assert_eq!(work.plan_requirements, expected.plan_requirements);
    }
    assert!(made.background.iter().any(|b| b.reason == "it needs two repositories"));
}

#[tokio::test]
async fn a_missing_phase_and_a_double_one_come_from_the_retry_and_the_others_stay() {
    let mut without_one = reply();
    without_one["phases"].as_array_mut().expect("phases").remove(1);
    let mut twice = reply();
    let mut again = twice["phases"][1].clone();
    again["brief"] = json!("Another one.");
    twice["phases"].as_array_mut().expect("phases").push(again);
    let mut other = reply();
    other["phases"][0]["brief"] = json!("Nobody asked.");
    other["phases"][1]["brief"] = json!("The one that counts.");
    for first in [without_one, twice] {
        let made = run(&[first, other.clone()]).await.expect("the second reply");
        let brief = |at: usize| made.works[at].brief.as_deref().expect("a brief");
        assert!(brief(0).contains("Start from `src/lib.rs`."), "{}", brief(0));
        assert!(brief(1).contains("The one that counts.") && !brief(1).contains("Another one."));
        assert_eq!(made.works[1].files, ["src/till.rs"]);
        assert!(criteria(&made.works[1]).contains(&"`cargo test empty_cart` passes"));
        assert!(made.works[1].plan_requirements.contains(&item("never wrong")));
    }
}

/// The goal has two owners, and one of them has no part. The answer gives it to one alone.
#[tokio::test]
async fn an_answer_about_an_item_replaces_all_its_owners() {
    let mut first = reply();
    let owned = first["phases"][1]["plan_requirements"][0].as_object_mut();
    owned.expect("an object").remove("part");
    let goal = item("People can buy");
    let owned = json!([{"items": [goal.to_string()], "part": ""}]);
    let answer = json!({"phases": [{"phase": TILL, "brief": "", "paths": [], "plan_requirements": owned}]});
    let works = run(&[first, answer]).await.expect("the second reply").works;
    let owners: Vec<bool> = works
        .iter()
        .map(|work| work.plan_requirements.contains(&goal))
        .collect();
    assert_eq!(owners, [false, true, false]);
}

/// A retry can answer one question and forget the other. The answer counts.
#[tokio::test]
async fn a_retry_that_leaves_a_part_out_again_is_asked_for_that_part_only() {
    let mut first = without_a_brief();
    first["phases"][2]["brief"] = json!(" ");
    let last = json!({"phases": [{"phase": RECEIPT, "brief": "It prints.", "paths": []}]});
    let replies = vec![submitted(&first), submitted(&only_the_brief()), submitted(&last)];
    let (made, prompts) = split(replies, &[]).await;
    made.expect("the third reply");
    assert!(prompts[1].contains(&format!("Phases with a blank `brief`: {TILL:?}, {RECEIPT:?}.")));
    assert!(prompts[2].contains(&format!("Phases with a blank `brief`: {RECEIPT:?}.")));
}

/// A path at fault that the retry does not mention goes. Without it there is no permission.
#[tokio::test]
async fn a_path_that_cannot_stay_goes_when_the_retry_is_silent() {
    let mut first = reply();
    let paths = first["phases"][0]["paths"].as_array_mut().expect("paths");
    paths.push(json!({"path": "../outside.rs", "use": "change"}));
    let made = run(&[first, json!({"phases": []})]).await.expect("the second reply");
    assert_eq!(made.works[0].files, ["src/cart.rs", "src/lib.rs"]);
}

/// All that the first reply sorts is only read. The second one may say that one of these files
/// changes, because that is the question.
#[tokio::test]
async fn a_phase_without_a_change_can_get_one_of_its_files_back() {
    let mut first = reply();
    first["phases"][1]["paths"] = json!([{"path": "src/till.rs", "use": "read"}]);
    let made = run(&[first, reply()]).await.expect("the second reply");
    assert_eq!(made.works[1].files, ["src/till.rs"]);
    assert_eq!(made.works[1].sorted_paths.len(), 1);
}

/// The wide answer would allow more than the file that was asked about.
#[tokio::test]
async fn a_question_about_a_file_is_not_answered_with_a_folder() {
    let mut first = reply();
    first["phases"][0]["paths"].as_array_mut().expect("paths").remove(0);
    let mut wide = json!({"phases": [{"phase": CART, "brief": "", "paths": [{"path": "src/", "use": "change"}]}]});
    let made = run(&[first.clone(), wide.clone()]).await.expect("the second reply");
    assert_eq!(made.works[0].files, ["src/lib.rs"]);
    assert_eq!(made.works[0].unsorted_paths, ["src/cart.rs"]);
    wide["phases"][0]["paths"] = json!([{"path": "./src/cart.rs", "use": "change"}]);
    let made = run(&[first, wide]).await.expect("the second reply");
    assert_eq!(made.works[0].files, ["src/lib.rs", "src/cart.rs"]);
}

// ---------- A short name ----------

const TWO_SHOPS: [&str; 2] = ["new/docs/shop.md", "old/docs/shop.md"];

/// The first file of `reply()` is one that the text of the phase names, and the last one can
/// be two files. `text` is what the task says about them.
async fn with_a_short_name(text: &str, paths: Value) -> Result<Decomposition, String> {
    let doc = DOC.replace("see `docs/shop.md`", text);
    run_on(&doc, &TWO_SHOPS, move |reply| {
        let known = reply["phases"][0]["paths"].as_array_mut().expect("paths");
        known.pop();
        known.extend(paths.as_array().expect("paths").iter().cloned());
    })
    .await
}

#[tokio::test]
async fn a_short_name_is_the_file_that_the_text_of_the_phase_names_in_full() {
    let short = json!([{"path": "docs/shop.md", "use": "change"}]);
    let made = with_a_short_name("see `new/docs/shop.md`, then `docs/shop.md` again", short.clone()).await;
    let made = made.expect("accepted at once");
    assert_eq!(made.works[0].files, ["src/cart.rs", "src/lib.rs", "new/docs/shop.md"]);

    for text in ["see `docs/shop.md`", "see `new/docs/shop.md` and `old/docs/shop.md`"] {
        let error = with_a_short_name(text, short.clone())
            .await
            .expect_err("nobody can say");
        assert!(
            error.contains("\"docs/shop.md\" can be `new/docs/shop.md` or `old/docs/shop.md`"),
            "{error}"
        );
    }
}

/// As in the last reply of a split that was refused: the file in full, and its short name with
/// another use.
#[tokio::test]
async fn the_file_in_full_counts_more_than_its_short_name() {
    let full = json!({"path": "new/docs/shop.md", "use": "change"});
    let short = json!({"path": "docs/shop.md", "use": "read"});
    for paths in [json!([full, short]), json!([short, full])] {
        let made = with_a_short_name("see `new/docs/shop.md`", paths)
            .await
            .expect("accepted at once");
        assert!(made.works[0].files.contains(&"new/docs/shop.md".to_string()));
        assert_eq!(made.works[0].sorted_paths.len(), 3);
    }
}

// ---------- The non-goals ----------

/// Every phase has them, whoever owns them, and an owner has its part all the same.
#[tokio::test]
async fn every_brief_ends_with_all_non_goals() {
    let doc = DOC.replace(
        "- No accounts",
        "- No accounts\n- Never touch these files:\n  - src/auth.rs",
    );
    let works = run_on(&doc, &[], |reply| {
        // The lead-in is no item, and the file under it is one.
        renumber_behind(reply, item("No accounts"));
        let owned = reply["phases"][0]["plan_requirements"].as_array_mut();
        let new = item("No accounts") + 1;
        owned.expect("a list").push(json!({"items": [new.to_string()]}));
    });
    let works = works.await.expect("accepted").works;
    let end = "\n\n### Non-goals of the whole plan\n\n\
               They hold in every phase, also where no task names them. They are limits and no tasks: nothing has to be \
               built for them, and a change that breaks one is a defect.\n\n\
               Non-Goals\n- No accounts\n- Never touch these files:\n  - src/auth.rs";
    let owned = format!("[{}] No accounts", item("No accounts"));
    for (work, owns_one) in works.iter().zip([true, false, true]) {
        let brief = work.brief.as_deref().expect("a brief");
        assert!(brief.ends_with(end), "{brief}");
        assert_eq!(brief.contains(&owned), owns_one, "{brief}");
        // What has a status and is asked about is what the Work owns.
        assert_eq!(work.rules.iter().any(|rule| rule.text == "No accounts"), owns_one);
    }
    assert!(works[1].brief.as_deref().expect("a brief").contains("## From the Plan"));
}

#[tokio::test]
async fn a_doc_without_non_goals_and_a_non_goal_of_one_phase_add_nothing() {
    let none = DOC.replace("## Non-Goals", "## Goals and Non-Goals");
    let of_a_phase = none.replace("- Print it", "- Print it\n\n**Non-goals:**\n\n- No colours");
    for (doc, more) in [(none, 0), (of_a_phase, 1)] {
        let works = run_on(&doc, &[], |reply| {
            (0..more).for_each(|_| renumber_behind(reply, item("Print it")))
        });
        for work in works.await.expect("accepted").works {
            assert!(!work.brief.expect("a brief").contains("Non-goals of the whole plan"));
        }
    }
}
