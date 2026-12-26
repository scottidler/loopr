//! What the request for breaks adds to the message of the review.

use serde::Serialize;

use crate::{BreaksRequest, dynamic_fence, one_line};

#[derive(Serialize)]
pub(crate) struct TargetsCtx {
    /// The lists are fenced: names of files and tests are text of the target.
    tests: Option<String>,
    unlisted: Option<String>,
    sources: Vec<SourceCtx>,
    own_sources: Vec<SourceCtx>,
    left_out: Option<String>,
}

#[derive(Serialize)]
struct SourceCtx {
    path: String,
    content: String,
}

impl From<&BreaksRequest<'_>> for TargetsCtx {
    fn from(request: &BreaksRequest<'_>) -> Self {
        Self {
            tests: lines(request.tests),
            unlisted: lines(request.unlisted),
            sources: files(request.sources),
            own_sources: files(request.own_sources),
            left_out: lines(request.left_out),
        }
    }
}

fn lines(items: &[String]) -> Option<String> {
    let lines: Vec<String> = items.iter().map(|item| one_line(item)).collect();
    (!lines.is_empty()).then(|| dynamic_fence(&lines.join("\n")))
}

fn files(files: &[(String, String)]) -> Vec<SourceCtx> {
    let shown = files.iter().map(|(path, content)| SourceCtx {
        path: one_line(path),
        content: dynamic_fence(content),
    });
    shown.collect()
}

#[cfg(test)]
mod tests;
