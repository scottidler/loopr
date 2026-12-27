//! A new file of a phase needs no permission: its `write` puts it on the list. Only one
//! phase of a planning doc runs at a time, so nobody else changes the file meanwhile.

use std::process::Output;
use std::time::Instant;

use context::ContextBuilder;
use domain::{DocSentence, FileRequest, now_millis, scope_allows};
use llm::LlmClient;
use serde_json::Value;
use tokio::process::Command;
use tools::env::scrubbed;
use tools::path::{Found, invalid_file, is_denied_by, name_below, on_disk};
use tracing::info;

use super::ask;
use super::phase::PhaseContext;
use super::rounds::Attempt;
use super::{AttemptStore, ImplementerError};
use crate::action::AgentAction;
use crate::conversation::ResultText;
use crate::dispatch::{ActionResult, DispatchError, ToolExecutor, dispatch_action};
use crate::scope::out_of_scope_paths;

const TOOL: &str = "write";

/// How many sentences of the doc a refusal quotes, and how much of each.
const QUOTED_SENTENCES: usize = 3;
const QUOTED_CHARS: usize = 200;

/// What a path that is not on the list is to a phase.
#[derive(Debug, PartialEq, Eq)]
pub(super) enum Unlisted {
    /// The commit that the attempt started from has it.
    Existing,
    New,
    /// It would be new, but a command has made it already.
    LeftBehind,
    /// It would be new, and the Director has to say it, for this reason.
    NeedsTheDirector(String),
    /// No commit of this Work can have it.
    Impossible(String),
}

/// What a `write` does to the list.
pub(super) enum Creates {
    Nothing,
    /// The file with this name joins it.
    File(String),
    /// It must not run, for this reason.
    Refused(String),
}

impl<L, T, S, C> Attempt<'_, L, T, S, C>
where
    L: LlmClient,
    T: ToolExecutor,
    S: AttemptStore,
    C: ContextBuilder,
{
    /// `path` as git names it. Its scope is not looked at here.
    pub(super) async fn unlisted(&self, phase: &PhaseContext, path: &str) -> Result<Unlisted, DispatchError> {
        let worktree = self.worktree.path();
        if let Some(why) = invalid_file(path, &self.deps.path_deny_patterns, |path| on_disk(worktree, path)) {
            return Ok(Unlisted::Impossible(why));
        }
        let base = self.worktree.sha();
        let tree = ["--literal-pathspecs", "ls-tree", "-z", "--name-only", base, "--", path];
        let in_the_base = self.git(&tree).await?;
        if !in_the_base.status.success() {
            return Ok(cannot_tell(&in_the_base));
        }
        if !in_the_base.stdout.is_empty() {
            return Ok(Unlisted::Existing);
        }
        let ignored = self.git(&["check-ignore", "-q", "--", path]).await?;
        match ignored.status.code() {
            Some(0) => {
                return Ok(Unlisted::Impossible(
                    "git ignores it. A file that only a run needs can be made with a command".to_string(),
                ));
            }
            Some(1) => {}
            _ => return Ok(cannot_tell(&ignored)),
        }
        if let Some(why) = why_the_director_decides(phase, path) {
            return Ok(Unlisted::NeedsTheDirector(why));
        }
        Ok(match on_disk(worktree, path)? {
            Found::Nothing => Unlisted::New,
            Found::File | Found::Folder | Found::Link => Unlisted::LeftBehind,
        })
    }

    /// What a `write` with `input` would create. Anything that the commits would lack
    /// although the model believes that it is new is refused before it is written.
    pub(super) async fn creates(
        &self,
        phase: &PhaseContext,
        tool: &str,
        input: &Value,
    ) -> Result<Creates, DispatchError> {
        // The tool itself says what is wrong with any other input.
        let Some(path) = input["path"].as_str().filter(|_| tool == TOOL) else {
            return Ok(Creates::Nothing);
        };
        let Some(path) = name_below(self.worktree.path(), path) else {
            return Ok(Creates::Nothing);
        };
        let is_listed = out_of_scope_paths(std::slice::from_ref(&path), &self.work.files).is_empty();
        if is_listed || is_denied_by(&path, &self.deps.path_deny_patterns) {
            return Ok(Creates::Nothing);
        }
        let why = match self.unlisted(phase, &path).await? {
            Unlisted::Existing => return Ok(Creates::Nothing),
            Unlisted::New => return Ok(Creates::File(path)),
            Unlisted::LeftBehind => format!(
                "a command has made `{path}`, and what a command leaves behind is in no commit. To keep it, remove it \
                 and create it with `{TOOL}`"
            ),
            Unlisted::NeedsTheDirector(why) => format!(
                "`{path}` would be a new file that is not in Allowed Files, and {why}. Ask for it with `{}`, and \
                 create it when it is allowed",
                ask::TOOL
            ),
            Unlisted::Impossible(why) => format!("no commit of this Work can have `{path}`: {why}"),
        };
        Ok(Creates::Refused(format!(
            "`{TOOL}` did not run, and nothing was written: {why}."
        )))
    }

    /// Write the new file, then put it on the list. In this order, because the list says that
    /// the file was created. When it cannot be saved, the attempt is over, and the file stays
    /// out of its commits like everything else that is not on the list.
    pub(super) async fn create(
        &mut self,
        action: &AgentAction,
        input: &Value,
        path: String,
    ) -> Result<ResultText, ImplementerError> {
        let started = Instant::now();
        let result = dispatch_action(
            action.clone(),
            self.work,
            self.worktree,
            &self.deps.tools,
            &self.commit_ctx,
        )
        .await;
        let output = match result {
            Ok(ActionResult::ToolOutput(output)) => output,
            result => {
                self.files.ran(action, &result, started.elapsed());
                return Ok(match result? {
                    ActionResult::Error(error) => ResultText::error(error),
                    other => ResultText::error(format!("`{TOOL}` gave no result of a tool: {other:?}")),
                });
            }
        };
        let entry = FileRequest::new_file(self.work.attempt_count, path.clone(), now_millis());
        let saved = self.save_requests(vec![entry]).await;
        let entries = saved.as_deref().unwrap_or_default();
        self.files
            .asked_for_files(action, entries, saved.as_ref().err(), started.elapsed());
        let refused = saved?.into_iter().find(|entry| !entry.is_new_file());
        if let Some(entry) = refused {
            return Ok(ResultText::error(format!(
                "`{path}` is written, but it is not in Allowed Files, so no commit has it: {}",
                entry.answer_text
            )));
        }
        info!(path, "a new file is on the list of the phase");
        let written = ResultText::of_tool(TOOL, input, &output);
        Ok(ResultText::plain(format!(
            "{}\n`{path}` is a new file, so it is in Allowed Files from now on.",
            written.shown(usize::MAX)
        )))
    }

    async fn git(&self, args: &[&str]) -> Result<Output, DispatchError> {
        let mut git = scrubbed(Command::new("git"));
        Ok(git.arg("-C").arg(self.worktree.path()).args(args).output().await?)
    }
}

fn cannot_tell(git: &Output) -> Unlisted {
    let error = String::from_utf8_lossy(&git.stderr);
    Unlisted::Impossible(format!("git cannot tell whether it is new: {}", error.trim()))
}

fn why_the_director_decides(phase: &PhaseContext, path: &str) -> Option<String> {
    let builds_it = |other: &&domain::Work| scope_allows(&other.files, path);
    if let Some(other) = phase.others.iter().find(builds_it) {
        return Some(format!("the phase {:?} may change it", other.title));
    }
    let rules: Vec<&DocSentence> = phase.sentences_about(path).into_iter().filter(|s| s.is_rule).collect();
    let quoted = rules.iter().take(QUOTED_SENTENCES).map(|sentence| {
        let text: String = sentence.text.chars().take(QUOTED_CHARS).collect();
        let cut = if text.len() < sentence.text.len() { " ..." } else { "" };
        format!("{:?} ({})", format!("{text}{cut}"), sentence.place)
    });
    let quoted: Vec<String> = quoted.collect();
    let more = match rules.len() - quoted.len() {
        0 => String::new(),
        more => format!(" and {more} more"),
    };
    (!quoted.is_empty()).then(|| format!("the plan names it or a folder above it: {}{more}", quoted.join(", ")))
}

#[cfg(test)]
mod tests;
