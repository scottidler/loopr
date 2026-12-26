//! Asks the reviewer for one break per new test, runs them, and asks once more
//! for the tests that have no answer after that.

use std::fmt::Write;

use context::{AssembledContext, dynamic_fence, one_line};
use domain::{BreakCheck, BreakOutcome, BreakResult};
use llm::{FatalReason, LlmClient, LlmError, ToolSchema};
use serde::Deserialize;
use serde_json::{Value, json};
use tracing::{debug, instrument, warn};

use super::added::{NewTest, NewTests};
use super::{Break, Breaks, BreaksError, Outcome, Trial, naming};
use crate::check::CheckOutcome;
use crate::config::ReviewerConfig;
use crate::reply::cut_off;
use crate::retry::{RetryPolicy, with_llm_retry};
use crate::reviewer::{CHECK_EXCERPT_CAP, tail_capped};

/// Bytes of output that go back to the reviewer with one break. The Review
/// keeps more.
const SHOWN_OUTPUT_CAP: usize = 2048;

#[derive(Debug, thiserror::Error)]
pub enum AskError {
    #[error("no usable list of breaks after {calls} replies: {problem}")]
    Unreadable { calls: u32, problem: String },
    #[error("llm error: {0}")]
    Llm(#[from] LlmError),
    #[error(transparent)]
    Breaks(#[from] BreaksError),
}

/// One entry of the reviewer's list.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
struct Named {
    test: String,
    behaviour: String,
    #[serde(default)]
    file: String,
    #[serde(default)]
    old: String,
    #[serde(default)]
    new: String,
}

impl Named {
    /// The reviewer may leave the edit empty and say why in `behaviour`.
    fn has_edit(&self) -> bool {
        !self.old.is_empty()
    }
}

fn schema() -> ToolSchema {
    let fields = ["test", "behaviour", "file", "old", "new"];
    let properties: serde_json::Map<String, Value> = fields
        .iter()
        .map(|field| (field.to_string(), json!({ "type": "string" })))
        .collect();
    ToolSchema {
        name: "submit_breaks".to_string(),
        description: "Submit one break per added test.".to_string(),
        input_schema: json!({
            "type": "object",
            "required": ["breaks"],
            "properties": {
                "breaks": {
                    "type": "array",
                    "items": { "type": "object", "required": fields, "properties": properties },
                },
            },
        }),
    }
}

/// The model has been seen to send the array as a string.
fn read(mut input: Value) -> Result<Vec<Named>, String> {
    let mut breaks = match input.get_mut("breaks") {
        Some(breaks) => breaks.take(),
        None => return Err("it has no `breaks`".to_string()),
    };
    if let Value::String(text) = &breaks {
        breaks = serde_json::from_str(text).map_err(|e| format!("`breaks` is a string and not valid JSON: {e}"))?;
    }
    serde_json::from_value(breaks).map_err(|e| format!("`breaks` does not fit the schema: {e}"))
}

/// The calls for the breaks of one review.
pub struct Asker<'a, L> {
    llm: &'a L,
    model: &'a str,
    system: String,
    message: String,
    /// For replies that cannot be read, over all calls of the review.
    requeries_left: u32,
}

impl<'a, L: LlmClient + Sync> Asker<'a, L> {
    pub fn new(llm: &'a L, config: &'a ReviewerConfig, request: AssembledContext) -> Self {
        Self {
            llm,
            model: &config.model,
            message: request.first_user_text().unwrap_or_default().to_string(),
            system: request.system_prompt,
            requeries_left: config.max_requeries,
        }
    }

    /// One readable reply to the request with `addition` at its end.
    async fn ask(&mut self, addition: &str) -> Result<Vec<Named>, AskError> {
        let request = format!("{}{addition}", self.message);
        let mut message = request.clone();
        let mut calls = 0;
        loop {
            let sent = with_llm_retry(&RetryPolicy::default(), || {
                self.llm
                    .complete_with_tool(&self.system, &message, schema(), Some(self.model))
            })
            .await;
            calls += 1;
            let problem = match sent {
                Ok((call, _)) => match read(call.input) {
                    Ok(named) => {
                        debug!(calls, breaks = named.len(), "breaks: list received");
                        return Ok(named);
                    }
                    Err(problem) => format!("it could not be read: {problem}"),
                },
                Err(LlmError::Truncated { limit, .. }) => {
                    format!("{}. Keep `behaviour`, `old` and `new` short", cut_off(limit))
                }
                Err(LlmError::Fatal {
                    reason: FatalReason::SchemaValidation { message, .. },
                }) => format!("it could not be read: {message}"),
                Err(e) => return Err(e.into()),
            };
            warn!(calls, problem = %problem, "breaks: reply not usable");
            if self.requeries_left == 0 {
                return Err(AskError::Unreadable { calls, problem });
            }
            self.requeries_left -= 1;
            message = format!(
                "{request}\n\n## Submit again\n\nA reply to this message was not usable: {problem}. Submit \
                 `breaks` as an array of objects, each with the strings `test`, `behaviour`, `file`, `old` and \
                 `new`.\n"
            );
        }
    }
}

/// A test and what is known of it so far.
struct Entry<'a> {
    /// `None` for a test that only the reviewer named.
    listed: Option<&'a NewTest>,
    /// How the reviewer sees it.
    label: String,
    result: Option<BreakResult>,
    /// What the second request says about it. `None` when it is settled.
    open: Option<String>,
}

impl<'a> Entry<'a> {
    fn listed(test: &'a NewTest) -> Self {
        Self {
            listed: Some(test),
            label: test.label(),
            result: None,
            open: Some("You named no break for it.".to_string()),
        }
    }

    fn only_named(named: &Named) -> Self {
        Self {
            listed: None,
            label: one_line(named.test.trim()),
            result: None,
            open: Some(String::new()),
        }
    }

    /// The name for the output of the checks.
    fn test(&self) -> &str {
        self.listed.map_or(&self.label, |test| &test.name)
    }

    fn blank(&self) -> BreakResult {
        BreakResult {
            test: self.test().to_string(),
            test_file: self.listed.map(|test| test.file.clone()),
            behaviour: String::new(),
            file: String::new(),
            old: String::new(),
            new: String::new(),
            outcome: BreakOutcome::Unclear,
            reason: Some("the reviewer named no break".to_string()),
            checks: Vec::new(),
            output_tail: String::new(),
        }
    }

    async fn try_break(&mut self, named: Named, breaks: &mut Breaks<'_>) -> Result<(), BreaksError> {
        if !named.has_edit() {
            // A break that ran says more than this.
            if self.result.is_none() {
                self.open = Some(format!(
                    "You named no edit for it, and said:\n{}",
                    dynamic_fence(&named.behaviour)
                ));
                self.result = Some(BreakResult {
                    behaviour: named.behaviour,
                    reason: Some("the reviewer named no edit, and says why in `behaviour`".to_string()),
                    ..self.blank()
                });
            }
            return Ok(());
        }
        let brk = Break {
            test: self.test().to_string(),
            file: named.file,
            old: named.old,
            new: named.new,
        };
        let trial = breaks.run(&brk).await?;
        self.open = match &trial.outcome {
            Outcome::Unclear(why) if why.is_about_the_break() => Some(unanswered(&brk, &trial, &why.to_string())),
            _ => None,
        };
        self.result = Some(BreakResult {
            behaviour: named.behaviour,
            ..recorded(self.blank(), brk, &trial)
        });
        Ok(())
    }
}

/// `blank` with what came of `brk`.
fn recorded(blank: BreakResult, brk: Break, trial: &Trial) -> BreakResult {
    let (outcome, reason) = match &trial.outcome {
        Outcome::Caught => (BreakOutcome::Caught, None),
        Outcome::Weak => (BreakOutcome::Weak, None),
        Outcome::Unclear(why) => (BreakOutcome::Unclear, Some(why.to_string())),
    };
    let checks = trial.checks.iter().map(|check| BreakCheck {
        command: check.command.clone(),
        exit_code: check.environment_error.is_none().then_some(check.exit_code),
    });
    BreakResult {
        file: brk.file,
        old: brk.old,
        new: brk.new,
        outcome,
        reason,
        checks: checks.collect(),
        output_tail: output_tail(&trial.checks, CHECK_EXCERPT_CAP),
        ..blank
    }
}

/// Of the first check that was not green, or of the last one.
fn output_tail(checks: &[CheckOutcome], cap: usize) -> String {
    let failed = checks.iter().find(|c| c.is_red() || c.environment_error.is_some());
    failed
        .or(checks.last())
        .map_or_else(String::new, |check| tail_capped(&check.combined_output, cap))
}

fn unanswered(brk: &Break, trial: &Trial, why: &str) -> String {
    let mut text = format!(
        "Your break in `{}` gave no answer: {why}.\nold:\n{}new:\n{}",
        one_line(&brk.file),
        dynamic_fence(&brk.old),
        dynamic_fence(&brk.new)
    );
    let output = output_tail(&trial.checks, SHOWN_OUTPUT_CAP);
    if !output.is_empty() {
        let _ = write!(text, "output:\n{}", dynamic_fence(&output));
    }
    text
}

/// One result per test of `tests`, in their order, then those for tests that
/// only the reviewer named. A first `Weak` is final: the reviewer is asked
/// again only for a test without a break and for one that gave no answer.
#[instrument(level = "debug", skip_all, fields(tests = tests.tests.len(), unlisted = tests.unlisted.len()), err)]
pub async fn break_tests<L: LlmClient + Sync>(
    asker: &mut Asker<'_, L>,
    breaks: &mut Breaks<'_>,
    tests: &NewTests,
) -> Result<Vec<BreakResult>, AskError> {
    let mut entries: Vec<Entry<'_>> = tests.tests.iter().map(Entry::listed).collect();
    let mut tried = vec![false; entries.len()];
    for named in asker.ask("").await? {
        let at = match find(&entries, &named.test) {
            Match::One(at) => at,
            Match::None if !tests.unlisted.is_empty() => {
                entries.push(Entry::only_named(&named));
                tried.push(false);
                entries.len() - 1
            }
            _ => {
                warn!(test = %named.test, "breaks: ignored a break for a test that is not new, or could be several");
                continue;
            }
        };
        if !std::mem::replace(&mut tried[at], true) {
            entries[at].try_break(named, breaks).await?;
        }
    }

    if entries.iter().any(|entry| entry.open.is_some()) {
        let again = match asker.ask(&second_request(&entries)).await {
            Ok(again) => again,
            // The first list was usable, and an unclear break does not block.
            Err(AskError::Unreadable { calls, problem }) => {
                warn!(calls, problem = %problem, "breaks: no second list, what is unclear stays unclear");
                Vec::new()
            }
            Err(e) => return Err(e),
        };
        let mut wanted: Vec<bool> = entries.iter().map(|entry| entry.open.is_some()).collect();
        for named in again {
            if let Match::One(at) = find(&entries, &named.test)
                && std::mem::take(&mut wanted[at])
            {
                entries[at].try_break(named, breaks).await?;
            }
        }
    }

    let results = entries.into_iter().map(|mut entry| {
        let result = entry.result.take();
        result.unwrap_or_else(|| entry.blank())
    });
    Ok(results.collect())
}

fn second_request(entries: &[Entry<'_>]) -> String {
    let mut text = "\n\n## Submit again, for these tests only\n\nThe harness ran your breaks. The tests below still \
                    need one. Every other test is settled: an entry for it is ignored.\n"
        .to_string();
    for entry in entries {
        if let Some(open) = &entry.open {
            let _ = write!(text, "\ntest:\n{}{open}\n", dynamic_fence(&entry.label));
        }
    }
    text
}

#[derive(Debug, PartialEq, Eq)]
enum Match {
    One(usize),
    Several,
    None,
}

/// Which entry the reviewer means: by its whole label, else by its name with
/// the modules or suites, else by its bare name.
fn find(entries: &[Entry<'_>], test: &str) -> Match {
    let test = one_line(test.trim());
    let ends_with_name = |entry: &Entry<'_>| {
        test.strip_suffix(entry.test())
            .is_some_and(|before| !before.ends_with(|c: char| c.is_alphanumeric() || c == '_'))
    };
    let has_bare_name = |entry: &Entry<'_>| {
        [naming::bare_name, naming::title]
            .iter()
            .any(|short| !test.is_empty() && short(&test) == short(entry.test()))
    };
    let ways: [&dyn Fn(&Entry<'_>) -> bool; 3] = [&|entry| entry.label == test, &ends_with_name, &has_bare_name];
    for fits in ways {
        let mut found = entries.iter().enumerate().filter(|(_, entry)| fits(entry));
        match (found.next(), found.next()) {
            (Some((at, _)), None) => return Match::One(at),
            (Some(_), Some(_)) => return Match::Several,
            (None, _) => {}
        }
    }
    Match::None
}

#[cfg(test)]
mod tests;
