//! An attempt that asks for files, in a worktree and a store, with a script for both
//! models.

#![allow(clippy::unwrap_used)]

use std::path::Path;
use std::sync::Arc;

use context::{InlineContextBuilder, StateSummary};
use domain::{AcceptanceCriteria, Bundle, Plan, Work, WorkStatus};
use llm::{LlmError, Turn, Usage, asks};
use store::Store;
use telemetry::Trace;
use tempfile::TempDir;

use super::*;
use crate::attempt::AttemptFiles;
use crate::config::ImplementerConfig;
use crate::implementer::tests::model::{Model, fatal};
use crate::implementer::tests::{Tool, bash, fake_worktree, init_repo, propose, real_tools, run, run_capture, write};
use crate::implementer::{Deps, run_implementer};
use crate::reply::script::refused;

const DOC: &str = "# Shop\n\n## Non-Goals\n- `old/` stays as it is\n\n## Phases\n### Phase 1: Doors\n- Write a.txt\n";
const DIRECTOR: &str = "claude-opus-4-7";

pub(in crate::implementer) struct Played {
    pub dir: TempDir,
    pub model: Model,
    pub work: Work,
    pub result: Result<Bundle, ImplementerError>,
}

impl Played {
    /// The result of the tool in round `round`, which was no error.
    fn answer(&self, round: usize) -> String {
        let results = self.model.results(round + 1);
        let (text, is_error) = results.into_iter().next().unwrap();
        assert!(!is_error, "a decision is no error of the tool: {text}");
        text
    }

    pub fn requests(&self) -> Vec<(&str, FileAnswer, AnsweredBy, Option<u32>)> {
        let requests = self.work.file_requests.iter();
        requests
            .map(|r| (r.path.as_str(), r.answer, r.answered_by, r.call))
            .collect()
    }

    pub fn error(&self) -> (FailureCause, String) {
        let error = self.result.as_ref().unwrap_err();
        (error.cause(), error.to_string())
    }

    pub fn trace(&self, kind: &str) -> Vec<Value> {
        let trace = std::fs::read_to_string(self.dir.path().join("trace.jsonl")).unwrap();
        let lines = trace.lines().map(|line| serde_json::from_str::<Value>(line).unwrap());
        lines.filter(|line| line["kind"] == kind).collect()
    }
}

/// The store of the daemon, in which the operator can stop the attempt right before it saves
/// its Work.
struct Watched {
    store: Store,
    stops: bool,
}

impl AttemptStore for Watched {
    async fn persist(&self, bundle: Bundle) -> Result<domain::BundleId, crate::AttemptStoreError> {
        AttemptStore::persist(&self.store, bundle).await
    }

    async fn current_work(&self, id: &domain::WorkId) -> Result<Work, crate::AttemptStoreError> {
        self.store.current_work(id).await
    }

    async fn save_work(&self, work: Work, expected: i64) -> Result<i64, store::WorkUpdateError> {
        if self.stops {
            let mut now = self.store.works().get(&work.id).await.unwrap();
            let version = now.updated_at;
            now.status = WorkStatus::Blocked;
            now.blocked_cause = Some(FailureCause::OperatorAbort);
            let (role, kind) = (domain::Role::Reactor, domain::TargetKind::Override);
            self.store.works().update(now, version, role, kind).await.unwrap();
        }
        self.store.save_work(work, expected).await
    }
}

/// An attempt at a phase of [`DOC`], which may change `a.txt`.
pub(in crate::implementer) struct Attempted {
    pub model: Model,
    pub config: ImplementerConfig,
    pub others: Vec<Work>,
    pub is_a_phase: bool,
    /// The operator stops it when it saves its Work.
    pub is_stopped: bool,
}

impl Attempted {
    pub fn with(model: Model) -> Self {
        Self {
            model,
            config: ImplementerConfig::default(),
            others: Vec::new(),
            is_a_phase: true,
            is_stopped: false,
        }
    }
}

/// `prepare` changes the worktree and the Work before the attempt.
async fn play_with(model: Model, config: ImplementerConfig, prepare: impl FnOnce(&Path, &mut Work)) -> Played {
    let attempted = Attempted {
        config,
        ..Attempted::with(model)
    };
    run_attempt(attempted, prepare).await
}

pub(in crate::implementer) async fn run_attempt(
    attempted: Attempted,
    prepare: impl FnOnce(&Path, &mut Work),
) -> Played {
    let (dir, repo, _) = init_repo();
    // A request for a file is about one that is there: a new one needs none.
    std::fs::create_dir(repo.join("old")).unwrap();
    for there in ["b.txt", "c.txt", "big.txt", "old/x.txt"] {
        std::fs::write(repo.join(there), "before\n").unwrap();
    }
    std::fs::write(repo.join(".gitignore"), "*.log\n").unwrap();
    run(&repo, &["add", "-A"]);
    run(&repo, &["commit", "-q", "-m", "there", "--no-gpg-sign"]);
    let base = run_capture(&repo, &["rev-parse", "HEAD"]);
    let plan = Plan::new(DOC.to_string());
    let mut work = Work::new(plan.id.clone(), "Phase 1: Doors".to_string());
    (work.status, work.attempt_count) = (WorkStatus::InProgress, 1);
    work.files = vec!["a.txt".to_string()];
    work.plan_requirements = vec![2];
    work.acceptance_criteria = AcceptanceCriteria::from_texts(vec!["it is there".to_string()]);
    let worktree = fake_worktree(&repo, &base, work.id.clone());
    prepare(worktree.path(), &mut work);
    let store = Store::open(dir.path()).await.unwrap();
    store.plans().create(plan).await.unwrap();
    store.works().create(work.clone()).await.unwrap();
    let watched = Watched {
        store,
        stops: attempted.is_stopped,
    };
    let deps = Deps {
        llm: attempted.model,
        tools: real_tools(),
        store: &watched,
        context: InlineContextBuilder::new(),
        config: attempted.config,
        tool_schemas: tools::all_schemas(),
        state: StateSummary::default(),
        run_id: None,
        path_deny_patterns: vec![".env".to_string()],
        phase: attempted.is_a_phase.then(|| PhaseContext {
            director_model: DIRECTOR.to_string(),
            max_request_chars: 4_000,
            doc: DOC.to_string(),
            numbered: decomposer::numbered_plan(DOC),
            sentences: decomposer::doc_sentences(DOC),
            others: attempted.others,
        }),
    };
    let context = CallContext {
        role: Some("implementer".to_string()),
        work_id: Some(work.id.to_string()),
        trace: Some(Arc::new(Trace::new(dir.path().join("trace.jsonl")))),
        ..CallContext::default()
    };
    let mut files = AttemptFiles::begin(context.clone(), &worktree).await;
    let running = run_implementer(&mut work, &worktree, &deps, &mut files);
    let result = CallContext::scope(context, running).await;
    let model = deps.llm;
    let stored = watched.store.works().get(&work.id).await.unwrap();
    assert_eq!(stored.file_requests, work.file_requests, "both have the same");
    assert_eq!(stored.files, work.files);
    Played {
        dir,
        model,
        work,
        result,
    }
}

async fn play(model: Model) -> Played {
    play_with(model, ImplementerConfig::default(), |_, _| {}).await
}

pub(in crate::implementer) fn ask(paths: &[&str]) -> Tool {
    ask_because(paths, "the door needs it")
}

fn ask_because(paths: &[&str], reason: &str) -> Tool {
    let file = |path: &&str| json!({ "path": path, "reason": reason, "without_it": "it stays shut" });
    (TOOL, json!({ "files": paths.iter().map(file).collect::<Vec<_>>() }))
}

pub(in crate::implementer) fn stop() -> Turn {
    asks([("need_help", json!({ "reason": "stop" }))])
}

pub(in crate::implementer) fn entry(path: &str, answer: &str) -> Value {
    json!({
        "path": path, "answer": answer, "text": format!("my word on {path}"), "serves": {"task": 2},
        "sentences": [], "against": "",
    })
}

pub(in crate::implementer) fn say(entries: &[Value]) -> Result<(String, Usage), LlmError> {
    let usage = Usage {
        model: Some(DIRECTOR.to_string()),
        ..Usage::default()
    };
    Ok((json!({ "files": entries }).to_string(), usage))
}

fn cost_of_a_dime() -> Usage {
    // $0.10 on Sonnet, and more on Opus.
    Usage {
        cache_read_input_tokens: 333_334,
        ..Usage::default()
    }
}

/// One call of the Director with its own model and role, on this Work.
#[tokio::test]
async fn a_file_is_allowed_and_the_attempt_goes_on_with_it() {
    let model = Model::of([
        asks([
            write("a.txt"),
            bash("cat a.txt"),
            ask(&["b.txt", "c.txt"]),
            write("never.txt"),
        ]),
        asks([write("b.txt")]),
        asks([propose()]),
    ])
    .directs(say(&[entry("c.txt", "refuse"), entry("b.txt", "allow")]));
    let played = play(model).await;
    let bundle = played.result.as_ref().unwrap();
    assert_eq!(bundle.paths, ["a.txt", "b.txt"]);
    assert_eq!(
        bundle.model.as_deref(),
        Some("claude-sonnet-4-6"),
        "the Director wrote nothing of it"
    );
    assert!(
        bundle.recorded_runs.runs.is_empty(),
        "that run did not watch the new file"
    );
    assert_eq!(played.work.files, ["a.txt", "b.txt"]);
    assert_eq!(
        played.requests(),
        [
            ("b.txt", FileAnswer::Allow, AnsweredBy::Director, Some(1)),
            ("c.txt", FileAnswer::Refuse, AnsweredBy::Director, Some(1)),
        ]
    );
    assert_eq!(
        played.work.file_requests[0].serves.as_deref(),
        Some("task [2] Write a.txt")
    );

    let results = played.model.results(2);
    let told = &results[2].0;
    assert!(
        told.starts_with("- `b.txt`: allowed. my word on b.txt\n- `c.txt`: refused. my word on c.txt\n"),
        "{told}"
    );
    assert!(told.contains("are no evidence any more"), "{told}");
    assert!(
        results[3].0.contains("because `request_files` came before it"),
        "{results:?}"
    );
    assert!(results[3].1);

    let questions = played.model.questions();
    let [question] = &questions[..] else {
        panic!("{} calls", questions.len());
    };
    assert_eq!(question.model.as_deref(), Some(DIRECTOR));
    let context = &question.context;
    assert_eq!(context.role.as_deref(), Some("director"));
    assert_eq!(context.work_id, Some(played.work.id.to_string()));
    let text = &question.messages[0];
    assert!(text.contains("- task 2: Write a.txt\n"), "{text}");
    assert!(text.contains("+++ b/a.txt"), "the changes so far: {text}");

    let tools = played.trace("tool");
    let line = tools
        .iter()
        .find(|line| line["data"]["action"]["tool"] == TOOL)
        .unwrap();
    assert_eq!(
        (&line["data"]["result"], &line["role"]),
        (&json!("files_answered"), &json!("implementer"))
    );
    assert_eq!(line["data"]["output"]["requests"][0]["answer"], "allow");
}

/// The path is free, so the Director has nothing to say about it.
#[tokio::test]
async fn a_request_for_a_new_file_is_told_to_create_it() {
    let model = Model::of([
        asks([bash("echo x > left.txt")]),
        asks([ask(&["new.txt", "left.txt", "out.log"])]),
        stop(),
    ]);
    let played = play(model).await;
    assert_eq!(played.model.questions().len(), 0);
    let told = played.answer(2);
    for part in [
        "- `new.txt`: a new file needs no permission. Create it with `write`",
        "- `left.txt`: a command has made it, and it is in no commit yet, so it needs no permission. Remove it",
        "- `out.log`: refused. git ignores it",
    ] {
        assert!(told.contains(part), "{part}: {told}");
    }
    let refused = ("out.log", FileAnswer::Refuse, AnsweredBy::Code, Some(1));
    assert_eq!(played.requests(), [refused]);
}

/// The answer of code, of the store, and the one over the limit.
#[tokio::test]
async fn what_code_can_answer_makes_no_call() {
    let model = Model::of([
        asks([ask(&["a.txt", "../out.txt", "sub/", ".env"])]),
        asks([ask(&["b.txt"])]),
        asks([ask(&["b.txt"])]),
        asks([ask_because(&["b.txt"], "another reason")]),
        asks([ask(&["c.txt", "d/.env"])]),
        stop(),
    ])
    .directs(say(&[entry("b.txt", "refuse")]))
    .directs(say(&[entry("b.txt", "refuse")]));
    let config = ImplementerConfig {
        max_file_requests: 2,
        ..ImplementerConfig::default()
    };
    let played = play_with(model, config, |_, _| {}).await;
    assert_eq!(played.model.questions().len(), 2);
    let first = played.answer(1);
    assert!(
        first.starts_with("- `a.txt`: allowed already.\n- `../out.txt`: refused. parent-directory"),
        "{first}"
    );
    let again = played.answer(3);
    assert!(
        again.contains("- `b.txt`: refused before in this attempt, for the same reason. my word on b.txt"),
        "{again}"
    );
    let over = played.answer(5);
    assert!(
        over.contains("has used up its 2 requests to the Director") && over.contains("`need_help`"),
        "{over}"
    );
    use {AnsweredBy::*, FileAnswer::Refuse};
    assert_eq!(
        played.requests(),
        [
            ("../out.txt", Refuse, Code, Some(1)),
            ("sub/", Refuse, Code, Some(1)),
            (".env", Refuse, Code, Some(1)),
            ("b.txt", Refuse, Director, Some(2)),
            ("b.txt", Refuse, Director, Some(3)),
            ("d/.env", Refuse, Code, Some(4)),
            ("c.txt", Refuse, Code, Some(4)),
        ]
    );
}

/// Every attempt counts, and what code or the operator said does not.
#[tokio::test]
async fn the_limit_counts_calls_of_the_director_over_all_attempts() {
    let earlier = |attempt, call, answered_by| FileRequest {
        attempt,
        call,
        path: format!("{attempt}-{call:?}.txt"),
        reason: Some("r".to_string()),
        without_it: None,
        answer: FileAnswer::Refuse,
        answer_text: "no".to_string(),
        answered_by,
        answered_at: 1,
        serves: None,
        sentences: Vec::new(),
        against: None,
    };
    use AnsweredBy::*;
    let before = vec![
        earlier(1, Some(1), Code),
        earlier(1, Some(2), Director),
        // Two files of one call.
        earlier(1, Some(2), Director),
        earlier(1, None, Operator),
    ];
    let prepare = |_: &Path, work: &mut Work| {
        work.attempt_count = 2;
        work.file_requests = before.clone();
    };
    for (limit, asked) in [(2, 1), (1, 0)] {
        let model = Model::of([asks([ask(&["b.txt"])]), stop()]).directs(say(&[entry("b.txt", "refuse")]));
        let config = ImplementerConfig {
            max_file_requests: limit,
            ..ImplementerConfig::default()
        };
        let played = play_with(model, config, prepare).await;
        assert_eq!(played.model.questions().len(), asked, "{limit}");
        assert_eq!(played.requests().last().unwrap().3, Some(3), "the number of the call");
    }
}

#[tokio::test]
async fn the_third_identical_request_ends_the_attempt_as_before() {
    let same = || asks([ask(&["../out.txt"])]);
    let played = play(Model::of([same(), same(), same()])).await;
    let tool = TOOL.to_string();
    assert_eq!(played.error().0, FailureCause::ActionRepeated { tool });
}

/// Nothing of a file that code refuses reaches a model, also not beside one that it asks about.
#[tokio::test]
async fn the_director_sees_no_content_that_the_file_tools_refuse() {
    let model = Model::of([asks([ask(&["b.txt", "big.txt", "sub/.env", "link.txt"])]), stop()])
        .directs(say(&[entry("b.txt", "refuse"), entry("big.txt", "refuse")]));
    let played = play_with(model, ImplementerConfig::default(), |worktree, work| {
        work.files.push("sub/".to_string());
        std::fs::create_dir(worktree.join("sub")).unwrap();
        std::fs::write(worktree.join("sub/.env"), "KEY=hunter2").unwrap();
        std::fs::write(worktree.join("sub/ours.txt"), "ours\n").unwrap();
        std::fs::write(worktree.join("b.txt"), "the text of b\n").unwrap();
        std::fs::write(worktree.join("big.txt"), "x".repeat(10_000)).unwrap();
        std::fs::write(worktree.join("other.txt"), "not asked for\n").unwrap();
        std::os::unix::fs::symlink("sub/.env", worktree.join("link.txt")).unwrap();
    })
    .await;
    let questions = played.model.questions();
    let text = &questions[0].messages[0];
    for hidden in ["hunter2", "not asked for", "link.txt"] {
        assert!(!text.contains(hidden), "{hidden}: {text}");
    }
    assert!(text.contains("+ours\n"), "{text}");
    assert!(
        text.contains("What stands in it now:\n```\nthe text of b\n```\n"),
        "{text}"
    );
    assert!(text.contains("6000 of 10000 characters are missing here"), "{text}");
}

/// A decision is no failure: five rounds of failures would end the attempt.
#[tokio::test]
async fn six_refusals_in_a_row_do_not_end_the_attempt() {
    let paths = ["../1", "../2", "../3", "../4", "../5", "../6"];
    let rounds = paths.map(|path| asks([ask(&[path])]));
    let played = play(Model::of(rounds.into_iter().chain([stop()]))).await;
    assert_eq!(
        played.error(),
        (FailureCause::AskedForHelp, "escalation needed: stop".to_string())
    );
}

#[tokio::test]
async fn an_input_that_does_not_fit_is_an_error_of_the_tool() {
    let file = json!({ "path": "b.txt", "reason": "r", "without_it": "w" });
    let many: Vec<Value> = (0..11)
        .map(|n| json!({ "path": n.to_string(), "reason": "r", "without_it": "w" }))
        .collect();
    let with = |field: &str, value: Value| {
        let mut file = file.clone();
        file[field] = value;
        json!([file])
    };
    let cases = [
        (json!([]), "`files` has 0 entries"),
        (json!(many), "`files` has 11 entries"),
        (json!([file, file]), "\"b.txt\" is there twice"),
        (with("reason", json!(" ")), "`reason` of \"b.txt\" is empty"),
        (with("without_it", json!("")), "`without_it` of \"b.txt\" is empty"),
        (with("reason", json!("x".repeat(2_001))), "has 2001 characters"),
        (with("why", json!("x")), "unknown field"),
    ];
    for (files, why) in cases {
        let model = Model::of([asks([(TOOL, json!({ "files": files })), write("a.txt")]), stop()]);
        let played = play(model).await;
        let results = played.model.results(2);
        assert!(results[0].1 && results[0].0.contains(why), "{why}: {results:?}");
        assert!(results[0].0.contains(INVALID_INPUT));
        assert!(results[1].0.contains("did not run"), "{results:?}");
        assert!(played.work.file_requests.is_empty());
    }
}

/// Every way to be wrong, one after the other, and nothing of it is stored.
#[tokio::test]
async fn a_reply_that_does_not_count_is_asked_for_again() {
    let wrong_file = {
        let mut entry = entry("old/x.txt", "allow");
        entry["sentences"] = json!([{ "number": 1, "forbids": "yes", "why": "it names the folder" }]);
        entry
    };
    let model = Model::of([asks([ask(&["old/x.txt"])]), stop()])
        // It leaves the marked sentence unanswered.
        .directs(say(&[entry("old/x.txt", "allow")]))
        .directs(say(std::slice::from_ref(&wrong_file)))
        .directs(say(&[{
            let mut last = wrong_file;
            last["answer"] = json!("refuse");
            last
        }]));
    let played = play(model).await;
    assert_eq!(
        played.requests(),
        [("old/x.txt", FileAnswer::Refuse, AnsweredBy::Director, Some(1))]
    );
    assert_eq!(played.work.files, ["a.txt"]);
    let sentence = &played.work.file_requests[0].sentences[0];
    assert_eq!(
        (sentence.number, sentence.forbids, sentence.text.as_str()),
        (1, true, "`old/` stays as it is")
    );

    let questions = played.model.questions();
    let last: Vec<&str> = questions.iter().map(|q| q.messages.last().unwrap().as_str()).collect();
    assert!(
        last[0].contains("- [1] ANSWER THIS (Non-Goals): `old/` stays as it is\n"),
        "{}",
        last[0]
    );
    assert!(last[1].contains("`sentences` has no answer to [1]"), "{}", last[1]);
    assert!(last[2].contains("sentence [1] forbids the change"), "{}", last[2]);
    assert_eq!(questions[2].messages.len(), 5, "it sees its replies");
}

#[tokio::test]
async fn after_three_replies_or_a_failed_call_nothing_is_allowed() {
    let unusable = || Ok(("I allow it.".to_string(), Usage::default()));
    let cut = Err(LlmError::Truncated {
        text: json!({ "files": [entry("b.txt", "allow")] }).to_string(),
        limit: 20_000,
        usage: Usage::default(),
    });
    let start = || Model::of([asks([write("a.txt"), ask(&["b.txt"])])]);
    for (model, told, calls) in [
        (
            start().directs(unusable()).directs(cut).directs(unusable()),
            "no usable answer about files in 3 tries",
            3,
        ),
        (
            start().directs(Err(fatal("no credit"))),
            "the Director could not be asked for files",
            1,
        ),
        (
            start().directs(Err(refused(Usage::default()))),
            "the model refused to answer",
            1,
        ),
    ] {
        let played = play(model).await;
        let (cause, reason) = played.error();
        assert_eq!(cause, FailureCause::LlmError);
        assert!(reason.contains(told), "{reason}");
        assert_eq!(played.model.questions().len(), calls);
        assert!(played.work.file_requests.is_empty());
        assert_eq!(played.work.files, ["a.txt"]);
        let tools = played.trace("tool");
        assert_eq!(tools.last().unwrap()["data"]["result"], "error");
    }
}

#[tokio::test]
async fn a_question_for_the_operator_is_saved_and_ends_the_attempt() {
    let model = Model::of([asks([ask(&["b.txt", "c.txt"]), write("a.txt")])])
        .directs(say(&[entry("b.txt", "allow"), entry("c.txt", "ask")]));
    let played = play(model).await;
    let (cause, reason) = played.error();
    assert_eq!(cause, FailureCause::AskedForHelp);
    assert_eq!(reason, "escalation needed: `c.txt`: my word on c.txt");
    assert_eq!(
        played.work.files,
        ["a.txt", "b.txt"],
        "what the same answer allowed stays"
    );
    let tools = played.trace("tool");
    let [line] = &tools[..] else { panic!("{tools:?}") };
    assert_eq!(line["data"]["output"]["requests"][1]["answer"], "ask");
}

/// At the price of the Director's model.
#[tokio::test]
async fn the_question_counts_towards_the_cost_cap_of_the_work() {
    let attempt = |cap: f64| async move {
        let reply = say(&[entry("b.txt", "refuse")]).map(|(text, _)| (text, cost_of_a_dime()));
        let model = Model::of([asks([ask(&["b.txt"])]), stop()]).directs(reply);
        let config = ImplementerConfig {
            per_work_cost_cap_usd: Some(cap),
            ..ImplementerConfig::default()
        };
        play_with(model, config, |_, _| {}).await
    };
    let over = attempt(0.11).await;
    assert_eq!(over.error().0, FailureCause::CostCap);
    assert!(over.work.file_requests.is_empty(), "nothing is stored");
    assert_eq!(attempt(5.0).await.error().0, FailureCause::AskedForHelp);
}

/// The first message has the list from before the answer, and the answer itself is gone:
/// in the summary, or removed because there is none.
#[tokio::test]
async fn after_a_summary_the_model_reads_the_files_as_they_are_now() {
    let much = Usage {
        input_tokens: 5_000,
        model: Some("claude-sonnet-4-6".to_string()),
        ..Usage::default()
    };
    for (allowed, has_summary) in [(true, true), (true, false), (false, true)] {
        let answer = if allowed { "allow" } else { "refuse" };
        let rounds = (0..5).fold(
            Model::default()
                .then(asks([ask(&["b.txt"])]))
                .directs(say(&[entry("b.txt", answer)])),
            |model, n| model.then_with(asks([bash(&format!("echo {n}"))]), much.clone()),
        );
        let summary = if has_summary {
            Ok(("we asked for a file", Usage::default()))
        } else {
            Err(fatal("none"))
        };
        let model = rounds
            .summary(summary)
            .then(asks([write(if allowed { "b.txt" } else { "a.txt" })]))
            .then(asks([propose()]));
        let config = ImplementerConfig {
            compact_at_tokens: 1_000,
            ..ImplementerConfig::default()
        };
        let played = play_with(model, config, |_, _| {}).await;
        assert_eq!(played.model.summarized().len(), 1);
        let told = played.model.told(7);
        let list = "Allowed Files as they are now. An older list in this conversation lacks what was added \
                    since:\n- a.txt\n- b.txt";
        let has_list = told.iter().any(|text| text == list);
        assert_eq!(has_list, allowed, "{has_summary}: {told:?}");
        if allowed {
            assert_eq!(played.result.as_ref().unwrap().paths, ["b.txt"]);
        }
    }
}

#[test]
fn only_a_phase_is_offered_the_tool() {
    let names = |may_ask| -> Vec<String> {
        let schemas = super::super::request::schemas(&[], may_ask);
        schemas.into_iter().map(|schema| schema.name).collect()
    };
    assert_eq!(
        names(true),
        [TOOL, "commit_changes", "propose_bundle", "done", "need_help"]
    );
    assert!(!names(false).contains(&TOOL.to_string()));
}
