#![allow(clippy::unwrap_used)]

use std::collections::VecDeque;
use std::path::Path;
use std::sync::Mutex;
use std::sync::atomic::Ordering;

use context::{BreaksRequest, ContextBuilder, InlineContextBuilder};
use llm::{Message, ToolCall, Usage};

use super::super::added::NewTests;
use super::super::tests::{GREEN, LIMITS, NO_BUILD, Repo, check, runner};
use super::super::{Earlier, Limits};
use super::*;

const CODE: &str = "\
pub fn a() -> u8 { 1 }
pub fn b() -> u8 { 2 }
pub fn c() -> u8 { 3 }
";
const FAILED_A: &str = "test tests::a_holds ... FAILED\n";

/// Breaking `a` fails its test, breaking `b` fails nothing, and breaking `c`
/// does not compile.
fn checks(checkout: &Path) -> Vec<CheckOutcome> {
    let code = std::fs::read_to_string(checkout.join("src/abc.rs")).unwrap();
    let outcome = if !code.contains("{ 1 }") {
        check(101, FAILED_A)
    } else if !code.contains("{ 3 }") {
        check(101, NO_BUILD)
    } else {
        check(0, GREEN)
    };
    vec![outcome]
}

/// Plays its replies, and keeps the user message of every call.
#[derive(Default)]
struct Model {
    replies: Mutex<VecDeque<Result<Value, LlmError>>>,
    asked: Mutex<Vec<String>>,
}

impl Model {
    fn new(replies: impl IntoIterator<Item = Result<Value, LlmError>>) -> Self {
        Self {
            replies: Mutex::new(replies.into_iter().collect()),
            asked: Mutex::default(),
        }
    }

    fn asked(&self) -> Vec<String> {
        self.asked.lock().unwrap().clone()
    }
}

impl LlmClient for Model {
    async fn complete_with_tool(
        &self,
        system: &str,
        user: &str,
        tool: ToolSchema,
        model: Option<&str>,
    ) -> Result<(ToolCall, Usage), LlmError> {
        assert!(system.contains("name one break"), "{system}");
        assert_eq!(model, Some("the-reviewer"));
        self.asked.lock().unwrap().push(user.to_string());
        let input = self.replies.lock().unwrap().pop_front().expect("the script is over")?;
        let call = ToolCall {
            tool_name: tool.name,
            input,
        };
        Ok((call, Usage::default()))
    }

    async fn complete_free(&self, _: &str, _: &[Message], _: Option<&str>) -> Result<(String, Usage), LlmError> {
        unreachable!("the reply has to come through the tool")
    }
}

/// What the reviewer writes to break the function of `test`.
fn entry(test: &str) -> Value {
    let function = test.rsplit("::").next().unwrap().trim_start().chars().next().unwrap();
    let number = u32::from(function) - u32::from('a') + 1;
    json!({
        "test": test,
        "behaviour": format!("{function} is {number}"),
        "file": "src/abc.rs",
        "old": format!("{{ {number} }}"),
        "new": "{ 9 }",
    })
}

fn list(entries: impl IntoIterator<Item = Value>) -> Result<Value, LlmError> {
    let entries: Vec<Value> = entries.into_iter().collect();
    Ok(json!({ "breaks": entries }))
}

fn new_tests(names: &[&str]) -> NewTests {
    let tests = names.iter().map(|name| NewTest {
        file: "src/abc.rs".to_string(),
        name: format!("tests::{name}"),
    });
    NewTests {
        tests: tests.collect(),
        unlisted: Vec::new(),
    }
}

fn config(max_requeries: u32) -> ReviewerConfig {
    ReviewerConfig {
        max_requeries,
        model: "the-reviewer".to_string(),
        ..ReviewerConfig::default()
    }
}

struct Asked {
    results: Result<Vec<BreakResult>, AskError>,
    /// The user messages.
    asked: Vec<String>,
    /// How often the checks ran.
    runs: usize,
}

impl Asked {
    /// The bare name, the outcome and the reason of each result.
    fn outcomes(&self) -> Vec<(&str, BreakOutcome, Option<&str>)> {
        let results = self.results.as_ref().unwrap().iter();
        results
            .map(|r| (naming::bare_name(&r.test), r.outcome, r.reason.as_deref()))
            .collect()
    }
}

async fn ask_with(model: Model, tests: &NewTests, config: &ReviewerConfig, limits: Limits) -> Asked {
    let mut repo = Repo::new();
    repo.write("src/abc.rs", CODE);
    repo.commit();
    let labels: Vec<String> = tests.tests.iter().map(NewTest::label).collect();
    let request = BreaksRequest {
        review: "## Work\nthe review",
        tests: &labels,
        unlisted: &tests.unlisted,
        ..BreaksRequest::default()
    };
    let request = InlineContextBuilder::new().build_for_breaks(&request).unwrap();
    let runner = runner(checks);
    let mut breaks = repo.begin(&runner, limits).await.unwrap();
    let mut asker = Asker::new(&model, config, request);
    let earlier = Earlier::default();
    let mut round = Round::start(tests, &earlier, &mut breaks).await.unwrap();
    let results = break_tests(&mut asker, &mut breaks, &mut round).await;
    let results = results.map(|()| round.finish().into_iter().map(|(result, _)| result).collect());
    assert_eq!(
        std::fs::read_to_string(repo.path().join("src/abc.rs")).unwrap(),
        CODE,
        "the code is whole again"
    );
    Asked {
        results,
        asked: model.asked(),
        runs: runner.runs.load(Ordering::SeqCst),
    }
}

async fn ask(tests: &NewTests, replies: impl IntoIterator<Item = Result<Value, LlmError>>) -> Asked {
    ask_with(Model::new(replies), tests, &config(3), LIMITS).await
}

const CAUGHT: BreakOutcome = BreakOutcome::Caught;
const WEAK: BreakOutcome = BreakOutcome::Weak;
const UNCLEAR: BreakOutcome = BreakOutcome::Unclear;
const NOT_NAMED: Option<&str> = Some("a check failed, but its output does not show the named test as failed");
const NO_BREAK: Option<&str> = Some("the reviewer named no break");
const NO_EDIT: Option<&str> = Some("the reviewer named no edit, and says why in `behaviour`");

#[tokio::test]
async fn every_test_with_an_answer_is_settled_in_one_call() {
    let tests = new_tests(&["a_holds", "b_holds"]);
    let reply = [entry("src/abc.rs: tests::b_holds"), entry("a_holds")];
    let asked = ask(&tests, [list(reply)]).await;
    assert_eq!(asked.asked.len(), 1);
    assert!(asked.asked[0].starts_with("## Work\nthe review\n"));
    assert!(asked.asked[0].contains("src/abc.rs: tests::a_holds\nsrc/abc.rs: tests::b_holds\n"));

    let result = |name: &str, behaviour: &str, old: &str| BreakResult {
        test: format!("tests::{name}"),
        test_file: Some("src/abc.rs".to_string()),
        behaviour: behaviour.to_string(),
        file: "src/abc.rs".to_string(),
        old: old.to_string(),
        new: "{ 9 }".to_string(),
        outcome: CAUGHT,
        reason: None,
        withdrawn: None,
        checks: vec![BreakCheck {
            command: "cargo test".to_string(),
            exit_code: Some(101),
        }],
        output_tail: FAILED_A.to_string(),
    };
    let mut b = result("b_holds", "b is 2", "{ 2 }");
    b.outcome = WEAK;
    b.checks[0].exit_code = Some(0);
    b.output_tail = GREEN.to_string();
    assert_eq!(asked.results.unwrap(), [result("a_holds", "a is 1", "{ 1 }"), b]);
}

#[tokio::test]
async fn a_test_without_a_break_is_asked_for_again() {
    let tests = new_tests(&["a_holds", "b_holds"]);
    let asked = ask(&tests, [list([entry("a_holds")]), list([entry("b_holds")])]).await;
    assert_eq!(asked.outcomes(), [("a_holds", CAUGHT, None), ("b_holds", WEAK, None)]);
    let again = asked.asked[1].strip_prefix(&asked.asked[0]).unwrap();
    assert!(again.contains("src/abc.rs: tests::b_holds"), "{again}");
    assert!(!again.contains("a_holds"), "{again}");
}

#[tokio::test]
async fn a_test_that_stays_without_a_break_is_unclear() {
    let tests = new_tests(&["a_holds", "b_holds"]);
    let asked = ask(&tests, [list([entry("a_holds")]), list([])]).await;
    assert_eq!(asked.asked.len(), 2);
    assert_eq!(
        asked.outcomes(),
        [("a_holds", CAUGHT, None), ("b_holds", UNCLEAR, NO_BREAK)]
    );
}

#[tokio::test]
async fn an_unclear_break_goes_back_with_the_output() {
    let tests = new_tests(&["a_holds", "c_holds"]);
    let mut better = entry("a_holds");
    better["test"] = json!("c_holds");
    // `better` breaks `a`, so the output still does not name `c_holds`.
    let asked = ask(&tests, [list([entry("a_holds"), entry("c_holds")]), list([better])]).await;
    let again = &asked.asked[1];
    assert!(again.contains("does not show the named test as failed"), "{again}");
    assert!(
        again.contains("old:\n```\n{ 3 }\n```\nnew:\n```\n{ 9 }\n```\n"),
        "{again}"
    );
    assert!(again.contains(&format!("output:\n```\n{NO_BUILD}```\n")), "{again}");
    assert_eq!(asked.runs, 3);
    assert_eq!(
        asked.outcomes(),
        [("a_holds", CAUGHT, None), ("c_holds", UNCLEAR, NOT_NAMED)]
    );
    let results = asked.results.unwrap();
    assert_eq!(results[1].old, "{ 1 }", "the newer break is recorded");
}

#[tokio::test]
async fn a_first_weak_is_final() {
    let tests = new_tests(&["b_holds", "c_holds"]);
    let mut easier = entry("a_holds");
    easier["test"] = json!("b_holds");
    // Neither a second entry of the first reply nor the second reply counts.
    let first = list([entry("b_holds"), easier.clone(), entry("c_holds")]);
    let asked = ask(&tests, [first, list([easier])]).await;
    assert_eq!(asked.runs, 2);
    assert_eq!(
        asked.outcomes(),
        [("b_holds", WEAK, None), ("c_holds", UNCLEAR, NOT_NAMED)]
    );
}

#[tokio::test]
async fn an_entry_without_an_edit_is_asked_for_again() {
    let tests = new_tests(&["a_holds", "b_holds"]);
    let no_edit = |test: &str| json!({ "test": test, "behaviour": "no edit can", "file": "", "old": "", "new": "" });
    let first = list([no_edit("a_holds"), no_edit("b_holds")]);
    let asked = ask(&tests, [first, list([entry("a_holds"), no_edit("b_holds")])]).await;
    assert!(asked.asked[1].contains("You named no edit for it, and said:\n```\nno edit can\n```"));
    assert_eq!(
        asked.outcomes(),
        [("a_holds", CAUGHT, None), ("b_holds", UNCLEAR, NO_EDIT)]
    );
    assert_eq!(asked.results.unwrap()[1].behaviour, "no edit can");
}

/// As one of the measured replies was: the array as a string, with a comma too
/// many.
#[tokio::test]
async fn a_reply_that_is_not_valid_json_is_asked_for_again() {
    let tests = new_tests(&["a_holds"]);
    let broken = json!({ "breaks": format!("[{},]", entry("a_holds")) });
    let asked = ask(&tests, [Ok(broken), list([entry("a_holds")])]).await;
    let again = asked.asked[1].strip_prefix(&asked.asked[0]).unwrap();
    assert!(again.contains("not valid JSON"), "{again}");
    assert_eq!(asked.outcomes(), [("a_holds", CAUGHT, None)]);
}

#[tokio::test]
async fn a_list_that_is_a_string_of_valid_json_is_read() {
    let text = Value::Array(vec![entry("a_holds")]).to_string();
    let asked = ask(&new_tests(&["a_holds"]), [Ok(json!({ "breaks": text }))]).await;
    assert_eq!(asked.outcomes(), [("a_holds", CAUGHT, None)]);
}

fn unusable() -> [Result<Value, LlmError>; 4] {
    [
        Ok(json!({ "tests": [] })),
        Ok(json!({ "breaks": [{ "test": "a_holds" }] })),
        Err(LlmError::Truncated {
            text: String::new(),
            limit: 20_000,
            usage: Usage::default(),
        }),
        Err(LlmError::Fatal {
            reason: FatalReason::SchemaValidation {
                message: "no tool-use content block".to_string(),
                usage: Usage::default(),
            },
        }),
    ]
}

#[tokio::test]
async fn each_kind_of_unusable_reply_uses_up_a_requery() {
    let asked = ask(&new_tests(&["a_holds"]), unusable()).await;
    for (message, problem) in asked.asked[1..].iter().zip([
        "it has no `breaks`",
        "missing field `behaviour`",
        "cut off at the limit of 20000",
    ]) {
        assert!(message.contains(problem), "{message}");
        assert_eq!(message.matches("## Submit again").count(), 1);
    }
    let error = asked.results.unwrap_err();
    assert!(
        matches!(&error, AskError::Unreadable { calls: 4, problem } if problem.contains("no tool-use content block")),
        "{error}"
    );
    assert_eq!(asked.runs, 0);
}

#[tokio::test]
async fn an_error_of_the_api_is_not_asked_again() {
    let refused = Err(LlmError::Fatal {
        reason: FatalReason::Auth("no key".to_string()),
    });
    let asked = ask(&new_tests(&["a_holds"]), [refused]).await;
    assert!(matches!(asked.results, Err(AskError::Llm(_))));
}

#[tokio::test]
async fn an_unusable_second_list_leaves_the_break_unclear() {
    let [no_list, ..] = unusable();
    let model = Model::new([list([entry("a_holds"), entry("c_holds")]), no_list]);
    let tests = new_tests(&["a_holds", "c_holds"]);
    let asked = ask_with(model, &tests, &config(0), LIMITS).await;
    assert_eq!(asked.asked.len(), 2);
    assert_eq!(
        asked.outcomes(),
        [("a_holds", CAUGHT, None), ("c_holds", UNCLEAR, NOT_NAMED)]
    );
}

#[tokio::test]
async fn a_break_past_the_limit_is_not_asked_for_again() {
    let limits = Limits { max: 1, ..LIMITS };
    let model = Model::new([list([entry("a_holds"), entry("b_holds")])]);
    let asked = ask_with(model, &new_tests(&["a_holds", "b_holds"]), &config(3), limits).await;
    let over = Some("the limit on breaks of one review was reached");
    assert_eq!(
        asked.outcomes(),
        [("a_holds", CAUGHT, None), ("b_holds", UNCLEAR, over)]
    );
}

#[tokio::test]
async fn a_test_that_is_not_new_counts_only_when_the_list_has_a_gap() {
    let mut tests = new_tests(&["a_holds"]);
    let reply = || [list([entry("a_holds"), entry("b_other")])];
    let asked = ask(&tests, reply()).await;
    assert_eq!(asked.outcomes(), [("a_holds", CAUGHT, None)]);

    tests.unlisted.push("tests/abc.sh".to_string());
    let asked = ask(&tests, reply()).await;
    assert!(asked.asked[0].contains("tests/abc.sh"));
    assert_eq!(asked.outcomes(), [("a_holds", CAUGHT, None), ("b_other", WEAK, None)]);
    assert_eq!(asked.results.unwrap()[1].test_file, None);
}

#[test]
fn a_test_is_found_by_every_name_that_fits_only_one() {
    let test = |file: &str, name: &str| NewTest {
        file: file.to_string(),
        name: name.to_string(),
    };
    let tests = [
        test("src/walk.rs", "tests::skips"),
        test("src/walk.rs", "more::skips"),
        test("src/read.rs", "tests::reads"),
        test("src/walk/deep.rs", "tests::reads"),
        test("tests/test_x.py", "TestX::test_y"),
        test("web/a.test.ts", "walk > skips v1.2 files"),
    ];
    let entries: Vec<Entry<'_>> = tests.iter().map(Entry::listed).collect();
    for (asked, expected) in [
        ("src/walk.rs: tests::skips", Match::One(0)),
        (" walk::more::skips ", Match::One(1)),
        ("skips", Match::Several),
        ("src/walk/deep.rs: tests::reads", Match::One(3)),
        ("tests::reads", Match::Several),
        ("test_y", Match::One(4)),
        ("tests.test_x.TestX.test_y", Match::One(4)),
        ("skips v1.2 files", Match::One(5)),
        ("walk > skips v1.2 files", Match::One(5)),
        ("tests::skips_more", Match::None),
        ("", Match::None),
    ] {
        let names: Vec<Name<'_>> = entries.iter().map(|entry| entry.name(true)).collect();
        assert_eq!(find(&names, asked), expected, "{asked}");
    }
}
