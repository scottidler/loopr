//! `request_files`: the running attempt asks for files that are not on its list. Code
//! answers what needs no judgment, and one call of the Director's model the rest.

mod answer;

use std::collections::BTreeSet;
use std::time::Instant;

use context::{AskedFile, ContextBuilder, FilesRequest, one_line};
use domain::{AnsweredBy, FailureCause, FileAnswer, FileRequest, now_millis, scope_allows};
use llm::{CallContext, LlmClient};
use serde::Deserialize;
use serde_json::{Value, json};
use tools::path::is_denied_by;
use tracing::{info, warn};

use super::create::{Unlisted, why_the_director_decides};
use super::phase::PhaseContext;
use super::request::INVALID_INPUT;
use super::rounds::Attempt;
use super::{AttemptStore, ImplementerError};
use crate::action::AgentAction;
use crate::changes::Snapshot;
use crate::changes::patch::Patch;
use crate::conversation::ResultText;
use crate::dispatch::ToolExecutor;
use crate::reply::{self, Reply};
use answer::Asked;

pub(super) const TOOL: &str = "request_files";

/// Files of one request.
pub(super) const MAX_FILES: usize = 10;

/// Characters of each reason. Others read them in their prompts.
const MAX_REASON_CHARS: usize = 2_000;

/// How often the Director is asked when its reply cannot be used.
const TRIES: usize = 3;

/// A larger file is not read.
const MAX_FILE_BYTES: u64 = 8 * 1024 * 1024;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Input {
    files: Vec<Wanted>,
}

/// One entry of the tool.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
struct Wanted {
    path: String,
    reason: String,
    without_it: String,
}

impl Wanted {
    fn answered(self, attempt: u32, call: u32, answer: FileAnswer, answer_text: String) -> FileRequest {
        FileRequest {
            attempt,
            call: Some(call),
            path: self.path,
            reason: Some(self.reason),
            without_it: Some(self.without_it),
            answer,
            answer_text,
            answered_by: AnsweredBy::Code,
            answered_at: now_millis(),
            serves: None,
            sentences: Vec::new(),
            against: None,
        }
    }
}

fn read(input: &Value) -> Result<Vec<Wanted>, String> {
    let Input { files } = serde_json::from_value(input.clone()).map_err(|e| format!("it does not fit: {e}"))?;
    if files.is_empty() || files.len() > MAX_FILES {
        return Err(format!(
            "`files` has {} entries, and it takes 1 to {MAX_FILES}",
            files.len()
        ));
    }
    let mut paths = BTreeSet::new();
    for Wanted {
        path,
        reason,
        without_it,
    } in &files
    {
        if !paths.insert(path) {
            return Err(format!("{path:?} is there twice"));
        }
        for (field, text) in [("reason", reason), ("without_it", without_it)] {
            let chars = text.trim().chars().count();
            if chars == 0 {
                return Err(format!("`{field}` of {path:?} is empty"));
            }
            if chars > MAX_REASON_CHARS {
                return Err(format!(
                    "`{field}` of {path:?} has {chars} characters, and it takes {MAX_REASON_CHARS}"
                ));
            }
        }
    }
    let trimmed = files.into_iter().map(|file| Wanted {
        reason: file.reason.trim().to_string(),
        without_it: file.without_it.trim().to_string(),
        ..file
    });
    Ok(trimmed.collect())
}

impl<L, T, S, C> Attempt<'_, L, T, S, C>
where
    L: LlmClient,
    T: ToolExecutor,
    S: AttemptStore,
    C: ContextBuilder,
{
    /// Answer one call of the tool. Every decision is a normal result, because the attempt
    /// goes on with it: only an input that cannot be read is an error of the tool.
    pub(super) async fn request_files(
        &mut self,
        phase: &PhaseContext,
        action: &AgentAction,
        input: &Value,
    ) -> Result<ResultText, ImplementerError> {
        let started = Instant::now();
        let wanted = match read(input) {
            Ok(wanted) => wanted,
            Err(why) => {
                let refusal = format!("`{TOOL}` did not run, {INVALID_INPUT}: {why}");
                self.files.refused(action, &refusal);
                return Ok(ResultText::error(refusal));
            }
        };
        let (attempt, before) = (self.work.attempt_count, self.work.file_requests.len());
        let answered = self.answer(phase, &wanted).await;
        // What is saved is on the Work, also when the attempt ends with a question.
        let saved: Vec<FileRequest> = self.work.file_requests.iter().skip(before).cloned().collect();
        self.files
            .asked_for_files(action, &saved, answered.as_ref().err(), started.elapsed());
        let known = answered?;
        info!(
            attempt,
            files = wanted.len(),
            saved = saved.len(),
            "the request for files is answered"
        );
        Ok(ResultText::plain(told(&wanted, &known, &saved)))
    }

    /// Save an answer to each of `wanted` that needs one. The result are the others: a path
    /// and what is known about it already.
    async fn answer(
        &mut self,
        phase: &PhaseContext,
        wanted: &[Wanted],
    ) -> Result<Vec<(String, String)>, ImplementerError> {
        let work = &*self.work;
        let attempt = work.attempt_count;
        let numbers = work.file_requests.iter().filter_map(|request| request.call);
        let call = numbers.max().unwrap_or(0) + 1;
        let (mut known, mut answered, mut open) = (Vec::new(), Vec::new(), Vec::new());
        for file in wanted {
            let refused_before = work.file_requests.iter().find(|earlier| {
                earlier.attempt == attempt
                    && earlier.answer == FileAnswer::Refuse
                    && earlier.path == file.path
                    && earlier.reason.as_ref() == Some(&file.reason)
            });
            let is_listed = scope_allows(&work.files, &file.path);
            if is_listed && why_the_director_decides(phase, work, &file.path).is_none() {
                known.push((file.path.clone(), "allowed already.".to_string()));
            } else if let Some(earlier) = refused_before {
                let answer = one_line(&earlier.answer_text);
                known.push((
                    file.path.clone(),
                    format!("refused before in this attempt, for the same reason. {answer}"),
                ));
            } else {
                match self.unlisted(phase, &file.path).await? {
                    Unlisted::Existing if is_listed => {
                        known.push((file.path.clone(), "allowed already.".to_string()));
                    }
                    Unlisted::New => known.push((
                        file.path.clone(),
                        "a new file needs no permission. Create it with `write`, and it is allowed.".to_string(),
                    )),
                    Unlisted::LeftBehind => known.push((
                        file.path.clone(),
                        "a command has made it, and it is in no commit yet, so it needs no permission. Remove it and \
                         create it with `write`, and it is allowed."
                            .to_string(),
                    )),
                    Unlisted::Impossible(why) => {
                        answered.push(file.clone().answered(attempt, call, FileAnswer::Refuse, why));
                    }
                    Unlisted::Existing | Unlisted::NeedsTheDirector(_) => open.push(file.clone()),
                }
            }
        }
        if !open.is_empty() {
            let limit = self.deps.config.max_file_requests;
            if calls_to_the_director(&work.file_requests) >= limit as usize {
                let why = format!(
                    "this Work has used up its {limit} requests to the Director (`max-file-requests`). When you cannot \
                     go on without the file, call `need_help` and say why"
                );
                let refused = |file: Wanted| file.answered(attempt, call, FileAnswer::Refuse, why.clone());
                answered.extend(open.into_iter().map(refused));
            } else {
                answered.extend(self.ask_the_director(phase, &open, call).await?);
            }
        }
        if !answered.is_empty() {
            self.save_requests(answered).await?;
        }
        Ok(known)
    }

    /// One question about all of `open`, asked again when the reply cannot be used. Nothing
    /// that fails is an `allow`: it ends the attempt.
    async fn ask_the_director(
        &mut self,
        phase: &PhaseContext,
        open: &[Wanted],
        call: u32,
    ) -> Result<Vec<FileRequest>, ImplementerError> {
        let limit = phase.max_request_chars;
        let (changes, changes_note) = self.changes_so_far(open, limit).await;
        let tasks = phase.tasks_of(self.work);
        let mut files = Vec::new();
        for file in open {
            let (found, content) = content_of(&self.worktree.path().join(&file.path), limit).await;
            files.push(AskedFile {
                path: &file.path,
                reason: &file.reason,
                without_it: &file.without_it,
                found,
                content,
                sentences: phase.sentences_about(&file.path),
            });
        }
        let assembled = self.deps.context.build_for_files(&FilesRequest {
            work: self.work,
            doc: &phase.numbered,
            tasks: &tasks,
            others: &phase.others,
            changes: &changes,
            changes_note,
            files: &files,
        })?;
        let asked = Asked {
            phase,
            work: self.work,
            tasks: &tasks,
            files: &files,
        };
        // The cost and the trace lines are the Director's, on this Work. The trace of the
        // Implementer's conversation goes on after them.
        let context = CallContext {
            role: Some("director".to_string()),
            conversation: Default::default(),
            ..CallContext::current()
        };
        let mut messages = assembled.messages;
        let mut wrong = String::new();
        for number in 1..=TRIES {
            let (llm, config, model) = (&self.deps.llm, &self.deps.config, phase.director_model.as_str());
            let sent = self
                .spend
                .ask_director(llm, config, model, &assembled.system_prompt, &messages);
            let reply = match CallContext::scope(context.clone(), sent).await {
                Ok(reply) => reply,
                Err(ImplementerError::Llm(e)) => {
                    return Err(ImplementerError::ended(
                        FailureCause::LlmError,
                        format!("the Director could not be asked for files: {e}"),
                    ));
                }
                Err(e) => return Err(e),
            };
            let read = match &reply {
                Reply::Whole(text) => asked.read(text),
                Reply::CutOff { limit, .. } => Err(format!("- {}", reply::cut_off(*limit))),
            };
            wrong = match read {
                Ok(answers) => {
                    let answers = open.iter().cloned().zip(answers);
                    let entries = answers.map(|(file, answer)| FileRequest {
                        answered_by: AnsweredBy::Director,
                        serves: answer.serves,
                        sentences: answer.sentences,
                        against: answer.against,
                        ..file.answered(self.work.attempt_count, call, answer.answer, answer.text)
                    });
                    return Ok(entries.collect());
                }
                Err(wrong) => wrong,
            };
            warn!(number, %wrong, "the Director's answer about files cannot be used");
            let again = format!(
                "Your answer cannot be used:\n{wrong}\n\nAnswer every file of the request again, with the one JSON \
                 object that the rules describe."
            );
            reply::ask_again(&mut messages, reply, again);
        }
        Err(ImplementerError::ended(
            FailureCause::LlmError,
            format!("the Director gave no usable answer about files in {TRIES} tries. The last one:\n{wrong}"),
        ))
    }

    /// The diff of the files that the phase may change or asks for, and what it lacks. The
    /// patterns of the file tools hold here too: a command can have written such a file.
    async fn changes_so_far(&self, open: &[Wanted], limit: usize) -> (String, String) {
        let wanted = |path: &str| {
            (scope_allows(&self.work.files, path) || open.iter().any(|file| file.path == path))
                && !is_denied_by(path, &self.deps.path_deny_patterns)
        };
        let (worktree, base) = (self.worktree.path(), self.worktree.sha());
        let taken = async {
            let snapshot = Snapshot::take(worktree, base).await?;
            Patch::take_of(worktree, base, &snapshot, wanted).await
        };
        match taken.await {
            Ok(patch) => (context::cut::cut(&patch.text, limit, ""), patch.what_is_missing()),
            Err(e) => {
                warn!(error = %e, "the changes for the Director could not be read");
                (
                    String::new(),
                    "The changes could not be read, so nobody knows them.".to_string(),
                )
            }
        }
    }
}

/// Calls of the tool, over all attempts of the Work.
fn calls_to_the_director(requests: &[FileRequest]) -> usize {
    let asked = requests.iter().filter(|r| r.answered_by == AnsweredBy::Director);
    asked.filter_map(|r| r.call).collect::<BTreeSet<_>>().len()
}

/// What stands at `path`, in words of loopr, and its text.
async fn content_of(path: &std::path::Path, limit: usize) -> (String, Option<String>) {
    let bytes = match tokio::fs::metadata(path).await {
        Ok(found) if found.len() > MAX_FILE_BYTES => {
            return (format!("It has {} bytes, too many to show.", found.len()), None);
        }
        Ok(_) => tokio::fs::read(path).await,
        Err(e) => Err(e),
    };
    match bytes.map(String::from_utf8) {
        Ok(Ok(text)) if text.is_empty() => ("It is there and empty.".to_string(), None),
        Ok(Ok(text)) => (
            "What stands in it now:".to_string(),
            Some(context::cut::cut(&text, limit, "")),
        ),
        Ok(Err(e)) => (format!("It has {} bytes that are no text.", e.as_bytes().len()), None),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => ("It is not there yet.".to_string(), None),
        Err(e) => (format!("It could not be read: {e}."), None),
    }
}

/// What the model reads: a line per file, in its order.
fn told(wanted: &[Wanted], known: &[(String, String)], saved: &[FileRequest]) -> String {
    let lines = wanted.iter().map(|file| {
        let path = one_line(&file.path);
        if let Some((_, what)) = known.iter().find(|(known, _)| *known == file.path) {
            return format!("- `{path}`: {what}");
        }
        let entry = saved.iter().find(|entry| entry.path == file.path);
        let (answer, text) = entry.map_or(("not answered", ""), |entry| {
            let answer = if entry.answer == FileAnswer::Allow { "allowed" } else { "refused" };
            (answer, entry.answer_text.as_str())
        });
        format!("- `{path}`: {answer}. {}", one_line(text))
    });
    let mut out: Vec<String> = lines.collect();
    if saved.iter().any(|entry| entry.answer == FileAnswer::Allow) {
        out.push(
            "You may change the allowed files from now on. The runs from before this answer are no evidence any more."
                .to_string(),
        );
    }
    if saved.iter().any(|entry| entry.answer == FileAnswer::Refuse) {
        out.push("Leave the refused files as they are.".to_string());
    }
    out.join("\n")
}

/// The input of the tool, for the model.
pub(super) fn input_schema() -> Value {
    let text = |what: &str| json!({ "type": "string", "description": what });
    json!({
        "type": "object",
        "additionalProperties": false,
        "required": ["files"],
        "properties": { "files": {
            "type": "array",
            "minItems": 1,
            "maxItems": MAX_FILES,
            "items": {
                "type": "object",
                "additionalProperties": false,
                "required": ["path", "reason", "without_it"],
                "properties": {
                    "path": text("One file, relative to the root of the repository. No folder."),
                    "reason": text("Which task or criterion needs a change of this file, and which change."),
                    "without_it": text("What fails or stays undone without it."),
                },
            },
        } },
    })
}

#[cfg(test)]
pub(super) mod tests;
