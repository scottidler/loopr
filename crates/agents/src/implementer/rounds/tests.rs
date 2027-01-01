//! The tool loop, with real tools in a real worktree and a scripted model that
//! refuses a conversation that the API would refuse.

#![allow(clippy::unwrap_used)]

use std::path::Path;
use std::sync::Arc;

use serde_json::{Value, json};
use tempfile::TempDir;

use context::{InlineContextBuilder, StateSummary};
use llm::{MessageContent, Turn, asks};
use telemetry::Trace;

use super::*;
use crate::config::ImplementerConfig;
use crate::implementer::run_implementer;
use crate::implementer::tests::model::{Model, cut_off, fatal, says, unusable};
use crate::implementer::tests::{
    CollectingSink, Tool, bash, fake_worktree, init_repo, make_work, propose, real_tools, run, run_capture, write,
};
use crate::reply::script::refused;

mod cause;
mod thinking;

/// Ends an attempt whose Bundle is not looked at.
fn stop() -> Tool {
    ("need_help", json!({ "reason": "stop" }))
}

fn read(path: &str) -> Tool {
    ("read", json!({ "path": path }))
}

fn edit(path: &str, old: &str) -> Tool {
    (
        "edit",
        json!({ "path": path, "old_string": old, "new_string": "changed" }),
    )
}

fn commit() -> Tool {
    ("commit_changes", json!({ "message": "step" }))
}

struct Played {
    dir: TempDir,
    worktree: Worktree,
    model: Model,
    result: Result<Bundle, ImplementerError>,
}

impl Played {
    fn bundle(&self) -> &Bundle {
        self.result.as_ref().expect("no Bundle")
    }

    fn reason(&self) -> &str {
        match &self.result {
            Err(ImplementerError::EscalationNeeded { reason, .. }) => reason,
            other => panic!("expected EscalationNeeded, got {other:?}"),
        }
    }

    fn has(&self, path: &str) -> bool {
        self.worktree.path().join(path).exists()
    }

    /// The action and the result of each `tool` line of the trace.
    fn tools_in_trace(&self) -> Vec<(String, String)> {
        let trace = std::fs::read_to_string(self.dir.path().join("trace.jsonl")).unwrap();
        let lines = trace.lines().map(|line| serde_json::from_str::<Value>(line).unwrap());
        let text = |value: &Value| value.as_str().unwrap().to_string();
        lines
            .filter(|line| line["kind"] == "tool")
            .map(|line| (text(&line["data"]["action"]["type"]), text(&line["data"]["result"])))
            .collect()
    }
}

/// Run one attempt over `model` with `tools`, in a worktree that `prepare` has
/// changed.
async fn play_with<T: ToolExecutor>(
    model: Model,
    config: ImplementerConfig,
    scope: &[&str],
    tools: T,
    prepare: impl FnOnce(&Path),
) -> Played {
    let (dir, repo, base) = init_repo();
    let mut work = make_work();
    work.files = scope.iter().map(|s| s.to_string()).collect();
    let worktree = fake_worktree(&repo, &base, work.id.clone());
    prepare(worktree.path());
    let deps = Deps {
        llm: model,
        tools,
        store: CollectingSink::default(),
        context: InlineContextBuilder::new(),
        config,
        tool_schemas: tools::all_schemas(),
        state: StateSummary::default(),
        run_id: None,
        path_deny_patterns: Vec::new(),
        phase: None,
    };
    let context = CallContext {
        trace: Some(Arc::new(Trace::new(dir.path().join("trace.jsonl")))),
        ..CallContext::default()
    };
    let mut files = AttemptFiles::begin(context, &worktree).await;
    let result = run_implementer(&mut work, &worktree, &deps, &mut files).await;
    assert_eq!(deps.store.persisted.lock().unwrap().len(), usize::from(result.is_ok()));
    Played {
        dir,
        worktree,
        model: deps.llm,
        result,
    }
}

async fn play(model: Model, scope: &[&str]) -> Played {
    play_with(model, ImplementerConfig::default(), scope, real_tools(), |_| {}).await
}

fn tokens(input_tokens: u64) -> Usage {
    Usage {
        input_tokens,
        ..Usage::default()
    }
}

/// The text of the results in all messages.
fn all_results(messages: &[Message]) -> Vec<String> {
    let blocks = messages.iter().flat_map(|m| &m.content);
    let results = blocks.filter_map(|block| match block {
        MessageContent::ToolResult { content, .. } => Some(content.clone()),
        _ => None,
    });
    results.collect()
}

#[tokio::test]
async fn tool_loop_waits_for_results() {
    let model = Model::of([
        asks([read("README.md"), bash("echo two")]),
        asks([edit("README.md", "initial"), bash("cat README.md")]),
        asks([propose()]),
    ]);
    let played = play(model, &["README.md"]).await;
    assert_eq!(played.bundle().paths, ["README.md"]);
    assert!(!played.bundle().force_proposed);

    let model = &played.model;
    assert_eq!(model.calls(), 3);
    let sizes: Vec<usize> = (1..=3).map(|n| model.sent(n).len()).collect();
    assert_eq!(sizes, [1, 3, 5], "one conversation, two messages more per round");
    let first = model.results(2);
    assert_eq!(first.len(), 2);
    assert!(
        first[0].0.contains("initial") && first[1].0.starts_with("two\n"),
        "{first:?}"
    );
    // In order: the command sees the edit before it.
    assert!(model.results(3)[1].0.starts_with("changed\n"), "{:?}", model.results(3));
    assert!(model.told(2).is_empty() && model.told(3).is_empty());
    // The first message stays as it is, for the prompt cache.
    let first_message = |n: usize| format!("{:?}", model.sent(n)[0]);
    assert_eq!(first_message(1), first_message(3));
}

#[tokio::test]
async fn tool_loop_runs_nothing_after_an_ending_tool() {
    let model = Model::of([asks([write("a.txt"), propose(), write("b.txt")])]);
    let played = play(model, &[]).await;
    assert_eq!(played.bundle().paths, ["a.txt"]);
    assert!(!played.has("b.txt"));
}

/// The four files of the run that failed over a cut to 4,000 characters
/// (`docs/plan/2026-12-25-whitespace-comparison-run.md`).
#[tokio::test]
async fn tool_loop_keeps_a_file_read_in_round_one() {
    let files = [
        ("walker.rs", 130),
        ("config.rs", 190),
        ("lib.rs", 100),
        ("cargo.txt", 10),
    ];
    let line = |path: &str, n: usize| format!("{:<100}", format!("// line {n} of {path}"));
    let rounds = (0..20).map(|n| asks([bash(&format!("echo {n}"))]));
    let model = Model::of(
        [asks(files.map(|(path, _)| read(path)))]
            .into_iter()
            .chain(rounds)
            .chain([asks([stop()])]),
    );
    let played = play_with(model, ImplementerConfig::default(), &[], real_tools(), |worktree| {
        for (path, count) in files {
            let lines: String = (0..count).map(|n| line(path, n) + "\n").collect();
            std::fs::write(worktree.join(path), lines).unwrap();
        }
    })
    .await;
    assert_eq!(played.model.calls(), 22);
    let results = all_results(&played.model.sent(22));
    for ((path, count), result) in files.into_iter().zip(&results) {
        for n in 0..count {
            assert!(result.contains(&line(path, n)), "line {n} of {path} is missing");
        }
        assert!(!result.contains("missing here"), "{path} was cut");
    }
}

#[tokio::test]
async fn tool_loop_resumes_after_a_cut_off_reply() {
    let cut = |done: &str, half: &str| cut_off(asks([write(done), write(half)]));
    let model = Model::of([cut("a.txt", "b.txt"), asks([stop()])]);
    let played = play(model, &[]).await;
    assert!(played.has("a.txt"), "the finished request ran");
    assert!(!played.has("b.txt"), "the last one can be incomplete and still parse");
    let model = &played.model;
    assert_eq!(model.results(2).len(), 1);
    let told = model.told(2);
    assert_eq!(told.len(), 1);
    for part in [
        "cut off at the limit of 20000 output tokens",
        "for `write`, was not complete",
        "smaller steps",
    ] {
        assert!(told[0].contains(part), "{part}: {told:?}");
    }
    assert!(
        !format!("{:?}", model.sent(2)).contains("b.txt"),
        "the request is not sent back"
    );

    // The fourth in a row ends the attempt, and its finished request still ran.
    let model = Model::of([
        cut("a.txt", "x"),
        cut("b.txt", "x"),
        cut("c.txt", "x"),
        asks([bash("true")]),
        cut("d.txt", "x"),
        cut("e.txt", "x"),
        cut("f.txt", "x"),
        cut("g.txt", "x"),
    ]);
    let played = play(model, &[]).await;
    assert_eq!(played.model.calls(), 8);
    assert!(played.has("g.txt"));
    let reason = played.reason();
    assert!(
        reason.contains("4 replies in a row were cut off") && reason.contains("limit of 20000 output tokens"),
        "{reason}"
    );
}

/// Nothing is left of such a reply, so no message stands for it.
#[tokio::test]
async fn tool_loop_adds_no_message_for_a_reply_with_nothing_left() {
    let empty = |stop_reason| Turn {
        content: Vec::new(),
        stop_reason,
    };
    let model = Model::of([
        cut_off(asks([write("a.txt")])),
        empty(StopReason::EndTurn),
        asks([stop()]),
    ]);
    let played = play(model, &[]).await;
    assert_eq!(played.reason(), "stop");
    let model = &played.model;
    assert_eq!((model.sent(2).len(), model.sent(3).len()), (1, 1));
    let told = model.told(3);
    assert_eq!(told.len(), 3, "the task, the cut-off reply and the reminder: {told:?}");
    assert!(told[1].contains("for `write`"), "{told:?}");
    assert_eq!(told[2], REMINDER);
}

/// `Model` checks every call. Cut-off replies, refused requests, several tools
/// at once and seven summaries are in this one.
#[tokio::test]
async fn tool_loop_never_splits_request_and_result() {
    let config = ImplementerConfig {
        compact_at_tokens: 1_000,
        ..ImplementerConfig::default()
    };
    let mut model = Model::default();
    for n in 0..24 {
        let echo = bash(&format!("echo round {n}"));
        let turn = match n % 4 {
            0 => asks([echo, bash("true"), read("absent.md")]),
            1 => cut_off(asks([echo, bash("true")])),
            2 => asks([("write", json!("{\"path")), echo, propose()]),
            _ => cut_off(says("I will now", StopReason::EndTurn)),
        };
        model = model.then_with(turn, tokens(1_001));
    }
    // One before call 7, and then one whenever six more messages have come in.
    let mut model = model.then(asks([stop()]));
    for text in [
        "SUMMARY 1",
        "SUMMARY 2",
        "SUMMARY 3",
        "SUMMARY 4",
        "SUMMARY 5",
        "SUMMARY 6",
        "SUMMARY 7",
    ] {
        model = model.summary(Ok((text, Usage::default())));
    }
    let played = play_with(model, config, &[], real_tools(), |_| {}).await;
    assert_eq!(played.reason(), "stop");
    let model = &played.model;
    assert_eq!(model.calls(), 25);
    let summarized = model.summarized();
    assert_eq!(summarized.len(), 7);
    assert!(summarized[0].contains("ship a feature"), "the task: {}", summarized[0]);
    assert!(summarized[0].contains("round 0") && !summarized[0].contains("SUMMARY"));
    assert!(summarized[1].contains("SUMMARY 1"), "{}", summarized[1]);

    // The task stays, the last summary replaces the others, and the newest
    // rounds are whole.
    let last = model.sent(25);
    let first = format!("{:?}", last[0]);
    assert!(first.contains("ship a feature"), "{first}");
    assert_eq!(first.matches("SUMMARY").count(), 1, "{first}");
    assert!(last.len() < 20, "{} messages", last.len());
    let results = all_results(&last).join("\n");
    assert!(
        !results.contains("round 0\n") && results.contains("round 22\n"),
        "{results}"
    );
}

#[tokio::test]
async fn tool_loop_edit_clears_recorded_runs() {
    let runs = |tools: Vec<Tool>| async {
        let played = play(Model::of([asks(tools), asks([propose()])]), &["README.md"]).await;
        let runs = &played.bundle().recorded_runs.runs;
        runs.iter().map(|run| run.command.clone()).collect::<Vec<_>>()
    };
    let change = edit("README.md", "initial");
    assert_eq!(runs(vec![change.clone(), bash("echo after")]).await, ["echo after"]);
    let both = vec![bash("echo before"), change, bash("echo after")];
    assert_eq!(runs(both).await, ["echo after"]);
}

#[tokio::test]
async fn tool_loop_drops_out_of_scope_files() {
    let model = Model::of([
        asks([write("src/a.txt"), write("stray.txt"), commit()]),
        asks([commit()]),
        asks([propose()]),
    ]);
    let played = play(model, &["src/"]).await;
    let committed = &played.model.results(2)[2];
    assert!(!committed.1);
    assert!(committed.0.starts_with("committed "), "{committed:?}");
    let nothing = &played.model.results(3)[0];
    assert!(
        !nothing.1 && nothing.0.starts_with("nothing to commit\n"),
        "{nothing:?}"
    );
    for (text, _) in [committed, nothing] {
        assert!(
            text.contains("1 out-of-scope path(s) were dropped from this commit") && text.contains(r#"["stray.txt"]"#),
            "{text}"
        );
    }
    assert_eq!(played.bundle().paths, ["src/a.txt"]);
    assert_eq!(played.bundle().dropped_paths, ["stray.txt"]);
}

#[tokio::test]
async fn tool_loop_refused_propose_goes_on() {
    let done = || ("done", json!({ "message": "nothing to do" }));
    let model = Model::of([
        asks([write("stray.txt"), propose()]),
        asks([write("src/a.txt"), done()]),
        asks([("propose_bundle", json!({ "claims": "not a list" }))]),
        asks([propose()]),
    ]);
    let played = play(model, &["src/"]).await;
    assert_eq!(played.bundle().paths, ["src/a.txt"]);
    assert_eq!(played.bundle().claims, ["it works"]);
    let model = &played.model;
    let refused = |n: usize| {
        let (text, is_error) = model.results(n).pop().unwrap();
        assert!(is_error, "{text}");
        text
    };
    let nothing = refused(2);
    assert!(
        nothing.contains("no commits to propose") && nothing.contains(r#"["stray.txt"]"#),
        "{nothing}"
    );
    let work = refused(3);
    assert!(work.contains("`done` refused") && work.contains("src/a.txt"), "{work}");
    assert!(refused(4).contains("does not fit"));
    // The trace has a line for each of them.
    let expected = [
        ("run_tool", "tool_output"),
        ("propose_bundle", "error"),
        ("run_tool", "tool_output"),
        ("done", "error"),
        ("run_tool", "error"),
        ("propose_bundle", "bundle_created"),
    ];
    let expected = expected.map(|(action, result)| (action.to_string(), result.to_string()));
    assert_eq!(played.tools_in_trace(), expected);
}

fn pre_commit_hook(worktree: &Path, body: &str) {
    use std::os::unix::fs::PermissionsExt;
    let git = run_capture(worktree, &["rev-parse", "--git-common-dir"]);
    let hook = Path::new(&git).join("hooks/pre-commit");
    std::fs::create_dir_all(hook.parent().unwrap()).unwrap();
    std::fs::write(&hook, format!("#!/bin/sh\n{body}\n")).unwrap();
    std::fs::set_permissions(&hook, std::fs::Permissions::from_mode(0o755)).unwrap();
}

/// A hook of the target that refuses a commit is a failure like any other.
#[tokio::test]
async fn tool_loop_gives_a_failed_commit_back_to_the_model() {
    let model = Model::of([
        asks([write("a.txt"), commit()]),
        asks([write("fixed.txt")]),
        asks([propose()]),
    ]);
    let played = play_with(model, ImplementerConfig::default(), &[], real_tools(), |worktree| {
        pre_commit_hook(worktree, "[ -e fixed.txt ] || { echo NOT FIXED >&2; exit 1; }");
    })
    .await;
    let (text, is_error) = played.model.results(2).pop().unwrap();
    assert!(is_error && text.contains("NOT FIXED"), "{text}");
    assert_eq!(played.bundle().paths, ["a.txt", "fixed.txt"]);
}

#[tokio::test]
async fn tool_loop_gives_a_request_that_it_cannot_run_back_as_an_error() {
    let raw = "{\"path\": \"a.txt\", \"content\": \"half";
    let model = Model::of([
        asks([
            ("write", json!(raw)),
            ("fly", json!({})),
            ("read", json!({ "file": "x" })),
        ]),
        asks([stop()]),
    ]);
    let played = play(model, &[]).await;
    let results = played.model.results(2);
    assert!(results.iter().all(|(_, is_error)| *is_error), "{results:?}");
    assert!(
        results[0].0.contains("not a JSON object") && results[0].0.contains(raw),
        "{results:?}"
    );
    assert!(results[1].0.contains("fly"), "{results:?}");
    assert!(results[2].0.contains("unknown field `file`"), "{results:?}");
}

/// Nothing is dispatched after the call that reached the cap.
#[tokio::test]
async fn tool_loop_counts_the_summary_in_the_cost_cap() {
    // $0.10 each on Sonnet.
    let cost = || Usage {
        model: Some("claude-sonnet-4-6".to_string()),
        cache_read_input_tokens: 333_334,
        ..Usage::default()
    };
    let attempt = |cap: f64| async move {
        let rounds = (0..6).fold(Model::default(), |model, n| {
            model.then_with(asks([bash(&format!("echo {n}"))]), cost())
        });
        let model = rounds.summary(Ok(("SUMMARY", cost()))).then(asks([stop()]));
        let config = ImplementerConfig {
            per_work_cost_cap_usd: Some(cap),
            ..ImplementerConfig::default()
        };
        play_with(model, config, &[], real_tools(), |_| {}).await
    };
    // Six rounds are $0.60, the summary makes it $0.70.
    let capped = attempt(0.65).await;
    assert!(capped.reason().contains("cost cap"), "{}", capped.reason());
    assert_eq!((capped.model.calls(), capped.model.summarized().len()), (6, 1));

    let enough = attempt(0.75).await;
    assert_eq!(enough.reason(), "stop");
    assert_eq!(enough.model.calls(), 7);

    let first_call = attempt(0.05).await;
    assert_eq!(first_call.model.calls(), 1);
    assert!(
        first_call.tools_in_trace().is_empty(),
        "the check comes before the tools"
    );
}

#[tokio::test]
async fn tool_loop_summarizes_only_over_the_limit() {
    let used = |uncached, written, cached| Usage {
        input_tokens: uncached,
        cache_creation_input_tokens: written,
        cache_read_input_tokens: cached,
        ..Usage::default()
    };
    let attempt = |last: Turn, usage: Usage| async move {
        let model = (0..5)
            .fold(Model::default(), |model, n| {
                model.then(asks([bash(&format!("echo {n}"))]))
            })
            .then_with(last, usage)
            .summary(Ok(("SUMMARY", Usage::default())))
            .then(asks([stop()]));
        let config = ImplementerConfig {
            compact_at_tokens: 6_000,
            ..ImplementerConfig::default()
        };
        let played = play_with(model, config, &[], real_tools(), |_| {}).await;
        assert_eq!(played.reason(), "stop");
        (played.model.summarized().len(), played.model.sent(7).len())
    };
    let round = || asks([bash("echo last")]);
    assert_eq!(
        attempt(round(), used(1_000, 2_000, 3_000)).await,
        (0, 13),
        "at the limit"
    );
    assert_eq!(attempt(round(), used(1_000, 2_000, 3_001)).await, (1, 7), "one over it");
    // The window of the model is full, whatever the numbers say.
    let full = Turn {
        stop_reason: StopReason::ContextFull,
        ..asks([bash("echo last"), bash("echo dropped")])
    };
    assert_eq!(attempt(full, used(1, 0, 0)).await, (1, 7));
}

#[tokio::test]
async fn tool_loop_says_when_the_context_window_is_full() {
    let full = Turn {
        stop_reason: StopReason::ContextFull,
        ..asks([bash("true"), write("a.txt")])
    };
    let played = play(Model::of([full, asks([stop()])]), &[]).await;
    let told = played.model.told(2);
    assert!(told[0].contains("filled the model's context window"), "{told:?}");
    assert!(told[0].contains("for `write`"), "{told:?}");
    assert!(!played.has("a.txt"));
}

#[tokio::test]
async fn tool_loop_refuses_to_end_after_a_failure_in_the_same_reply() {
    let bad_edit = || edit("README.md", "absent");
    let done = || ("done", json!({ "message": "fine" }));
    let model = Model::of([
        asks([write("a.txt"), bad_edit(), bash("true"), commit(), propose(), done()]),
        asks([propose()]),
    ]);
    let played = play(model, &[]).await;
    let results = played.model.results(2);
    let errors: Vec<bool> = results.iter().map(|(_, is_error)| *is_error).collect();
    assert_eq!(errors, [false, true, false, true, true, true], "{results:?}");
    for (text, _) in &results[3..] {
        assert!(text.contains("`edit` failed earlier in the same reply"), "{text}");
    }
    // Nothing was committed until the model had seen the failure.
    assert_eq!(played.bundle().claims, ["it works"]);
    let commits = run_capture(played.worktree.path(), &["log", "--format=%s", "main..HEAD"]);
    assert_eq!(commits, "propose_bundle: stage remaining changes");

    let played = play(Model::of([asks([bad_edit(), stop()])]), &[]).await;
    assert_eq!(played.reason(), "stop", "`need_help` always works");
}

#[tokio::test]
async fn tool_loop_ends_after_five_failed_rounds() {
    let bad = |n: usize| {
        asks([
            read(&format!("absent-{n}.md")),
            edit("README.md", &format!("absent {n}")),
        ])
    };
    let played = play(Model::of((1..=5).map(bad)), &[]).await;
    assert_eq!(played.model.calls(), 5);
    let reason = played.reason();
    assert!(
        reason.starts_with("every tool failed in 5 rounds in a row. The last error: ") && reason.contains("edit"),
        "{reason}"
    );
    let hinted: Vec<bool> = (2..=5)
        .map(|n| played.model.told(n).iter().any(|text| text == CHANGE_APPROACH))
        .collect();
    assert_eq!(hinted, [false, false, true, false], "after the third one");

    // One good tool starts the count again. A round without tools does not count.
    let model = Model::of(
        (1..=4)
            .map(bad)
            .chain([asks([read("absent.md"), bash("true")])])
            .chain((6..=9).map(bad))
            .chain([says("Hm.", StopReason::EndTurn), bad(10)]),
    );
    let played = play(model, &[]).await;
    assert_eq!(played.model.calls(), 11);
    assert!(played.reason().contains("5 rounds in a row"), "{}", played.reason());
}

/// The reason goes to the next attempt, so it must not be long.
#[tokio::test]
async fn tool_loop_cuts_the_last_error_in_the_reason() {
    let long = |n: usize| asks([("read", json!({ "path": format!("{n}{}", "y".repeat(2_000)) }))]);
    let played = play(Model::of((1..=5).map(long)), &[]).await;
    let reason = played.reason();
    assert!(reason.contains("characters are missing here"), "{reason}");
    assert!(reason.chars().count() < 700, "{}", reason.chars().count());
}

/// Every `bash` prints as many characters as its command says.
struct Printer;

impl ToolExecutor for Printer {
    async fn execute(&self, _: &str, input: &Value, _: &Path) -> Result<String, DispatchError> {
        let count: usize = input["command"].as_str().unwrap().parse().unwrap();
        let output = json!({
            "stdout": "", "stderr": "", "combined_output": "\u{e9}".repeat(count), "exit_code": 0,
            "duration_ms": 1, "timed_out": false, "truncated": false, "persisted_output_path": null,
        });
        Ok(output.to_string())
    }
}

#[tokio::test]
async fn tool_loop_limits_the_results_of_one_round() {
    // The characters of each output that the model sees, and whether a marker
    // stands for the rest.
    let shown = |sizes: Vec<usize>| async move {
        let config = ImplementerConfig {
            max_result_chars: 5_000,
            max_round_chars: 8_000,
            ..ImplementerConfig::default()
        };
        let printed = asks(sizes.iter().map(|size| bash(&size.to_string())));
        let played = play_with(Model::of([printed, asks([stop()])]), config, &[], Printer, |_| {}).await;
        let results = played.model.results(2);
        let of = |(text, _): &(String, bool)| (text.matches('\u{e9}').count(), text.contains("are missing here"));
        results.iter().map(of).collect::<Vec<_>>()
    };
    assert_eq!(shown(vec![5_000]).await, [(5_000, false)], "one result at its limit");
    assert_eq!(shown(vec![5_001]).await, [(5_000, true)], "and one over it");
    assert_eq!(
        shown(vec![5_000, 3_000]).await,
        [(5_000, false), (3_000, false)],
        "a round at its limit"
    );
    assert_eq!(
        shown(vec![5_000, 3_001]).await,
        [(4_999, true), (3_001, false)],
        "and one over it"
    );
}

#[tokio::test]
async fn tool_loop_says_when_a_read_is_not_the_whole_file() {
    let page = |offset: u64| ("read", json!({ "path": "long.txt", "offset": offset }));
    let model = Model::of([asks([read("long.txt"), page(500), read("README.md")]), asks([stop()])]);
    let played = play_with(model, ImplementerConfig::default(), &[], real_tools(), |worktree| {
        let lines: String = (1..=700).map(|n| format!("line {n}\n")).collect();
        std::fs::write(worktree.join("long.txt"), lines).unwrap();
    })
    .await;
    let results = played.model.results(2);
    let last_line = |n: usize| results[n].0.lines().last().unwrap().to_string();
    assert_eq!(last_line(0), "lines 1-500 of 700, go on with offset 500");
    assert!(results[0].0.contains("line 500\n") && !results[0].0.contains("line 501\n"));
    assert_eq!(last_line(1), "lines 501-700 of 700");
    assert!(results[1].0.contains("line 501\n") && results[1].0.contains("line 700\n"));
    assert!(last_line(2).ends_with("initial"), "{:?}", results[2]);
}

#[tokio::test]
async fn tool_loop_does_not_repeat_a_failed_summary() {
    let config = ImplementerConfig {
        compact_at_tokens: 1_000,
        ..ImplementerConfig::default()
    };
    let output = "x".repeat(300);
    let rounds = (0..10).fold(Model::default(), |model, n| {
        model.then_with(asks([bash(&format!("echo {output} {n}"))]), tokens(5_000))
    });
    let model = rounds
        .then(asks([stop()]))
        .summary(Err(fatal("no summary today")))
        .summary(Ok(("SUMMARY", Usage::default())));
    let played = play_with(model, config, &[], real_tools(), |_| {}).await;
    assert_eq!(played.reason(), "stop", "the attempt goes on");
    let model = &played.model;
    assert_eq!(model.summarized().len(), 2);

    // It failed before call 7. The old results are gone, and the messages stay.
    let sent = model.sent(7);
    assert_eq!(sent.len(), 13);
    let results = all_results(&sent);
    let removed = |text: &String| text == "removed, read it again if needed";
    let expected = [true, true, true, false, false, false];
    assert_eq!(results.iter().map(removed).collect::<Vec<_>>(), expected);
    // Six messages later there is a new try, and not before.
    let sizes: Vec<usize> = (7..=11).map(|n| model.sent(n).len()).collect();
    assert_eq!(sizes, [13, 15, 17, 7, 9]);
}

/// A summary that was cut off is better than none.
#[tokio::test]
async fn tool_loop_uses_a_summary_that_was_cut_off() {
    let truncated = llm::LlmError::Truncated {
        text: "HALF A SUMM".to_string(),
        limit: 20_000,
        usage: Usage::default(),
    };
    let model = (0..6)
        .fold(Model::default(), |model, n| {
            model.then_with(asks([bash(&format!("echo {n}"))]), tokens(150_001))
        })
        .summary(Err(truncated))
        .then(asks([stop()]));
    let played = play(model, &[]).await;
    let first = format!("{:?}", played.model.sent(7)[0]);
    assert!(first.contains("HALF A SUMM"), "{first}");
}

#[tokio::test]
async fn tool_loop_force_propose_refuses_out_of_scope_commits() {
    let attempt = |scope: &'static [&'static str]| async move {
        let config = ImplementerConfig {
            max_iterations: 1,
            ..ImplementerConfig::default()
        };
        let model = Model::of([asks([write("src/a.txt")])]);
        play_with(model, config, scope, real_tools(), |worktree| {
            std::fs::write(worktree.join("stray.txt"), "x\n").unwrap();
            run(worktree, &["add", "stray.txt"]);
            run(worktree, &["commit", "-q", "-m", "own commit"]);
        })
        .await
    };
    let refused = attempt(&["src/"]).await;
    let reason = refused.reason();
    assert!(
        reason.contains("iteration cap reached")
            && reason.contains(r#"outside the Work's `files` scope: ["stray.txt"]"#),
        "{reason}"
    );
    assert_eq!(
        attempt(&["src/", "stray.txt"]).await.bundle().paths,
        ["src/a.txt", "stray.txt"]
    );
}

#[tokio::test]
async fn tool_loop_offers_thirteen_tools() {
    let played = play(Model::of([asks([bash("true")]), asks([stop()])]), &[]).await;
    let names = |n: usize| {
        let tools = played.model.offered(n);
        tools.into_iter().map(|tool| tool.name).collect::<Vec<_>>()
    };
    let expected = [
        "read",
        "write",
        "edit",
        "bash",
        "grep",
        "glob",
        "list",
        "tree",
        "find",
        "commit_changes",
        "propose_bundle",
        "done",
        "need_help",
    ];
    assert_eq!(names(1), expected);
    assert_eq!(names(2), expected, "the cache starts with them");
    for tool in played.model.offered(1) {
        assert_eq!(tool.input_schema["type"], "object", "{}", tool.name);
        assert!(tool.input_schema["properties"].is_object(), "{}", tool.name);
    }
}

#[tokio::test]
async fn tool_loop_red_test_run_is_not_a_failed_tool() {
    let red = (1..=6).map(|n| asks([bash(&format!("echo red {n}; exit {n}"))]));
    let last = asks([write("a.txt"), bash("exit 9"), propose()]);
    let played = play(Model::of(red.chain([last])), &[]).await;
    assert_eq!(played.bundle().paths, ["a.txt"], "a red run does not refuse the Bundle");
    let (text, is_error) = &played.model.results(7)[0];
    assert!(!is_error);
    assert_eq!(text, "red 6\nexit code 6");
    assert!(
        (2..=7).all(|n| played.model.told(n).is_empty()),
        "no word about failures"
    );
    assert_eq!(played.bundle().recorded_runs.runs[0].exit_code, 9);
}

/// A command that was stopped is not finished, so it does count.
#[tokio::test]
async fn tool_loop_counts_a_command_that_timed_out_as_failed() {
    let slow = ("bash", json!({ "command": "sleep 30", "timeout_secs": 1 }));
    let played = play(
        Model::of([asks([write("a.txt"), slow, propose()]), asks([stop()])]),
        &[],
    )
    .await;
    let errors: Vec<bool> = played.model.results(2).iter().map(|(_, is_error)| *is_error).collect();
    assert_eq!(errors, [false, true, true]);
}

#[tokio::test]
async fn tool_loop_reminds_once_and_then_proposes_what_is_there() {
    let quiet = || says("All done!", StopReason::EndTurn);
    let model = Model::of([asks([write("a.txt")]), quiet(), bash_round(), quiet(), quiet()]);
    let played = play(model, &[]).await;
    let bundle = played.bundle();
    assert!(bundle.force_proposed);
    assert_eq!(
        bundle.claims,
        ["force_proposed: the model stopped twice, without propose_bundle"]
    );
    assert_eq!(bundle.paths, ["a.txt"]);
    let subject = run_capture(played.worktree.path(), &["log", "-1", "--format=%s"]);
    assert_eq!(subject, "force-propose: the model stopped twice");
    assert_eq!(played.model.told(3), [REMINDER]);
    assert!(played.model.told(4).is_empty());
    assert_eq!(played.model.told(5), [REMINDER]);
    let last = played.tools_in_trace().pop().unwrap();
    assert_eq!(last, ("force_propose".to_string(), "bundle_created".to_string()));
}

fn bash_round() -> Turn {
    asks([bash("true")])
}

#[tokio::test]
async fn tool_loop_ends_when_the_model_refuses() {
    let refusal = Turn {
        stop_reason: StopReason::Refusal,
        ..asks([write("a.txt")])
    };
    let played = play(Model::of([refusal]), &[]).await;
    assert!(played.reason().contains("refused"), "{}", played.reason());
    assert!(!played.has("a.txt"));
}

#[tokio::test]
async fn tool_loop_says_when_ten_rounds_are_left() {
    let config = |max_iterations| ImplementerConfig {
        max_iterations,
        ..ImplementerConfig::default()
    };
    let rounds = |count: usize| Model::of((0..count).map(|n| asks([bash(&format!("echo {n}"))])));
    let played = play_with(rounds(12), config(12), &[], real_tools(), |_| {}).await;
    assert!(
        played
            .reason()
            .contains("iteration cap reached, with no in-scope change")
    );
    assert_eq!(played.model.calls(), 12);
    let noticed: Vec<usize> = (2..=12).filter(|n| !played.model.told(*n).is_empty()).collect();
    assert_eq!(noticed, [3], "ten more replies follow the second one");
    assert_eq!(played.model.told(3), ["10 rounds are left in this attempt."]);
}

/// The third identical request in a row ends the attempt, in one reply or over
/// several.
#[tokio::test]
async fn tool_loop_ends_on_the_third_identical_request() {
    let same = || bash("echo same");
    let played = play(Model::of([asks([same(), same()]), asks([same()])]), &[]).await;
    assert!(
        played.reason().contains("same action repeated 3 times"),
        "{}",
        played.reason()
    );
    assert_eq!(played.tools_in_trace().len(), 2);
}

/// After a commit, only a diff against the base needs this object.
const BREAK_THE_DIFF: &str = "o=$(git rev-parse HEAD~1:src); \
    rm -f $(git rev-parse --git-common-dir)/objects/$(echo $o | cut -c1-2)/$(echo $o | cut -c3-)";

/// An empty list of paths would pass the check of the scope.
#[tokio::test]
async fn tool_loop_takes_a_failed_diff_for_an_error() {
    for last in [asks([propose()]), says("Done.", StopReason::EndTurn)] {
        let (_dir, repo, _) = init_repo();
        std::fs::create_dir(repo.join("src")).unwrap();
        std::fs::write(repo.join("src/a.txt"), "old\n").unwrap();
        run(&repo, &["add", "-A"]);
        run(&repo, &["commit", "-q", "-m", "src"]);
        let base = run_capture(&repo, &["rev-parse", "HEAD"]);
        let mut work = make_work();
        let worktree = fake_worktree(&repo, &base, work.id.clone());
        std::fs::write(worktree.path().join("src/a.txt"), "new\n").unwrap();
        let proposes = last.stop_reason == StopReason::ToolUse;
        let deps = Deps {
            llm: Model::of([asks([commit(), bash(BREAK_THE_DIFF)]), last, asks([stop()])]),
            tools: real_tools(),
            store: CollectingSink::default(),
            context: InlineContextBuilder::new(),
            config: ImplementerConfig {
                max_iterations: if proposes { 3 } else { 2 },
                ..ImplementerConfig::default()
            },
            tool_schemas: Vec::new(),
            state: StateSummary::default(),
            run_id: None,
            path_deny_patterns: Vec::new(),
            phase: None,
        };
        let mut files = AttemptFiles::begin(CallContext::default(), &worktree).await;
        let error = run_implementer(&mut work, &worktree, &deps, &mut files)
            .await
            .unwrap_err();
        assert!(deps.store.persisted.lock().unwrap().is_empty());
        let told = if proposes { deps.llm.results(3)[0].0.clone() } else { error.to_string() };
        assert!(told.contains("git diff --name-only failed"), "{told}");
    }
}

/// Such a hook formats what it commits. The green run was one of the old code.
#[tokio::test]
async fn tool_loop_commit_hook_that_changes_a_file_clears_recorded_runs() {
    let test_run = || bash("grep -qx new a.txt");
    let start = || asks([write("a.txt"), test_run()]);
    let through_a_commit = || vec![start(), asks([commit()]), asks([propose()])];
    // The hook staged its change in an index of the commit's own. So the first
    // `propose_bundle` finds a change that is none, and git refuses to commit it.
    let through_a_staged_commit = || vec![start(), asks([commit()]), asks([propose()]), asks([propose()])];
    let proposed_twice = || vec![start(), asks([propose()]), asks([propose()])];
    let proposed_at_once = || vec![start(), asks([propose()])];
    let refuses = "echo changed > a.txt; exit 1";
    let stages = "echo changed > a.txt; git add a.txt";
    let leaves_it = "true";
    // The rounds, what the hook does to the first commit, and the runs that the
    // Bundle may hold.
    let cases = [
        ("commit_changes, refused", through_a_commit(), refuses, 0),
        ("commit_changes, staged", through_a_staged_commit(), stages, 0),
        ("commit_changes, no change", through_a_commit(), leaves_it, 1),
        ("propose_bundle, refused", proposed_twice(), refuses, 0),
        ("propose_bundle, staged", proposed_at_once(), stages, 0),
        ("propose_bundle, no change", proposed_at_once(), leaves_it, 1),
        ("force-propose, staged", vec![start()], stages, 0),
        ("force-propose, no change", vec![start()], leaves_it, 1),
    ];
    for (case, rounds, hook, runs) in cases {
        let config = ImplementerConfig {
            max_iterations: u32::try_from(rounds.len()).unwrap(),
            ..ImplementerConfig::default()
        };
        let played = play_with(Model::of(rounds), config, &["a.txt"], real_tools(), |worktree| {
            pre_commit_hook(worktree, &format!("if grep -qx new a.txt; then {hook}; fi"));
        })
        .await;
        let bundle = played.bundle();
        assert_eq!(bundle.recorded_runs.runs.len(), runs, "{case}");
        let committed = run_capture(played.worktree.path(), &["show", "HEAD:a.txt"]);
        assert_eq!(committed, if runs == 0 { "changed" } else { "new" }, "{case}");
        assert_eq!(bundle.force_proposed, case.starts_with("force"), "{case}");
    }
}

/// The configured one is the default, Sonnet 5.6: $0.10 for this many tokens.
#[tokio::test]
async fn a_reply_of_a_model_without_a_price_counts_at_the_price_of_the_configured_one() {
    let cost = Usage {
        model: Some("claude-sonnet-5-6-preview".to_string()),
        cache_read_input_tokens: 1_000_000,
        ..Usage::default()
    };
    let config = ImplementerConfig {
        per_work_cost_cap_usd: Some(0.05),
        ..ImplementerConfig::default()
    };
    let model = Model::default().then_with(asks([bash("echo 1")]), cost);
    let played = play_with(model, config, &[], real_tools(), |_| {}).await;
    assert!(played.reason().contains("cost cap"), "{}", played.reason());
}

/// A reply that cannot be used was paid for too.
#[tokio::test]
async fn tool_loop_counts_an_unusable_reply_in_the_cost_cap() {
    // $0.10 each on Sonnet.
    let cost = || Usage {
        model: Some("claude-sonnet-4-6".to_string()),
        cache_read_input_tokens: 333_334,
        ..Usage::default()
    };
    let config = |cap| ImplementerConfig {
        per_work_cost_cap_usd: Some(cap),
        ..ImplementerConfig::default()
    };
    // Six rounds are $0.60, the failed summary makes it $0.70.
    for (cap, calls, reason, error) in [
        (0.65, 6, "cost cap", unusable(cost())),
        (0.75, 7, "stop", unusable(cost())),
        (0.65, 6, "cost cap", refused(cost())),
        (0.75, 7, "stop", refused(cost())),
    ] {
        let model = (0..6)
            .fold(Model::default(), |model, n| {
                model.then_with(asks([bash(&format!("echo {n}"))]), cost())
            })
            .summary(Err(error))
            .then(asks([stop()]));
        let played = play_with(model, config(cap), &[], real_tools(), |_| {}).await;
        assert!(played.reason().contains(reason), "{cap}: {}", played.reason());
        assert_eq!(played.model.calls(), calls, "{cap}");
    }

    let one = |cap| {
        play_with(
            Model::default().fails(unusable(cost())),
            config(cap),
            &[],
            real_tools(),
            |_| {},
        )
    };
    let capped = one(0.05).await;
    assert!(capped.reason().contains("spent $0.10"), "{}", capped.reason());
    let error = one(0.15).await.result.unwrap_err();
    assert!(matches!(error, ImplementerError::Llm(_)), "{error:?}");
}

/// A script or a hook can commit a move that `bash` itself refuses.
#[tokio::test]
async fn tool_loop_refuses_a_move_out_of_a_place_beyond_the_scope() {
    let attempt = |scope: &'static [&'static str], rounds: Vec<Turn>| async move {
        let config = ImplementerConfig {
            max_iterations: u32::try_from(rounds.len()).unwrap(),
            ..ImplementerConfig::default()
        };
        play_with(Model::of(rounds), config, scope, real_tools(), |worktree| {
            std::fs::create_dir(worktree.join("src")).unwrap();
            run(worktree, &["mv", "README.md", "src/README.md"]);
            run(worktree, &["commit", "-q", "-m", "move"]);
        })
        .await
    };
    let outside = r#"["README.md"]"#;
    let proposed = attempt(&["src/"], vec![asks([propose()]), asks([stop()])]).await;
    let (told, is_error) = &proposed.model.results(2)[0];
    assert!(*is_error && told.contains(outside), "{told}");
    let forced = attempt(&["src/"], vec![asks([bash("true")])]).await;
    assert!(forced.reason().contains(outside), "{}", forced.reason());

    let both = attempt(&["src/", "README.md"], vec![asks([propose()])]).await;
    assert_eq!(both.bundle().paths, ["README.md", "src/README.md"]);
}

/// Git cannot be started with this message, which stands for a git that is not
/// there at all. A git that ran and failed goes back to the model.
#[tokio::test]
async fn tool_loop_ends_when_git_cannot_be_started() {
    let unusable_message = ("commit_changes", json!({ "message": "a\u{0}b" }));
    let played = play(
        Model::of([asks([write("a.txt"), unusable_message]), asks([stop()])]),
        &[],
    )
    .await;
    let error = played.result.as_ref().unwrap_err();
    assert!(
        matches!(error, ImplementerError::Dispatch(DispatchError::Io(_))),
        "{error:?}"
    );
    assert_eq!(played.model.calls(), 1);
}
