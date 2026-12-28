//! The plan's own words through the real daemon: the saved plan of a real run
//! -> scripted decomposer -> store -> implementer and reviewer of two Works.
//! Each agent answers whatever it is shown, and the test reads the prompts.

#![allow(clippy::unwrap_used)]

mod common;

use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use serde_json::{Value, json};
use tempfile::TempDir;
use tokio::time::sleep;

use decomposer::plan_items;
use ipc::MethodName;
use llm::{LlmClient, LlmError, Message, MessageContent, ToolCall, ToolSchema, Turn, Usage, asks};
use loopr::transport::{ClientTimeouts, IpcClient};

use common::harness::spawn_test_daemon_on;
use common::init_git_repo;

const PLAN: &str = include_str!("../../decomposer/tests/fixtures/whitespace-goal.md");
const WALKER: &str = "Phase 1: The walker";
const END_TO_END: &str = "Phase 2: End-to-end tests";
/// Every prompt of an earlier version, without a brief or items.
const OLD_PROMPT: &str = "OLD PROMPT";
const DIRECTOR_MODEL: &str = "claude-opus-5-6";

/// The number of the item on a line of the plan.
fn item_on(line: usize) -> usize {
    let items = plan_items(PLAN);
    items.iter().find(|i| i.lines.contains(&line)).unwrap().number
}

/// Phase 2 of the plan goes to the second Work and the rest to the first.
/// Line 223 goes to both, and the last item is background.
fn decomposition() -> Value {
    let last = plan_items(PLAN).len();
    let (phase_2, end) = (item_on(142), item_on(155));
    let (ci, tests) = (item_on(138), item_on(223));
    json!({
        "children": [{
            "title": WALKER,
            "content": "Build the walker.",
            "acceptance_criteria": ["walker.txt exists"],
            "files": ["walker.txt"],
            "plan_requirements": [
                {"items": [format!("1-{}", phase_2 - 1)]},
                {"items": [format!("{}-{}", end + 1, tests - 1), format!("{}-{}", tests + 1, last - 1)]},
                {"items": [tests.to_string()], "part": "the unit tests of the walker"},
            ],
            "plan_criteria": [ci.to_string()],
        }, {
            "title": END_TO_END,
            "content": "Build the tests.",
            "acceptance_criteria": ["tests.txt exists"],
            "files": ["tests.txt"],
            "plan_requirements": [
                {"items": [format!("{phase_2}-{end}")]},
                {"items": [tests.to_string()], "part": "the exit codes"},
            ],
        }],
        "background": [{"items": [last.to_string()], "reason": "there is no open question"}],
    })
}

/// One call of an implementer or a reviewer.
#[derive(Clone)]
struct Call {
    system: String,
    user: String,
}

/// Plays every role and keeps the prompts.
#[derive(Clone, Default)]
struct Agents {
    decomposer: Arc<Mutex<Vec<Call>>>,
    implementer: Arc<Mutex<Vec<Call>>>,
    reviewer: Arc<Mutex<Vec<Call>>>,
    director: Arc<Mutex<Vec<Call>>>,
}

impl Agents {
    /// The only prompt for the Work `title` in `calls`.
    fn prompt_for(calls: &Mutex<Vec<Call>>, title: &str) -> Call {
        let calls = calls.lock().unwrap();
        let mut found = calls.iter().filter(|c| is_about(&c.user, title));
        let call = found.next().unwrap_or_else(|| panic!("no prompt for {title}"));
        assert!(found.next().is_none(), "two attempts for {title}");
        call.clone()
    }
}

/// The other Work's prompt can name `title` as well, but not on such a line.
fn is_about(user: &str, title: &str) -> bool {
    user.contains(&format!("# Work: {title}\n")) || user.contains(&format!("## Work\n{title}\n"))
}

fn call(system: &str, messages: &[Message]) -> Call {
    let user = messages.first().and_then(|m| m.content.first());
    let Some(MessageContent::Text { text }) = user else {
        panic!("the first message has no text: {user:?}");
    };
    Call {
        system: system.to_string(),
        user: text.clone(),
    }
}

impl LlmClient for Agents {
    async fn complete_with_tool(
        &self,
        system: &str,
        user: &str,
        _tool: ToolSchema,
        _model: Option<&str>,
    ) -> Result<(ToolCall, Usage), LlmError> {
        self.decomposer.lock().unwrap().push(Call {
            system: system.to_string(),
            user: user.to_string(),
        });
        let call = ToolCall {
            tool_name: "submit_decomposition".to_string(),
            input: decomposition(),
        };
        Ok((call, Usage::default()))
    }

    async fn complete_free(
        &self,
        system: &str,
        messages: &[Message],
        model: Option<&str>,
    ) -> Result<(String, Usage), LlmError> {
        let reply = if model == Some(DIRECTOR_MODEL) {
            self.director.lock().unwrap().push(call(system, messages));
            match self.reviewer.lock().unwrap().len() {
                2 => json!([{"action": "need_help", "reason": "the test has what it needs"}]),
                _ => json!([{"action": "done", "summary": "nothing to do"}]),
            }
        } else {
            self.reviewer.lock().unwrap().push(call(system, messages));
            json!({"kind": "reject", "reason": "the test has what it needs"})
        };
        Ok((reply.to_string(), Usage::default()))
    }

    async fn converse(
        &self,
        system: &str,
        messages: &[Message],
        _tools: &[ToolSchema],
        _model: Option<&str>,
    ) -> Result<(Turn, Usage), LlmError> {
        let call = call(system, messages);
        let file = if is_about(&call.user, WALKER) { "walker.txt" } else { "tests.txt" };
        self.implementer.lock().unwrap().push(call);
        let turn = asks([
            ("write", json!({"path": file, "content": "built\n"})),
            ("propose_bundle", json!({"claims": ["built it"]})),
        ]);
        Ok((turn, Usage::default()))
    }

    fn model(&self) -> &str {
        "plays-every-role"
    }
}

fn rule_of(system: &str) -> &str {
    let rule = system.split("## What specifies this Work\n").nth(1).expect("the rule");
    rule.split("\n## ").next().unwrap()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn plan_text_reaches_both_agents_word_for_word() {
    let target = TempDir::new().unwrap();
    init_git_repo(target.path());
    // What `loopr init` of v0.7.24 left there, except for the researcher, whose
    // prompts have neither a brief nor items.
    for name in [
        "agents/director/system.pmt",
        "agents/director/user.pmt",
        "agents/implementer/system.pmt",
        "agents/implementer/user.pmt",
        "agents/reviewer/system.pmt",
        "agents/reviewer/user.pmt",
        "decompose/work/system.pmt",
        "decompose/work/user.pmt",
        "partials/tools-list.pmt",
    ] {
        let old_copy = target.path().join(".loopr/prompts").join(name);
        std::fs::create_dir_all(old_copy.parent().unwrap()).unwrap();
        std::fs::write(&old_copy, OLD_PROMPT).unwrap();
    }

    let agents = Agents::default();
    let daemon = spawn_test_daemon_on(target, agents.clone(), |_| {}).await.unwrap();
    let mut client = IpcClient::connect(daemon.handle().socket_path(), ClientTimeouts::default())
        .await
        .unwrap();
    client.handshake(None).await.unwrap();
    let (resp, _events) = client
        .request(MethodName::PlanCreate, json!({"goal": PLAN}))
        .await
        .unwrap();
    assert!(resp.error.is_none(), "plan.create errored: {:?}", resp.error);
    let start = Instant::now();
    while agents.reviewer.lock().unwrap().len() < 2 && start.elapsed() < Duration::from_secs(30) {
        sleep(Duration::from_millis(50)).await;
    }
    daemon.shutdown().await.unwrap();

    assert!(!agents.director.lock().unwrap().is_empty());
    let old_prompt = [
        &agents.decomposer,
        &agents.implementer,
        &agents.reviewer,
        &agents.director,
    ]
    .into_iter()
    .flat_map(|calls| calls.lock().unwrap().clone())
    .find(|call| call.system.contains(OLD_PROMPT) || call.user.contains(OLD_PROMPT));
    assert!(
        old_prompt.is_none(),
        "an old copy was read: {}",
        old_prompt.unwrap().user
    );
    let numbered = format!("[{}] - Never scan", item_on(38));
    assert!(agents.decomposer.lock().unwrap()[0].user.contains(&numbered));

    let rule = rule_of(&Agents::prompt_for(&agents.implementer, WALKER).system).to_string();
    assert!(
        rule.contains("Where the two conflict, \"From the Plan\" wins."),
        "{rule}"
    );
    let lines: Vec<&str> = PLAN.lines().collect();
    let tests = format!("- [{}] {}", item_on(223), lines[222].trim_start_matches("- "));

    for calls in [&agents.implementer, &agents.reviewer] {
        let walker = Agents::prompt_for(calls, WALKER);
        let end_to_end = Agents::prompt_for(calls, END_TO_END);
        assert_eq!(rule_of(&walker.system), rule);

        let (brief, rest) = walker.user.split_once("# Acceptance Criteria\n").unwrap();
        let subset = format!("- [{}] {}\n", item_on(38), lines[37].trim_start_matches("- "));
        assert!(subset.contains("Never scan or rewrite a file that today's walk skips (subset)"));
        let goals = brief.split("\nProblem Statement > Goals\n").nth(1).unwrap();
        assert!(goals.split("\n\n").next().unwrap().contains(&subset), "{brief}");
        let ci = format!("[{}] `otto ci` exits 0", item_on(138));
        assert!(rest.contains(&format!("{ci} (Proposed Solution > ")), "{rest}");
        assert!(!brief.contains(&ci), "{brief}");

        let own = |part, other| format!("{tests}\n  This Work's part: {part}. Also given to \"{other}\".\n");
        let of_walker = own("the unit tests of the walker", END_TO_END);
        let of_end_to_end = own("the exit codes", WALKER);
        assert!(brief.contains(&of_walker), "{brief}");
        assert!(end_to_end.user.contains(&of_end_to_end), "{}", end_to_end.user);
        assert!(!end_to_end.user.contains(&subset), "{}", end_to_end.user);
        assert!(!end_to_end.user.contains(&ci), "{}", end_to_end.user);
    }
}
