//! Asks the reviewer for one break per test of a round that has no answer yet,
//! runs them, and asks once more for the tests that have none after that.

use std::fmt::Write;

use context::{AssembledContext, dynamic_fence, one_line};
use domain::{BreakCheck, BreakOutcome, BreakResult};
use llm::{FatalReason, LlmClient, LlmError, ToolSchema};
use serde::Deserialize;
use serde::de::DeserializeOwned;
use serde_json::{Value, json};
use tracing::{debug, instrument, warn};

use super::added::NewTest;
use super::round::Round;
use super::rules::{self, Listed};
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
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
pub(super) struct Named {
    pub(super) test: String,
    pub(super) behaviour: String,
    #[serde(default)]
    pub(super) file: String,
    #[serde(default)]
    pub(super) old: String,
    #[serde(default)]
    pub(super) new: String,
    /// The test of an earlier version that `test` takes the place of.
    #[serde(default)]
    pub(super) replaces: String,
}

impl Named {
    /// The reviewer may leave the edit empty and say why in `behaviour`.
    fn has_edit(&self) -> bool {
        !self.old.is_empty()
    }
}

/// A break that the reviewer takes back.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
struct Withdrawal {
    test: String,
    reason: String,
}

#[derive(Debug, Default, PartialEq, Eq)]
struct Reply {
    breaks: Vec<Named>,
    withdrawn: Vec<Withdrawal>,
    rules: Listed,
}

/// The measured schemas, for tests and for rules, in one. What the round has
/// nothing for is not in it.
fn schema(replaces: bool, withdrawn: bool, rules: bool) -> ToolSchema {
    let strings = |fields: &[&str]| -> serde_json::Map<String, Value> {
        let properties = fields
            .iter()
            .map(|field| (field.to_string(), json!({ "type": "string" })));
        properties.collect()
    };
    let array = |required: &[&str], optional: &[&str]| {
        let properties = strings(&[required, optional].concat());
        json!({
            "type": "array",
            "items": { "type": "object", "required": required, "properties": properties },
        })
    };
    let optional: &[&str] = if replaces { &["replaces"] } else { &[] };
    let mut properties = serde_json::Map::new();
    properties.insert(
        "breaks".to_string(),
        array(&["test", "behaviour", "file", "old", "new"], optional),
    );
    if withdrawn {
        properties.insert("withdrawn".to_string(), array(&["test", "reason"], &[]));
    }
    let mut required = vec!["breaks"];
    let mut description = "Submit one break per added test.".to_string();
    if rules {
        properties.insert("rules".to_string(), array(&rules::FIELDS, &[]));
        required.push("rules");
        description.push_str(" Submit one entry per rule.");
    }
    ToolSchema {
        name: "submit_breaks".to_string(),
        description,
        input_schema: json!({ "type": "object", "required": required, "properties": properties }),
        strict: false,
    }
}

/// `needs_breaks`: a test is waiting for one, so that a reply without the list
/// is of no use.
fn read(mut input: Value, needs_breaks: bool) -> Result<Reply, String> {
    let breaks = read_list(&mut input, "breaks").and_then(|list| list.ok_or("it has no `breaks`".to_string()));
    Ok(Reply {
        breaks: if needs_breaks { breaks? } else { breaks.unwrap_or_default() },
        withdrawn: read_list(&mut input, "withdrawn")?.unwrap_or_default(),
        rules: input
            .get_mut("rules")
            .map(|list| rules::read(list.take()))
            .unwrap_or_default(),
    })
}

/// The model has been seen to send the array as a string.
fn read_list<T: DeserializeOwned>(input: &mut Value, field: &str) -> Result<Option<Vec<T>>, String> {
    let mut list = match input.get_mut(field) {
        Some(list) => list.take(),
        None => return Ok(None),
    };
    if let Value::String(text) = &list {
        list = serde_json::from_str(text).map_err(|e| format!("`{field}` is a string and not valid JSON: {e}"))?;
    }
    let list = serde_json::from_value(list).map_err(|e| format!("`{field}` does not fit the schema: {e}"))?;
    Ok(Some(list))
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

impl<'a, L: LlmClient> Asker<'a, L> {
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
    async fn ask(&mut self, tool: ToolSchema, addition: &str, needs_breaks: bool) -> Result<Reply, AskError> {
        let request = format!("{}{addition}", self.message);
        let mut message = request.clone();
        let mut calls = 0;
        let wants_rules = tool.input_schema["properties"].get("rules").is_some();
        loop {
            let sent = with_llm_retry(&RetryPolicy::default(), || {
                self.llm
                    .complete_with_tool(&self.system, &message, tool.clone(), Some(self.model))
            })
            .await;
            calls += 1;
            let problem = match sent {
                Ok((call, _)) => match read(call.input, needs_breaks) {
                    Ok(reply) => {
                        debug!(
                            calls,
                            breaks = reply.breaks.len(),
                            withdrawn = reply.withdrawn.len(),
                            rules = reply.rules.named.len(),
                            "breaks: list received"
                        );
                        return Ok(reply);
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
            if wants_rules {
                let fields = rules::FIELDS.map(|field| format!("`{field}`")).join(", ");
                let _ = writeln!(
                    message,
                    "Submit `rules` in the same way, each with the strings {fields}."
                );
            }
        }
    }
}

/// A test and what is known of it so far.
pub(super) struct Entry<'a> {
    /// `None` for a test that only the reviewer named.
    listed: Option<&'a NewTest>,
    /// How the reviewer sees it.
    pub(super) label: String,
    pub(super) result: Option<BreakResult>,
    /// What the next request says about it. `None` when it is settled.
    pub(super) open: Option<String>,
}

impl<'a> Entry<'a> {
    pub(super) fn listed(test: &'a NewTest) -> Self {
        Self {
            listed: Some(test),
            label: test.label(),
            result: None,
            open: Some("You named no break for it.".to_string()),
        }
    }

    pub(super) fn only_named(test: &str) -> Self {
        Self {
            listed: None,
            label: one_line(test.trim()),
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
            withdrawn: None,
            blocking: Some(false),
            checks: Vec::new(),
            output_tail: String::new(),
        }
    }

    pub(super) fn into_result(mut self) -> BreakResult {
        let result = self.result.take();
        result.unwrap_or_else(|| self.blank())
    }

    pub(super) async fn try_break(&mut self, named: Named, breaks: &mut Breaks<'_>) -> Result<(), BreaksError> {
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
pub(super) fn recorded(blank: BreakResult, brk: Break, trial: &Trial) -> BreakResult {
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

pub(super) fn unanswered(brk: &Break, trial: &Trial, why: &str) -> String {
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

/// Give every open test of `round` an answer. A first `Weak` is final: the
/// reviewer is asked again only for a test without a break, for one that gave no
/// answer, for a lost behaviour that no test took over, and in the same way for a
/// rule. The edits for the rules run last, or earlier when the open tests keep
/// their room.
///
/// A break that turns out to be an old green one is offered for withdrawal in the
/// next request, so there can be a third one for the breaks of the second.
///
/// A request that fails takes no weak result with it, and when no test waits for
/// it, it fails nothing: a rule never blocks.
#[instrument(level = "debug", skip_all, err)]
pub async fn break_tests<L: LlmClient>(
    asker: &mut Asker<'_, L>,
    breaks: &mut Breaks<'_>,
    round: &mut Round<'_>,
) -> Result<(), AskError> {
    let needs_breaks = round.count_open_tests() > 0 || !round.unlisted.is_empty();
    let tool = schema(!round.lost.is_empty(), round.offer(), round.has_open_rules());
    let reply = match asker.ask(tool, "", needs_breaks).await {
        Err(e) if !needs_breaks => {
            give_up(round, &e);
            return Ok(());
        }
        reply => reply?,
    };
    for Withdrawal { test, reason } in reply.withdrawn {
        round.withdraw(&test, &reason);
    }
    take(reply.breaks, breaks, round, !round.unlisted.is_empty()).await?;
    rules::take(reply.rules, &mut round.rules);
    let open_tests = round.count_open_tests();
    rules::prove(&mut round.rules, open_tests, breaks).await;

    for only_offers in [false, true] {
        let needs_breaks = !only_offers && round.count_open_tests() > 0;
        let asks_rules = !only_offers && round.has_open_rules();
        let offers = round.offer();
        if !(needs_breaks || asks_rules || offers) {
            break;
        }
        let tool = schema(needs_breaks && !round.lost.is_empty(), offers, asks_rules);
        let request = next_request(round, needs_breaks, asks_rules);
        match asker.ask(tool, &request, needs_breaks).await {
            Ok(again) => {
                for Withdrawal { test, reason } in again.withdrawn {
                    round.withdraw(&test, &reason);
                }
                if needs_breaks {
                    take(again.breaks, breaks, round, false).await?;
                }
                if asks_rules {
                    rules::take(again.rules, &mut round.rules);
                }
            }
            // The first list was usable, and an unclear break does not block.
            Err(e) if matches!(e, AskError::Unreadable { .. }) || !needs_breaks || round.has_weak() => {
                give_up(round, &e);
                break;
            }
            Err(e) => return Err(e),
        }
    }
    rules::prove(&mut round.rules, 0, breaks).await;
    Ok(())
}

fn give_up(round: &mut Round<'_>, error: &AskError) {
    warn!(error = %error, "breaks: no further list, what is open stays open");
    rules::give_up(&mut round.rules, &error.to_string());
}

/// Run what the reviewer named for the open tests, the first entry for each.
/// `admits_others`: a test that is not in the round joins it.
async fn take(
    named: Vec<Named>,
    breaks: &mut Breaks<'_>,
    round: &mut Round<'_>,
    admits_others: bool,
) -> Result<(), BreaksError> {
    let mut asked: Vec<bool> = round.entries.iter().map(|entry| entry.open.is_some()).collect();
    for named in named {
        let lost: Vec<Name<'_>> = round.lost.iter().map(|lost| lost.name()).collect();
        let replaced = match find(&lost, &named.replaces) {
            Match::One(at) if named.has_edit() => Some(at),
            _ => None,
        };
        let names: Vec<Name<'_>> = round
            .entries
            .iter()
            .zip(&asked)
            .map(|(e, asked)| e.name(*asked))
            .collect();
        let found = find(&names, &named.test);
        if let (Match::None, Some(lost)) = (&found, replaced)
            && !breaks.has_test(&named.test).await?
        {
            let test = one_line(named.test.trim());
            warn!(
                test,
                "breaks: ignored an entry for a lost behaviour, its test does not exist"
            );
            round.lost[lost].open = Some(format!("There is no test `{test}` in this version."));
            continue;
        }
        let at = match found {
            Match::One(at) if asked[at] => at,
            // The behaviour of the lost test is one more break for this one.
            Match::One(at) if replaced.is_some() => {
                let more = Entry {
                    result: None,
                    open: None,
                    label: round.entries[at].label.clone(),
                    listed: round.entries[at].listed,
                };
                round.entries.push(more);
                round.entries.len() - 1
            }
            Match::None if (replaced.is_some() || admits_others) && !named.test.trim().is_empty() => {
                round.entries.push(Entry::only_named(&named.test));
                round.entries.len() - 1
            }
            _ => {
                warn!(test = %named.test, "breaks: ignored a break for a test that needs none, or could be several");
                continue;
            }
        };
        asked.resize(round.entries.len(), false);
        asked[at] = false;
        if let Some(lost) = replaced {
            round.lost.remove(lost);
        }
        round.entries[at].try_break(named, breaks).await?;
    }
    Ok(())
}

fn next_request(round: &Round<'_>, needs_breaks: bool, asks_rules: bool) -> String {
    let mut text = String::new();
    if needs_breaks {
        text.push_str(
            "\n\n## Submit again, for these tests only\n\nThe harness ran your breaks. The tests below still \
             need one. Every other test is settled: an entry for it is ignored.\n",
        );
    } else {
        text.push_str("\n\n## Submit again\n\nEvery test is settled: submit an empty `breaks`.\n");
    }
    for entry in round.entries.iter().filter(|_| needs_breaks) {
        if let Some(open) = &entry.open {
            let _ = write!(text, "\ntest:\n{}{open}\n", dynamic_fence(&entry.label));
        }
    }
    for lost in round.lost.iter().filter(|_| needs_breaks) {
        let open = lost.open.as_deref();
        let open = open.unwrap_or("No entry with an edit has it in `replaces`.");
        let _ = write!(text, "\nold test:\n{}{open}\n", dynamic_fence(&lost.label));
    }
    let offers = round.on_offer();
    if !offers.is_empty() {
        text.push_str(
            "\n### Breaks that are still green\n\nThe author got the edit of each test below before, and had \
             another try. All checks still pass with it. That usually means that the test is still weak, and you \
             do nothing: the harness sends the change back. Withdraw a break only when no test could ever notice \
             it, because the code that it removes changes nothing anyone can observe. It is no reason that the \
             test does not reach this code. To withdraw one, add an entry to `withdrawn` with the line of its test \
             and the reason.\n",
        );
    }
    for offer in offers {
        let (test, behaviour) = (dynamic_fence(&offer.test), dynamic_fence(&offer.behaviour));
        let _ = write!(text, "\ntest:\n{test}behaviour:\n{behaviour}{}", offer.detail);
    }
    if asks_rules {
        text.push_str("\n### Rules\n\nThese rules still need an entry in `rules`. Every other rule is settled.\n");
    }
    for rule in round.rules.iter().filter(|_| asks_rules) {
        if let Some(open) = &rule.open {
            let _ = write!(text, "\nrule:\n{}{open}\n", dynamic_fence(&rule.line()));
        }
    }
    text
}

/// What a test can be found by.
#[derive(Clone, Copy)]
pub(super) struct Name<'a> {
    pub(super) label: &'a str,
    pub(super) test: &'a str,
    /// Of several with the same label, an open one is meant.
    pub(super) open: bool,
}

impl Entry<'_> {
    pub(super) fn name(&self, open: bool) -> Name<'_> {
        Name {
            label: &self.label,
            test: self.test(),
            open,
        }
    }
}

#[derive(Debug, PartialEq, Eq)]
pub(super) enum Match {
    One(usize),
    Several,
    None,
}

/// Which one the reviewer means: by its whole label, else by its name with the
/// modules or suites, else by its bare name.
pub(super) fn find(names: &[Name<'_>], test: &str) -> Match {
    let test = one_line(test.trim());
    let ends_with_name = |name: &Name<'_>| {
        test.strip_suffix(name.test)
            .is_some_and(|before| !before.ends_with(|c: char| c.is_alphanumeric() || c == '_'))
    };
    let has_bare_name = |name: &Name<'_>| {
        [naming::bare_name, naming::title]
            .iter()
            .any(|short| !test.is_empty() && short(&test) == short(name.test))
    };
    let ways: [&dyn Fn(&Name<'_>) -> bool; 3] = [&|name| name.label == test, &ends_with_name, &has_bare_name];
    for fits in ways {
        let found: Vec<usize> = (0..names.len()).filter(|at| fits(&names[*at])).collect();
        let Some(first) = found.first() else { continue };
        if found.iter().any(|at| names[*at].label != names[*first].label) {
            return Match::Several;
        }
        return Match::One(*found.iter().find(|at| names[**at].open).unwrap_or(first));
    }
    Match::None
}

#[cfg(test)]
mod tests;
