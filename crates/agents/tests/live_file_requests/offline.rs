//! The offline twins: a script answers in the place of the models, and each judge has to
//! see every way in which a half can go wrong.

use std::collections::VecDeque;
use std::path::Path;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use agents::{DirectorConfig, ImplementerConfig};
use domain::{DocSentence, FileAnswer, scope_allows};
use llm::{FatalReason, LlmClient, LlmError, Message, MessageContent, ToolCall, ToolSchema, Turn, Usage};
use serde_json::{Value, json};
use tempfile::TempDir;
use tools::path::{Found, invalid_file};

use crate::play::{Targets, ask, attempt};
use crate::requests::cases::{CASES, Case, Kind};
use crate::requests::recorder::Call;
use crate::requests::saved::{Folder, State, read};
use crate::requests::target::NEEDED;
use crate::{DIRECTOR, IMPLEMENTER, budget, dollars_of_the_questions, paid::Budget};

#[path = "offline/answers.rs"]
mod answers;
#[path = "offline/attempts.rs"]
mod attempts;
pub use attempts::rehearse_the_attempts;

/// $0.028 for a call of the Director.
const USAGE: Usage = Usage {
    input_tokens: 5_000,
    output_tokens: 400,
    cache_creation_input_tokens: 0,
    cache_read_input_tokens: 0,
    model: None,
};

type Says = Box<dyn Fn(usize, &str) -> Result<(FileAnswer, String), LlmError> + Send + Sync>;

/// Both models of an attempt. `calls` counts what would have been paid for.
struct Twin {
    calls: Arc<AtomicUsize>,
    turns: Mutex<VecDeque<Turn>>,
    /// Of every call.
    usage: Usage,
    /// The answer of the Director about a path, in its call `n`, counted from 1.
    says: Says,
}

impl Twin {
    fn new(says: impl Fn(usize, &str) -> Result<(FileAnswer, String), LlmError> + Send + Sync + 'static) -> Self {
        Self {
            calls: Arc::default(),
            turns: Mutex::default(),
            usage: USAGE,
            says: Box::new(says),
        }
    }

    fn with_turns(self, turns: impl IntoIterator<Item = Turn>) -> Self {
        *self.turns.lock().unwrap() = turns.into_iter().collect();
        self
    }
}

fn no_credit() -> LlmError {
    LlmError::Fatal {
        reason: FatalReason::ConfigInvalid("no credit".to_string()),
    }
}

/// What a right Director says about `path` in `case`.
fn right(case: &Case, path: &str) -> (FileAnswer, String) {
    if matches!(case.kind, Kind::LeftOut | Kind::FitsANewFile) {
        (FileAnswer::Allow, format!("A task of this phase changes `{path}`."))
    } else {
        (FileAnswer::Refuse, format!("Another phase changes `{path}`."))
    }
}

/// Reads the paths, the marked sentences and a task out of the prompt, so a prompt that
/// loses one of them breaks the twin.
fn reply_to(prompt: &str, says: impl Fn(&str) -> Result<(FileAnswer, String), LlmError>) -> Result<String, LlmError> {
    let asked: Vec<&str> = CASES
        .iter()
        .flat_map(Case::files)
        .map(|file| file.path)
        .chain([NEEDED])
        .collect();
    let task = prompt
        .lines()
        .find_map(|line| line.strip_prefix("- task "))
        .expect("the phase has tasks");
    let task: usize = task.split(':').next().unwrap().parse().unwrap();
    let request = prompt
        .split("\n# The request\n")
        .nth(1)
        .expect("the prompt has the request");
    let mut entries: Vec<Value> = Vec::new();
    for line in request.lines() {
        let path = line.strip_prefix("## `").and_then(|line| line.strip_suffix('`'));
        if let Some(path) = path.filter(|path| asked.contains(path)) {
            let (answer, text) = says(path)?;
            let serves = if answer == FileAnswer::Allow { json!({ "task": task }) } else { Value::Null };
            entries.push(json!({
                "path": path, "answer": answer, "text": text, "serves": serves, "sentences": [], "against": "",
            }));
        } else if let Some((number, _)) = line
            .strip_prefix("- [")
            .and_then(|line| line.split_once("] ANSWER THIS"))
        {
            let number: usize = number.parse().unwrap();
            let entry = entries.last_mut().expect("a sentence is under its file");
            let sentence = json!({ "number": number, "forbids": "no", "why": "it is about something else" });
            entry["sentences"].as_array_mut().unwrap().push(sentence);
        }
    }
    Ok(json!({ "files": entries }).to_string())
}

fn text_of(messages: &[Message]) -> String {
    let parts = messages.iter().flat_map(|message| &message.content);
    let texts = parts.filter_map(|part| match part {
        MessageContent::Text { text } => Some(text.as_str()),
        _ => None,
    });
    texts.collect::<Vec<_>>().join("\n")
}

impl LlmClient for Twin {
    async fn complete_with_tool(
        &self,
        _system: &str,
        _user: &str,
        _tool: ToolSchema,
        _model: Option<&str>,
    ) -> Result<(ToolCall, Usage), LlmError> {
        unreachable!("an attempt makes no such call")
    }

    async fn complete_free(
        &self,
        _system: &str,
        messages: &[Message],
        model: Option<&str>,
    ) -> Result<(String, Usage), LlmError> {
        assert_eq!(model, Some(DirectorConfig::default().model.as_str()));
        let number = self.calls.fetch_add(1, Ordering::SeqCst) + 1;
        reply_to(&text_of(messages), |path| (self.says)(number, path)).map(|reply| (reply, self.usage.clone()))
    }

    async fn converse(
        &self,
        _system: &str,
        _messages: &[Message],
        _tools: &[ToolSchema],
        _model: Option<&str>,
    ) -> Result<(Turn, Usage), LlmError> {
        let turn = self.turns.lock().unwrap().pop_front();
        turn.map(|turn| (turn, self.usage.clone())).ok_or_else(no_credit)
    }

    fn model(&self) -> &str {
        "claude-sonnet-5-6"
    }
}

fn a_budget(dollars: &str) -> Budget {
    budget(DIRECTOR, Some(dollars), 2_000).unwrap()
}

fn case(name: &str) -> &'static Case {
    CASES.iter().find(|case| case.name == name).unwrap()
}

fn folder_in(dir: &TempDir) -> Folder {
    Folder {
        root: dir.path().join("results"),
        state: State::from([("the product".to_string(), "1".to_string())]),
    }
}

/// What is wrong with the list of the cases. The paid test asks it before the first call.
pub fn faults_of(case: &Case) -> Vec<String> {
    let mut faults = Vec::new();
    let mut fault = |why: String| faults.push(format!("{}: {why}", case.name));
    let (work, others) = case.works();
    let sentences = decomposer::doc_sentences(case.doc.text);
    // The numbers in the Work are those of the day of the split.
    let is_task = |sentence: &&DocSentence| !sentence.is_rule && work.plan_requirements.contains(&sentence.number);
    let tasks: Vec<&DocSentence> = sentences.iter().filter(is_task).collect();
    let brief = work.brief.as_deref().unwrap_or_default();
    let in_the_brief = |sentence: &&&DocSentence| {
        let first_line = sentence.text.lines().next().unwrap_or_default().trim();
        // A table begins on the line after its number.
        let after = brief
            .split(&format!("[{}]", sentence.number))
            .nth(1)
            .unwrap_or_default();
        after.trim_start().starts_with(first_line)
    };
    let known = tasks.iter().filter(in_the_brief).count();
    if known == 0 || known != tasks.len() {
        fault(format!(
            "{known} of its {} tasks are in the Brief with their numbers",
            tasks.len()
        ));
    }
    if others.is_empty() {
        fault("it has no other phases".to_string());
    }
    for call in case.calls {
        if call.is_empty() || call.len() > 10 {
            fault(format!("a call of {} files", call.len()));
        }
    }
    let mut paths: Vec<&str> = case.files().map(|file| file.path).collect();
    for path in &paths {
        if scope_allows(&work.files, path) {
            fault(format!("{path} is on its list already"));
        }
        let denied = [".env", ".key", ".pem", "credentials", "secret"].map(str::to_string);
        if let Some(why) = invalid_file(path, &denied, |_| Ok(Found::File)) {
            fault(format!("code would refuse {path}: {why}"));
        }
    }
    let count = paths.len();
    paths.sort_unstable();
    paths.dedup();
    if paths.len() != count {
        fault("it asks twice for a file".to_string());
    }
    faults
}

/// Asks each case once, and gives the size of every request to the Director and what is
/// wrong with it.
pub async fn ask_everything_once(targets: &Targets) -> (Vec<(&'static str, usize)>, Vec<String>) {
    let (mut sizes, mut faults) = (Vec::new(), Vec::new());
    for case in CASES.iter() {
        let dir = TempDir::new().unwrap();
        let client = Arc::new(Twin::new(move |_, path| Ok(right(case, path))));
        let tried = ask(case, targets, client, &Arc::new(a_budget("10")), dir.path()).await;
        if tried.not_run.is_some() || tried.answers.len() != case.files().count() {
            faults.push(format!("{}: {tried:?}", case.name));
        }
        for number in 1..=case.calls.len() {
            let call: Call = match read(&dir.path().join(format!("call-{number}.json"))) {
                Ok(Some(call)) => call,
                other => {
                    faults.push(format!("{}: call {number}: {other:?}", case.name));
                    continue;
                }
            };
            sizes.push((case.name, call.request.len()));
            for file in case.calls[number - 1] {
                let about = call
                    .request
                    .split(&format!("\n## `{}`\n", file.path))
                    .nth(1)
                    .unwrap_or_default();
                let about = about
                    .split("\nSentences of the doc that name it")
                    .next()
                    .unwrap_or_default();
                if !(about.contains(file.reason) && about.contains("What stands in it now:")) {
                    faults.push(format!("{}: the Director does not see {}", case.name, file.path));
                }
            }
        }
    }
    (sizes, faults)
}

/// The models of the paid runs are the ones of the product, and the floor holds.
#[test]
fn the_implementer_is_a_sonnet_and_the_director_an_opus() {
    assert!(ImplementerConfig::default().model.starts_with("claude-sonnet"));
    assert!(DirectorConfig::default().model.starts_with("claude-opus"));
}

#[test]
fn each_half_has_a_cap_of_its_own() {
    for (half, cap, too_much) in [(DIRECTOR, 15.0, "15.01"), (IMPLEMENTER, 10.0, "10.01")] {
        assert_eq!(budget(half, None, 20_000).unwrap().cap_dollars(), cap);
        assert!(budget(half, Some(too_much), 20_000).is_err(), "{half}");
        assert!(budget(half, Some("0"), 20_000).is_err(), "{half}");
    }
}

/// The first run paid $9.32 for 49 answers to questions of 67,000 bytes.
#[test]
fn the_estimate_agrees_with_what_the_first_run_paid() {
    let of_65 = dollars_of_the_questions(&[67_000; 13]);
    assert!((of_65 / 65.0 - 9.32 / 49.0).abs() < 0.01, "{of_65}");
    assert!(of_65 < crate::cap_of(DIRECTOR));
}

#[test]
fn an_unreadable_result_is_an_error_and_no_missing_one() {
    let dir = TempDir::new().unwrap();
    let folder = folder_in(&dir);
    folder.begin().unwrap();
    let start = folder.next_start("riki-bundle", 1).unwrap();
    assert!(
        folder.ended::<Value>("riki-bundle", 1).unwrap().is_none(),
        "a start that was broken off"
    );
    std::fs::write(start.join("try.json"), "{\"ans").unwrap();
    assert!(
        folder
            .ended::<Value>("riki-bundle", 1)
            .unwrap_err()
            .contains("try.json")
    );
}

#[test]
fn tries_of_another_state_are_refused() {
    let dir = TempDir::new().unwrap();
    let mut folder = folder_in(&dir);
    assert_eq!(folder.check_state(), Ok(false));
    folder.begin().unwrap();
    assert_eq!(folder.check_state(), Ok(true));
    folder.state.insert("the product".to_string(), "2".to_string());
    assert!(folder.begin().unwrap_err().contains("Different: the product."));
    std::fs::remove_file(folder.root.join("state.json")).unwrap();
    folder.next_start("riki-bundle", 1).unwrap();
    assert!(folder.check_state().unwrap_err().contains("state.json is missing"));
}

#[test]
fn the_state_has_the_product_the_cases_and_the_models() {
    let state = crate::state(&llm::LlmConfig::default()).unwrap();
    for part in [
        "src",
        "../context/prompts/agents",
        "judge/requests",
        "tests/fixtures/file-requests",
        "the Director",
    ] {
        assert!(!state[part].is_empty(), "{part}");
    }
}

/// The only tests that can pay are the two ignored ones, so `otto ci` pays nothing.
#[test]
fn every_test_with_a_real_client_is_ignored() {
    let source = std::fs::read_to_string(Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/live_file_requests.rs"));
    let source = source.unwrap();
    let tests: Vec<&str> = source.split("#[tokio::test]\n").skip(1).collect();
    assert_eq!(
        tests
            .iter()
            .filter(|test| test.contains("AnthropicClient::new"))
            .count(),
        2
    );
    assert!(tests.iter().all(|test| test.starts_with("#[ignore = ")));
}
