//! What the request for breaks adds to the message of the review.

use serde::Serialize;

use crate::{BreaksRequest, EarlierBreak, dynamic_fence, one_line};

#[derive(Serialize)]
pub(crate) struct TargetsCtx {
    /// The lists are fenced: names of files and tests are text of the target.
    tests: Option<String>,
    new_tests: bool,
    unlisted: Option<String>,
    sources: Vec<SourceCtx>,
    own_sources: Vec<SourceCtx>,
    left_out: Option<String>,
    misfits: Vec<EarlierCtx>,
    lost: Vec<EarlierCtx>,
    green: Vec<EarlierCtx>,
    others_settled: bool,
    rules: Option<String>,
    /// Nothing else in the message asks for a break.
    only_rules: bool,
}

#[derive(Serialize)]
struct EarlierCtx {
    test: String,
    behaviour: String,
    detail: String,
}

#[derive(Serialize)]
struct SourceCtx {
    path: String,
    content: String,
}

impl From<&BreaksRequest<'_>> for TargetsCtx {
    fn from(request: &BreaksRequest<'_>) -> Self {
        let asks_for_breaks = !(request.tests.is_empty()
            && request.unlisted.is_empty()
            && request.misfits.is_empty()
            && request.lost.is_empty());
        Self {
            tests: lines(request.tests),
            new_tests: !(request.tests.is_empty() && request.unlisted.is_empty()),
            unlisted: lines(request.unlisted),
            sources: files(request.sources),
            own_sources: files(request.own_sources),
            left_out: lines(request.left_out),
            misfits: earlier(request.misfits),
            lost: earlier(request.lost),
            green: earlier(request.green),
            others_settled: request.others_settled,
            rules: joined(request.rules),
            only_rules: !(asks_for_breaks || request.others_settled),
        }
    }
}

fn lines(items: &[String]) -> Option<String> {
    joined(items).map(|lines| dynamic_fence(&lines))
}

fn joined(items: &[String]) -> Option<String> {
    let lines: Vec<String> = items.iter().map(|item| one_line(item)).collect();
    (!lines.is_empty()).then(|| lines.join("\n"))
}

fn earlier(breaks: &[EarlierBreak]) -> Vec<EarlierCtx> {
    let shown = breaks.iter().map(|brk| EarlierCtx {
        test: dynamic_fence(&one_line(&brk.test)),
        behaviour: dynamic_fence(&brk.behaviour),
        detail: brk.detail.clone(),
    });
    shown.collect()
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
