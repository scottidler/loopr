use std::path::Path;

use serde_json::json;
use tempfile::TempDir;

use domain::Plan;
use llm::{FatalReason, LlmError, ScriptedLlm, ToolCall};

use crate::config::DecomposerConfig;
use crate::error::DecomposerError;

fn tool_call(input: serde_json::Value) -> ToolCall {
    ToolCall {
        tool_name: "submit_decomposition".to_string(),
        input,
    }
}

fn ok(call: ToolCall) -> Result<ToolCall, LlmError> {
    Ok(call)
}

fn schema_validation_err(msg: &str) -> Result<ToolCall, LlmError> {
    Err(LlmError::Fatal {
        reason: FatalReason::SchemaValidation {
            message: msg.to_string(),
            usage: llm::Usage::default(),
        },
    })
}

fn retryable_err(msg: &str) -> Result<ToolCall, LlmError> {
    Err(LlmError::Retryable {
        reason: llm::RetryableReason::Network {
            detail: msg.to_string(),
        },
    })
}

/// The same reply to every attempt.
fn every_time(call: &ToolCall) -> Vec<Result<ToolCall, LlmError>> {
    (0..super::MAX_DECOMPOSE_ATTEMPTS).map(|_| ok(call.clone())).collect()
}

fn fresh_plan(goal: &str) -> Plan {
    Plan::new(goal.to_string())
}

async fn run_decompose(
    responses: Vec<Result<ToolCall, LlmError>>,
    target: &Path,
) -> Result<Vec<domain::Work>, DecomposerError> {
    let plan = fresh_plan("decompose me");
    let llm = ScriptedLlm::new();
    for r in responses {
        llm.queue_tool(r);
    }
    let decomposition = super::decompose(&plan, target, &llm, &DecomposerConfig::default()).await?;
    Ok(decomposition.works)
}

#[tokio::test]
async fn happy_path_single_child_no_deps() {
    let dir = TempDir::new().expect("tempdir");
    let response = tool_call(json!({
        "children": [
            {
                "title": "Add --version flag",
                "content": "Implement --version via clap.",
                "dependencies": [],
                "acceptance_criteria": ["assert --version prints the version"],
                "files": ["src/cli.rs"]
            }
        ]
    }));
    let works = run_decompose(every_time(&response), dir.path()).await.expect("ok");
    assert_eq!(works.len(), 1);
    assert_eq!(works[0].title, "Add --version flag");
    assert_eq!(works[0].acceptance_criteria.len(), 1);
    assert!(works[0].dependencies.is_empty());
}

#[tokio::test]
async fn happy_path_two_children_with_one_dep() {
    let dir = TempDir::new().expect("tempdir");
    let response = tool_call(json!({
        "children": [
            {
                "title": "Build CLI",
                "content": "scaffold CLI",
                "dependencies": [],
                "acceptance_criteria": ["assert scaffold exists"],
                "files": ["src/main.rs"]
            },
            {
                "title": "Add Tests",
                "content": "CLI tests",
                "dependencies": ["Build CLI"],
                "acceptance_criteria": ["assert tests pass"],
                "files": ["tests/cli.rs"]
            }
        ]
    }));
    let works = run_decompose(every_time(&response), dir.path()).await.expect("ok");
    assert_eq!(works.len(), 2);
    let titles: Vec<&str> = works.iter().map(|w| w.title.as_str()).collect();
    assert!(titles.contains(&"Build CLI"));
    assert!(titles.contains(&"Add Tests"));

    // Find the Test Work and assert its dep points at the Build Work.
    let tests_work = works.iter().find(|w| w.title == "Add Tests").expect("tests work");
    let cli_work = works.iter().find(|w| w.title == "Build CLI").expect("cli work");
    assert_eq!(tests_work.dependencies.len(), 1);
    assert_eq!(tests_work.dependencies[0], cli_work.id);
    assert!(cli_work.dependencies.is_empty());
}

#[tokio::test]
async fn retry_fires_on_first_llm_error_and_second_succeeds() {
    let dir = TempDir::new().expect("tempdir");
    let response = tool_call(json!({
        "children": [
            {
                "title": "A",
                "content": "aaa",
                "acceptance_criteria": ["assert a works"],
                "files": ["src/a.rs"]
            }
        ]
    }));
    let works = run_decompose(vec![schema_validation_err("no tool_use"), ok(response)], dir.path())
        .await
        .expect("ok after retry");
    assert_eq!(works.len(), 1);
    assert_eq!(works[0].title, "A");
}

#[tokio::test]
async fn validation_error_retries_then_succeeds() {
    // Bullet 12: a post-parse validation failure (zero children) now
    // re-prompts with the error and the retry's valid response succeeds,
    // instead of bailing on the first validation error.
    let dir = TempDir::new().expect("tempdir");
    let bad = tool_call(json!({ "children": [] }));
    let good = tool_call(json!({
        "children": [{ "title": "A", "content": "a", "acceptance_criteria": ["assert a"], "files": ["src/a.rs"] }]
    }));
    let works = run_decompose(vec![ok(bad), ok(good)], dir.path())
        .await
        .expect("ok after validation retry");
    assert_eq!(works.len(), 1);
    assert_eq!(works[0].title, "A");
}

#[tokio::test]
async fn too_many_children_errors_after_retry() {
    // Bullet 14: a decomposition exceeding max_children is a validation
    // error (after the retries). Use a config with max_children = 1.
    let dir = TempDir::new().expect("tempdir");
    let response = tool_call(json!({
        "children": [
            { "title": "A", "content": "a", "acceptance_criteria": ["assert a"] },
            { "title": "B", "content": "b", "acceptance_criteria": ["assert b"] }
        ]
    }));
    let plan = fresh_plan("too many");
    let llm = ScriptedLlm::new();
    for reply in every_time(&response) {
        llm.queue_tool(reply);
    }
    let config = DecomposerConfig {
        max_children: 1,
        ..Default::default()
    };
    let err = super::decompose(&plan, dir.path(), &llm, &config)
        .await
        .expect_err("over max-children");
    match err {
        DecomposerError::TooManyChildren { count, max } => {
            assert_eq!(count, 2);
            assert_eq!(max, 1);
        }
        other => panic!("expected TooManyChildren, got {other:?}"),
    }
}

#[tokio::test]
async fn retry_failure_propagates_final_error() {
    let dir = TempDir::new().expect("tempdir");
    let errors = ["first", "second", "third"].map(retryable_err);
    let err = run_decompose(errors.into(), dir.path())
        .await
        .expect_err("should fail after the retries");
    match err {
        DecomposerError::LlmFailed(boxed) => match *boxed {
            LlmError::Retryable {
                reason: llm::RetryableReason::Network { detail },
            } => {
                assert_eq!(detail, "third", "the last error propagates");
            }
            other => panic!("expected Retryable::Network, got {other:?}"),
        },
        other => panic!("expected LlmFailed(Retryable), got {other:?}"),
    }
}

#[tokio::test]
async fn zero_children_errors_zero_children() {
    let dir = TempDir::new().expect("tempdir");
    let response = tool_call(json!({"children": []}));
    let err = run_decompose(every_time(&response), dir.path())
        .await
        .expect_err("zero children");
    assert!(matches!(err, DecomposerError::ZeroChildren(_)));
}

#[tokio::test]
async fn malformed_tool_input_errors_malformed_children() {
    let dir = TempDir::new().expect("tempdir");
    // Valid JSON object but missing `children` field.
    let response = tool_call(json!({"not_children": []}));
    let err = run_decompose(every_time(&response), dir.path())
        .await
        .expect_err("malformed");
    assert!(matches!(err, DecomposerError::MalformedChildren(_)), "got: {err:?}");
}

#[tokio::test]
async fn cycle_detected_between_two_children() {
    let dir = TempDir::new().expect("tempdir");
    let response = tool_call(json!({
        "children": [
            {
                "title": "A",
                "content": "a",
                "dependencies": ["B"],
                "acceptance_criteria": ["assert a"],
                "files": ["src/a.rs"]
            },
            {
                "title": "B",
                "content": "b",
                "dependencies": ["A"],
                "acceptance_criteria": ["assert b"],
                "files": ["src/b.rs"]
            }
        ]
    }));
    let err = run_decompose(every_time(&response), dir.path())
        .await
        .expect_err("cycle");
    assert!(matches!(err, DecomposerError::CycleDetected(_)), "got: {err:?}");
}

#[tokio::test]
async fn self_loop_is_cycle() {
    let dir = TempDir::new().expect("tempdir");
    let response = tool_call(json!({
        "children": [
            {
                "title": "A",
                "content": "a",
                "dependencies": ["A"],
                "acceptance_criteria": ["assert a"],
                "files": ["src/a.rs"]
            }
        ]
    }));
    let err = run_decompose(every_time(&response), dir.path())
        .await
        .expect_err("self-loop");
    assert!(matches!(err, DecomposerError::CycleDetected(_)), "got: {err:?}");
}

#[tokio::test]
async fn duplicate_titles_after_normalization_errors() {
    let dir = TempDir::new().expect("tempdir");
    let response = tool_call(json!({
        "children": [
            {
                "title": "Build CLI",
                "content": "a",
                "acceptance_criteria": ["assert a"]
            },
            {
                "title": "build cli",
                "content": "b",
                "acceptance_criteria": ["assert b"]
            }
        ]
    }));
    let err = run_decompose(every_time(&response), dir.path())
        .await
        .expect_err("dupes");
    match err {
        DecomposerError::DuplicateTitles(titles) => {
            assert_eq!(titles, vec!["build cli".to_string()]);
        }
        other => panic!("expected DuplicateTitles, got {other:?}"),
    }
}

#[tokio::test]
async fn unresolved_dep_errors() {
    let dir = TempDir::new().expect("tempdir");
    let response = tool_call(json!({
        "children": [
            {
                "title": "A",
                "content": "a",
                "dependencies": ["NotThere"],
                "acceptance_criteria": ["assert a"],
                "files": ["src/a.rs"]
            }
        ]
    }));
    let err = run_decompose(every_time(&response), dir.path())
        .await
        .expect_err("unresolved");
    assert!(matches!(err, DecomposerError::UnresolvedDeps(_)), "got: {err:?}");
}

#[tokio::test]
async fn absolute_files_path_errors_invalid_files() {
    // Finding 10: an absolute scope path is rejected (after the retries).
    let dir = TempDir::new().expect("tempdir");
    let response = tool_call(json!({
        "children": [
            {
                "title": "A",
                "content": "a",
                "acceptance_criteria": ["assert a"],
                "files": ["/etc/passwd"]
            }
        ]
    }));
    let err = run_decompose(every_time(&response), dir.path())
        .await
        .expect_err("invalid files");
    match err {
        DecomposerError::InvalidFiles { path, .. } => assert_eq!(path, "/etc/passwd"),
        other => panic!("expected InvalidFiles, got {other:?}"),
    }
}

#[cfg(unix)]
#[tokio::test]
async fn files_path_through_a_symbolic_link_errors_invalid_files() {
    let dir = TempDir::new().expect("tempdir");
    std::os::unix::fs::symlink("/tmp", dir.path().join("linked")).expect("link");
    let response = tool_call(json!({
        "children": [{"title": "A", "content": "a", "acceptance_criteria": ["assert a"], "files": ["linked/a.rs"]}]
    }));
    let err = run_decompose(every_time(&response), dir.path()).await;
    let err = err.expect_err("invalid files");
    assert!(err.to_string().contains("symbolic link"), "{err}");
}

#[tokio::test]
async fn parent_traversal_files_path_errors_invalid_files() {
    let dir = TempDir::new().expect("tempdir");
    let response = tool_call(json!({
        "children": [
            {
                "title": "A",
                "content": "a",
                "acceptance_criteria": ["assert a"],
                "files": ["../../etc/shadow"]
            }
        ]
    }));
    let err = run_decompose(every_time(&response), dir.path())
        .await
        .expect_err("invalid files");
    assert!(matches!(err, DecomposerError::InvalidFiles { .. }), "got: {err:?}");
}

#[tokio::test]
async fn relative_files_path_is_accepted() {
    let dir = TempDir::new().expect("tempdir");
    let response = tool_call(json!({
        "children": [
            {
                "title": "A",
                "content": "a",
                "acceptance_criteria": ["assert a"],
                "files": ["src/main.rs", "src/cli.rs"]
            }
        ]
    }));
    let works = run_decompose(every_time(&response), dir.path()).await.expect("ok");
    assert_eq!(
        works[0].files,
        vec!["src/main.rs".to_string(), "src/cli.rs".to_string()]
    );
}

#[tokio::test]
async fn omitted_files_errors_empty_files_after_retry() {
    // Phase 14: `files` is required. A child that omits it (serde defaults
    // to `[]`) is rejected at validation and the retry path re-prompts;
    // when the retry also omits `files`, the final error is EmptyFiles.
    // Break-to-prove: dropping the empty-files check in decompose.rs makes
    // this decompose succeed and fail the test.
    let dir = TempDir::new().expect("tempdir");
    let response = tool_call(json!({
        "children": [
            {
                "title": "A",
                "content": "a",
                "acceptance_criteria": ["assert a"]
            }
        ]
    }));
    let err = run_decompose(every_time(&response), dir.path())
        .await
        .expect_err("empty files");
    match err {
        DecomposerError::EmptyFiles(title) => assert_eq!(title, "A"),
        other => panic!("expected EmptyFiles, got {other:?}"),
    }
}

#[tokio::test]
async fn explicitly_empty_files_array_errors_empty_files() {
    // An explicit empty (or whitespace-only) `files` array is rejected the
    // same as an omitted one.
    let dir = TempDir::new().expect("tempdir");
    let response = tool_call(json!({
        "children": [
            {
                "title": "Blank",
                "content": "b",
                "acceptance_criteria": ["assert b"],
                "files": ["   "]
            }
        ]
    }));
    let err = run_decompose(every_time(&response), dir.path())
        .await
        .expect_err("empty files");
    match err {
        DecomposerError::EmptyFiles(title) => assert_eq!(title, "Blank"),
        other => panic!("expected EmptyFiles, got {other:?}"),
    }
}

fn child_with_content(content: &str) -> ToolCall {
    tool_call(json!({
        "children": [{
            "title": "Blank",
            "content": content,
            "acceptance_criteria": ["assert b"],
            "files": ["src/b.rs"]
        }]
    }))
}

#[tokio::test]
async fn blank_content_every_time_errors_empty_brief() {
    let dir = TempDir::new().expect("tempdir");
    let plan = fresh_plan("blank brief");
    let llm = ScriptedLlm::new();
    llm.queue_tool(ok(child_with_content(" \n\t ")));
    llm.queue_tool(ok(child_with_content("")));
    llm.queue_tool(ok(child_with_content("\n")));
    let err = super::decompose(&plan, dir.path(), &llm, &DecomposerConfig::default())
        .await
        .expect_err("blank content");
    match err {
        DecomposerError::EmptyBrief(title) => assert_eq!(title, "Blank"),
        other => panic!("expected EmptyBrief, got {other:?}"),
    }
}

#[tokio::test]
async fn blank_content_then_filled_succeeds_and_keeps_content_unchanged() {
    let dir = TempDir::new().expect("tempdir");
    let content = "  ## File\n\n```python\nimport database\n```\n\n";
    let works = run_decompose(
        vec![ok(child_with_content("")), ok(child_with_content(content))],
        dir.path(),
    )
    .await
    .expect("ok after retry");
    assert_eq!(works[0].brief.as_deref(), Some(content));
}

#[tokio::test]
async fn empty_title_errors_empty_title_with_index() {
    let dir = TempDir::new().expect("tempdir");
    let response = tool_call(json!({
        "children": [
            {
                "title": "first",
                "content": "first brief",
                "acceptance_criteria": ["assert first"]
            },
            {
                "title": "   ",
                "content": "x",
                "acceptance_criteria": ["assert second"]
            }
        ]
    }));
    let err = run_decompose(every_time(&response), dir.path())
        .await
        .expect_err("empty title");
    match err {
        DecomposerError::EmptyTitle(idx) => assert_eq!(idx, 1),
        other => panic!("expected EmptyTitle(1), got {other:?}"),
    }
}

#[tokio::test]
async fn empty_ac_in_both_array_and_content_errors_empty_acceptance_criteria() {
    let dir = TempDir::new().expect("tempdir");
    let response = tool_call(json!({
        "children": [
            {
                "title": "Foo",
                "content": "no AC section here",
                "acceptance_criteria": [],
                "files": ["src/foo.rs"]
            }
        ]
    }));
    let err = run_decompose(every_time(&response), dir.path())
        .await
        .expect_err("empty AC");
    match err {
        DecomposerError::EmptyAcceptanceCriteria(title) => assert_eq!(title, "Foo"),
        other => panic!("expected EmptyAcceptanceCriteria, got {other:?}"),
    }
}

#[tokio::test]
async fn ac_fallback_extracts_from_markdown_when_array_empty() {
    let dir = TempDir::new().expect("tempdir");
    let content = "# Foo\n\n## Acceptance Criteria\n\n- assert one thing\n- assert another\n\n## Next Section\nno\n";
    let response = tool_call(json!({
        "children": [
            {
                "title": "Foo",
                "content": content,
                "acceptance_criteria": [],
                "files": ["src/foo.rs"]
            }
        ]
    }));
    let works = run_decompose(every_time(&response), dir.path()).await.expect("ok");
    assert_eq!(works.len(), 1);
    assert_eq!(
        works[0].acceptance_criteria.len(),
        2,
        "AC should fall back to markdown extraction"
    );
}

#[tokio::test]
async fn every_work_has_parent_id_equal_to_plan_id() {
    let dir = TempDir::new().expect("tempdir");
    let response = tool_call(json!({
        "children": [
            {"title": "A", "content": "a", "acceptance_criteria": ["assert a"], "files": ["src/a.rs"]},
            {"title": "B", "content": "b", "acceptance_criteria": ["assert b"], "files": ["src/b.rs"]}
        ]
    }));
    let plan = fresh_plan("roots");
    let llm = ScriptedLlm::new();
    for reply in every_time(&response) {
        llm.queue_tool(reply);
    }
    let works = super::decompose(&plan, dir.path(), &llm, &DecomposerConfig::default())
        .await
        .expect("ok")
        .works;
    for w in &works {
        assert_eq!(w.parent_id, plan.id);
        assert_eq!(w.status, domain::WorkStatus::Pending);
    }
}

#[tokio::test]
async fn cut_off_reply_is_named_in_the_retry_without_its_text() {
    let dir = TempDir::new().expect("tempdir");
    let llm = ScriptedLlm::new();
    llm.queue_tool(Err(LlmError::Truncated {
        text: "half a plan".to_string(),
        limit: 20_000,
        usage: llm::Usage::default(),
    }));
    llm.queue_tool_keyed("half a plan", retryable_err("the text was sent back"));
    // Taken only by a prompt that holds the sentence.
    llm.queue_tool_keyed(
        "the reply was cut off at the limit of 20000 output tokens",
        ok(child_with_content("aaa")),
    );
    let works = super::decompose(&fresh_plan("g"), dir.path(), &llm, &DecomposerConfig::default())
        .await
        .expect("ok after retry")
        .works;
    assert_eq!(works.len(), 1);
}

/// Five items: two goals, a command, a table and history.
const PLAN: &str = "\
## Goals

- Skip what git ignores
- Never rewrite a file that is skipped today
- `otto ci` exits 0

| Setting | Value |
|---|---|
| hidden | false |

## Background

It was slow in the past.
";

/// Assigns every item of `PLAN` correctly.
fn walker_reply() -> serde_json::Value {
    json!({
        "children": [{
            "title": "Walker",
            "content": "Build the walker.",
            "acceptance_criteria": ["assert the walker walks"],
            "files": ["src/walker.rs"],
            "plan_requirements": [{"items": ["1-2", "4"]}],
            "plan_criteria": ["3"]
        }],
        "background": [{"items": ["5"], "reason": "history"}]
    })
}

async fn run_plan(goal: &str, llm: &ScriptedLlm) -> Result<Vec<domain::Work>, DecomposerError> {
    let dir = TempDir::new().expect("tempdir");
    let decomposition = super::decompose(&fresh_plan(goal), dir.path(), llm, &DecomposerConfig::default()).await?;
    Ok(decomposition.works)
}

#[tokio::test]
async fn plan_items_reach_the_model_with_their_numbers() {
    let llm = ScriptedLlm::new();
    llm.queue_tool_keyed(
        "[1] - Skip what git ignores\n[2] - Never rewrite",
        ok(tool_call(walker_reply())),
    );
    assert_eq!(run_plan(PLAN, &llm).await.expect("ok").len(), 1);
}

#[tokio::test]
async fn plan_items_left_out_three_times_stop_with_the_last_reason() {
    let llm = ScriptedLlm::new();
    // Items 1, 5 and 2 are left out, one per try.
    for (requirements, background) in [
        (json!(["2", "4"]), json!(["5"])),
        (json!(["1-2", "4"]), json!([])),
        (json!(["1", "4"]), json!(["5"])),
    ] {
        let mut reply = walker_reply();
        reply["children"][0]["plan_requirements"] = json!([{"items": requirements}]);
        reply["background"] = json!([{"items": background, "reason": "history"}]);
        llm.queue_tool(ok(tool_call(reply)));
    }
    let err = run_plan(PLAN, &llm).await.expect_err("item 2 has no owner");
    let DecomposerError::PlanItems(text) = &err else {
        panic!("expected PlanItems, got {err:?}");
    };
    assert!(text.contains("neither a Work nor a `background` entry: 2."), "{text}");
    assert!(
        text.ends_with("\n[2] Never rewrite a file that is skipped today"),
        "{text}"
    );
    assert!(llm.is_empty());
}

#[tokio::test]
async fn plan_items_repaired_at_the_third_call_are_accepted() {
    let mut first = walker_reply();
    first["children"][0]["content"] = json!("FIRST REPLY");
    first["children"][0]["plan_requirements"] = json!([{"items": ["2", "4"]}]);
    let mut second = walker_reply();
    second["background"] = json!([]);

    let llm = ScriptedLlm::new();
    llm.queue_tool(ok(tool_call(first)));
    llm.queue_tool_keyed("FIRST REPLY", ok(tool_call(second)));
    // The third prompt has the second reply and its error, and not the first.
    llm.queue_tool_keyed("FIRST REPLY", retryable_err("the first reply was shown again"));
    llm.queue_tool_keyed("nor a `background` entry: 5.", ok(tool_call(walker_reply())));
    let works = run_plan(PLAN, &llm).await.expect("ok at the third call");
    assert_eq!(works[0].title, "Walker");
    assert_eq!(llm.remaining(), (1, 0), "only the reply that nobody should take");
}

#[tokio::test]
async fn plan_items_left_out_are_repaired_from_the_last_reply() {
    let mut reply = walker_reply();
    reply["background"] = json!([]);
    let llm = ScriptedLlm::new();
    llm.queue_tool(ok(tool_call(reply.clone())));
    // Taken only by a prompt that has the reply, and the error behind it.
    let needle = format!(
        "{reply}\n```\n\nIt was rejected:\n\n    the reply does not assign the numbered items of the Plan correctly.\n    \
         Items with neither a Work nor a `background` entry: 5."
    );
    llm.queue_tool_keyed(&needle, ok(tool_call(walker_reply())));
    let works = run_plan(PLAN, &llm).await.expect("ok after retry");
    assert_eq!(works[0].title, "Walker");
    assert!(llm.is_empty());
}

#[tokio::test]
async fn plan_items_are_asked_for_again_after_an_api_error() {
    let llm = ScriptedLlm::new();
    llm.queue_tool(retryable_err("connection reset"));
    llm.queue_tool_keyed("Your last reply", retryable_err("there was no last reply"));
    llm.queue_tool_keyed(
        "## Previous Attempt Failed\n\n    LLM call failed: ",
        ok(tool_call(walker_reply())),
    );
    let works = run_plan(PLAN, &llm).await.expect("ok after retry");
    assert_eq!(works.len(), 1);
}

#[tokio::test]
async fn plan_items_are_copied_into_the_work_of_their_owner() {
    let llm = ScriptedLlm::new();
    llm.queue_tool(ok(tool_call(walker_reply())));
    let work = &run_plan(PLAN, &llm).await.expect("ok")[0];
    let brief = work.brief.as_deref().expect("brief");
    assert!(
        brief.starts_with("Build the walker.\n\n## From the Plan\n\nGoals\n- [1] Skip what git ignores\n- [2] Never"),
        "{brief}"
    );
    assert!(!brief.contains("in the past"), "background is nobody's: {brief}");
    let criteria: Vec<&str> = work.acceptance_criteria.iter().map(|c| c.text.as_str()).collect();
    assert_eq!(criteria, ["assert the walker walks", "[3] `otto ci` exits 0 (Goals)"]);
}

#[tokio::test]
async fn plan_items_can_be_the_only_criteria_of_a_work() {
    let mut reply = walker_reply();
    reply["children"][0]["acceptance_criteria"] = json!([]);
    let llm = ScriptedLlm::new();
    llm.queue_tool(ok(tool_call(reply)));
    let works = run_plan(PLAN, &llm).await.expect("ok");
    let criteria: Vec<&str> = works[0].acceptance_criteria.iter().map(|c| c.text.as_str()).collect();
    assert_eq!(criteria, ["[3] `otto ci` exits 0 (Goals)"]);
}

#[tokio::test]
async fn plan_items_in_a_table_are_in_the_brief_when_the_reply_calls_them_criteria() {
    let mut reply = walker_reply();
    reply["children"][0]["plan_requirements"] = json!([{"items": ["1-2"]}]);
    reply["children"][0]["plan_criteria"] = json!(["3-4"]);
    let llm = ScriptedLlm::new();
    llm.queue_tool(ok(tool_call(reply)));
    let works = run_plan(PLAN, &llm).await.expect("ok at the first try");
    let work = &works[0];
    assert_eq!(
        (&work.plan_requirements[..], &work.plan_criteria[..]),
        (&[1, 2, 4][..], &[3][..])
    );
    let brief = work.brief.as_deref().expect("brief");
    assert!(brief.contains("[4]\n  | Setting | Value |"), "{brief}");
    assert!(work.acceptance_criteria.iter().all(|c| !c.text.contains("| hidden |")));
}

#[tokio::test]
async fn plan_items_in_a_table_are_not_enough_as_the_only_criterion() {
    let mut reply = walker_reply();
    reply["children"][0]["acceptance_criteria"] = json!([]);
    reply["children"][0]["plan_requirements"] = json!([{"items": ["1-3"]}]);
    reply["children"][0]["plan_criteria"] = json!(["4"]);
    let llm = ScriptedLlm::new();
    (0..3).for_each(|_| llm.queue_tool(ok(tool_call(reply.clone()))));
    let error = run_plan(PLAN, &llm).await.expect_err("must be rejected");
    assert!(matches!(error, DecomposerError::EmptyAcceptanceCriteria(_)), "{error}");
}

#[tokio::test]
async fn plan_items_missing_by_the_hundred_are_all_named_in_the_retry() {
    // Every second one of 600 is missing, so no two of them make a range.
    let goal: String = (1..=600).map(|n| format!("- demand number {n}\n")).collect();
    let owned: Vec<String> = (1..=600).step_by(2).map(|n| n.to_string()).collect();
    let missing: Vec<String> = (2..=600).step_by(2).map(|n| n.to_string()).collect();
    assert_eq!(missing.len(), 300);
    let mut reply = walker_reply();
    reply["children"][0]["plan_criteria"] = json!([]);
    reply["children"][0]["plan_requirements"] = json!([{"items": owned}]);
    reply["background"] = json!([]);
    let mut repaired = reply.clone();
    repaired["children"][0]["plan_requirements"] = json!([{"items": ["1-600"]}]);

    let llm = ScriptedLlm::new();
    llm.queue_tool(ok(tool_call(reply)));
    // The list, and the quotes of the first ones behind it.
    let needle = format!(
        "entry: {}.\n    [2] demand number 2\n    [4] demand number 4\n",
        missing.join(", ")
    );
    llm.queue_tool_keyed(&needle, ok(tool_call(repaired)));
    assert_eq!(run_plan(&goal, &llm).await.expect("ok after retry").len(), 1);
}

#[tokio::test]
async fn plan_items_are_not_asked_for_when_there_is_one() {
    let llm = ScriptedLlm::new();
    llm.queue_tool_keyed("[1]", retryable_err("the only item has a number"));
    llm.queue_tool(ok(child_with_content("aaa")));
    assert_eq!(run_plan("- build a CLI", &llm).await.expect("ok").len(), 1);
    assert_eq!(llm.remaining(), (1, 0), "the first try must pass");
}

#[tokio::test]
async fn plan_items_are_asked_for_despite_an_old_copy_of_the_prompts() {
    let dir = TempDir::new().expect("tempdir");
    let copies = dir.path().join(".loopr/prompts/decompose/work");
    std::fs::create_dir_all(&copies).expect("dirs");
    std::fs::write(copies.join("system.pmt"), "OLD RULES {{tree}}").expect("write");
    std::fs::write(copies.join("user.pmt"), "OLD PLAN {{goal}}").expect("write");
    let llm = ScriptedLlm::new();
    llm.queue_tool_keyed("OLD RULES", retryable_err("the old copy was read"));
    llm.queue_tool_keyed("OLD PLAN", retryable_err("the old copy was read"));
    llm.queue_tool_keyed(
        "Every numbered item goes to each Work that must meet it",
        ok(tool_call(walker_reply())),
    );
    let works = super::decompose(&fresh_plan(PLAN), dir.path(), &llm, &DecomposerConfig::default())
        .await
        .expect("ok")
        .works;
    assert_eq!(works.len(), 1);
}

#[tokio::test]
async fn plan_items_that_nobody_owns_are_returned_with_place_and_reason() {
    let dir = TempDir::new().expect("tempdir");
    let llm = ScriptedLlm::new();
    llm.queue_tool(ok(tool_call(walker_reply())));
    let decomposition = super::decompose(&fresh_plan(PLAN), dir.path(), &llm, &DecomposerConfig::default())
        .await
        .expect("ok");
    let expected = domain::BackgroundItem {
        number: 5,
        text: "It was slow in the past.".to_string(),
        headings: vec!["Background".to_string()],
        context: Vec::new(),
        reason: "history".to_string(),
        checked_by_no_work: false,
    };
    assert_eq!(decomposition.background, [expected]);
}

#[tokio::test]
async fn plan_items_that_nobody_owns_keep_their_lead_in_and_parent() {
    let goal = "- walk\n\nRejected ideas, never build these:\n\n- a cache\n  - on disk";
    let reply = json!({
        "children": [{
            "title": "Walker",
            "content": "Build the walker.",
            "acceptance_criteria": ["it walks"],
            "files": ["src/walker.rs"],
            "plan_requirements": [{"items": ["1"]}]
        }],
        "background": [{"items": ["2-3"], "reason": "rejected"}]
    });
    let dir = TempDir::new().expect("tempdir");
    let llm = ScriptedLlm::new();
    llm.queue_tool(ok(tool_call(reply)));
    let background = super::decompose(&fresh_plan(goal), dir.path(), &llm, &DecomposerConfig::default())
        .await
        .expect("ok")
        .background;
    let lead_in = "Rejected ideas, never build these:";
    assert_eq!(background[0].context, [lead_in]);
    assert_eq!(background[1].context, [lead_in, "a cache"]);
}

#[tokio::test]
async fn plan_items_leave_no_background_when_there_is_one() {
    let dir = TempDir::new().expect("tempdir");
    let llm = ScriptedLlm::new();
    llm.queue_tool(ok(child_with_content("aaa")));
    let decomposition = super::decompose(&fresh_plan("a CLI"), dir.path(), &llm, &DecomposerConfig::default())
        .await
        .expect("ok");
    assert_eq!(decomposition.background, []);
}

/// Collects what the subscriber of a test writes.
#[derive(Clone, Default)]
struct Log(std::sync::Arc<std::sync::Mutex<Vec<u8>>>);

impl std::io::Write for Log {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        self.0.lock().expect("log").extend_from_slice(bytes);
        Ok(bytes.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

#[tokio::test]
async fn plan_items_are_read_from_children_in_a_string_with_a_warning() {
    let log = Log::default();
    let writer = log.clone();
    let subscriber = tracing_subscriber::fmt()
        .with_ansi(false)
        .with_writer(move || writer.clone())
        .finish();
    telemetry::ensure_global_interested_default();
    let _guard = tracing::subscriber::set_default(subscriber);

    let reply = walker_reply();
    let text = format!("{},\"background\":{}}}", reply["children"], reply["background"]);
    let llm = ScriptedLlm::new();
    llm.queue_tool(ok(tool_call(json!({"children": text}))));
    let works = run_plan(PLAN, &llm).await.expect("the first try passes");
    assert_eq!(works[0].title, "Walker");
    let log = String::from_utf8(log.0.lock().expect("log").clone()).expect("text");
    let warning = "`children` came as a string with JSON in it";
    assert!(log.lines().any(|l| l.contains("WARN") && l.contains(warning)), "{log}");
}
