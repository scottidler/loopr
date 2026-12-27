//! The Director's question about files that a phase asks for, and how a request is shown
//! to whoever reads one.

use std::fmt::Write;

use domain::{AnsweredBy, DocSentence, FileAnswer, FileRequest, PathUse, Work, scope_allows};
use llm::Message;
use serde::Serialize;
use tracing::instrument;

use crate::implementer::{CHARS_PER_TOKEN, InlineContextBuilder};
use crate::{AssembledContext, Block, ContextError, one_line};

/// What `build_for_files` tells the Director.
#[derive(Debug, Clone)]
pub struct FilesRequest<'a> {
    /// The phase as it is saved, with what it asked for before.
    pub work: &'a Work,
    /// The planning doc, with a number in front of each item.
    pub doc: &'a str,
    /// The items that this phase builds.
    pub tasks: &'a [&'a DocSentence],
    pub others: &'a [Work],
    /// The diff of the attempt, cut already. Empty when there is none.
    pub changes: &'a str,
    /// What is missing in `changes`, in words of loopr.
    pub changes_note: String,
    pub files: &'a [AskedFile<'a>],
}

/// A file that code could not answer for.
#[derive(Debug, Clone)]
pub struct AskedFile<'a> {
    pub path: &'a str,
    pub reason: &'a str,
    pub without_it: &'a str,
    /// What stands there, in words of loopr.
    pub found: String,
    /// Cut already. `None` when there is no text to show.
    pub content: Option<String>,
    /// The ones that name the file or a folder above it.
    pub sentences: Vec<&'a DocSentence>,
}

#[derive(Serialize)]
struct RequestCtx<'a> {
    doc: Block,
    title: &'a str,
    allowed_files: &'a [String],
    tasks: Vec<SentenceCtx<'a>>,
    criteria: Vec<CriterionCtx>,
    brief: Option<Block>,
    others: Vec<OtherCtx<'a>>,
    earlier: Vec<Block>,
    changes: Option<Block>,
    changes_note: &'a str,
    files: Vec<FileCtx<'a>>,
}

#[derive(Serialize)]
struct CriterionCtx {
    number: u32,
    text: Block,
}

#[derive(Serialize)]
struct SentenceCtx<'a> {
    number: usize,
    place: &'a str,
    text: Block,
}

#[derive(Serialize)]
struct OtherCtx<'a> {
    title: &'a str,
    status: String,
    files: String,
}

#[derive(Serialize)]
struct FileCtx<'a> {
    path: &'a str,
    sorted: String,
    reason: Block,
    without_it: Block,
    found: &'a str,
    content: Option<Block>,
    /// Goals, non-goals and decisions. Each needs an answer.
    marked: Vec<SentenceCtx<'a>>,
    others: Vec<SentenceCtx<'a>>,
}

impl InlineContextBuilder {
    #[instrument(
        name = "context.build_for_files",
        level = "debug",
        skip_all,
        fields(role = "director", work_id = %request.work.id, files = request.files.len()),
        err,
    )]
    pub(crate) fn files_impl(&self, request: &FilesRequest<'_>) -> Result<AssembledContext, ContextError> {
        let work = request.work;
        let others = request.others.iter().map(|other| OtherCtx {
            title: &other.title,
            status: other.status.to_string(),
            files: listed(&other.files),
        });
        let criteria = work.acceptance_criteria.iter().map(|criterion| CriterionCtx {
            number: criterion.id,
            text: Block::hanging(&criterion.text),
        });
        let earlier = work.file_requests.iter();
        let earlier = earlier.map(|entry| Block::trusted(file_request(entry, code, one_line)));
        let message = RequestCtx {
            doc: Block::fenced(request.doc),
            title: &work.title,
            allowed_files: &work.files,
            tasks: request.tasks.iter().copied().map(sentence).collect(),
            criteria: criteria.collect(),
            brief: work.brief.as_deref().map(Block::fenced),
            others: others.collect(),
            earlier: earlier.collect(),
            changes: (!request.changes.is_empty()).then(|| Block::fenced(request.changes)),
            changes_note: &request.changes_note,
            files: request.files.iter().map(|file| asked(file, work)).collect(),
        };
        let system_prompt = self
            .loader
            .render("agents/director/files.pmt", &serde_json::json!({}))?;
        let message = self.loader.render("agents/director/request.pmt", &message)?;
        let token_estimate = (system_prompt.len() + message.len()) / CHARS_PER_TOKEN;
        Ok(AssembledContext {
            system_prompt,
            messages: vec![Message::user(message)],
            token_estimate,
        })
    }
}

fn asked<'a>(file: &'a AskedFile<'a>, work: &Work) -> FileCtx<'a> {
    let (marked, others) = file.sentences.iter().copied().partition::<Vec<_>, _>(|s| s.is_rule);
    FileCtx {
        path: file.path,
        sorted: how_it_was_sorted(work, file.path),
        reason: Block::fenced(file.reason),
        without_it: Block::fenced(file.without_it),
        found: &file.found,
        content: file.content.as_deref().map(Block::fenced),
        marked: marked.into_iter().map(sentence).collect(),
        others: others.into_iter().map(sentence).collect(),
    }
}

fn sentence(sentence: &DocSentence) -> SentenceCtx<'_> {
    SentenceCtx {
        number: sentence.number,
        place: &sentence.place,
        text: Block::hanging(&sentence.text),
    }
}

fn how_it_was_sorted(work: &Work, path: &str) -> String {
    let exact = work.sorted_paths.iter().find(|sorted| sorted.path == path);
    let folder = || {
        let mut sorted = work.sorted_paths.iter();
        sorted.find(|sorted| scope_allows(std::slice::from_ref(&sorted.path), path))
    };
    match exact.or_else(folder) {
        Some(sorted) => {
            let purpose = match sorted.purpose {
                PathUse::Change => "a path that this phase changes",
                PathUse::Read => "a path that this phase only reads",
                PathUse::Example => "an example",
            };
            format!("{} as {purpose}", code(&sorted.path))
        }
        None if work.unsorted_paths.iter().any(|unsorted| unsorted == path) => {
            "it did not say what the phase needs the path for".to_string()
        }
        None => "the path was not among the ones that it sorted".to_string(),
    }
}

fn listed(files: &[String]) -> String {
    let files: Vec<String> = files.iter().map(|file| code(file)).collect();
    if files.is_empty() { "none are named".to_string() } else { files.join(", ") }
}

fn code(path: &str) -> String {
    format!("`{}`", one_line(path))
}

/// One request with its answer as a list entry, a label and a text per line. `name` puts a
/// path into the text and `text` the words of a model or of a person, which have to stay
/// on one line.
pub fn file_request(request: &FileRequest, name: impl Fn(&str) -> String, text: impl Fn(&str) -> String) -> String {
    if request.is_new_file() {
        let path = name(&request.path);
        return format!(
            "- attempt {}, {path}: a new file that the Implementer created",
            request.attempt
        );
    }
    let answer = match request.answer {
        FileAnswer::Allow => "allowed",
        FileAnswer::Refuse => "refused",
        FileAnswer::Ask => "a question for the operator, asked",
    };
    let (path, by) = (name(&request.path), who(request.answered_by));
    let mut out = format!("- attempt {}, {path}: {answer} by {by}", request.attempt);
    let mut line = |label: &str, words: &str| {
        let _ = write!(out, "\n    {label}: {}", text(words));
    };
    if let Some(reason) = &request.reason {
        line("The implementer asked because", reason);
    }
    if let Some(without_it) = &request.without_it {
        line("Without the file", without_it);
    }
    line("The answer", &request.answer_text);
    if let Some(serves) = &request.serves {
        line("It serves", serves);
    }
    for sentence in &request.sentences {
        let says = if sentence.forbids { "forbids it" } else { "does not forbid it" };
        let label = format!("Sentence [{}] {says}", sentence.number);
        line(&label, &format!("{:?}, because {}", sentence.text, sentence.why));
    }
    if let Some(against) = &request.against {
        line("The doc speaks against it", against);
    }
    out
}

/// Who gave an answer, behind "by".
pub fn who(answered_by: AnsweredBy) -> &'static str {
    match answered_by {
        AnsweredBy::Code => "loopr",
        AnsweredBy::Director => "the Director",
        AnsweredBy::Operator => "the operator",
    }
}

#[cfg(test)]
mod tests;
