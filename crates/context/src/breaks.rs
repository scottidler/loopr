//! What the request for breaks adds to the message of the review.

use serde::Serialize;

use crate::{Block, BreaksRequest, EarlierBreak, one_line};

#[derive(Serialize)]
pub(crate) struct TargetsCtx {
    /// The lists are fenced: names of files and tests are text of the target.
    tests: Option<Block>,
    new_tests: bool,
    unlisted: Option<Block>,
    sources: Vec<SourceCtx>,
    own_sources: Vec<SourceCtx>,
    left_out: Option<Block>,
    misfits: Vec<EarlierCtx>,
    lost: Vec<EarlierCtx>,
    green: Vec<EarlierCtx>,
    others_settled: bool,
    rules: Option<Block>,
    /// Nothing else in the message asks for a break.
    only_rules: bool,
}

#[derive(Serialize)]
struct EarlierCtx {
    test: Block,
    behaviour: Block,
    detail: Block,
}

#[derive(Serialize)]
struct SourceCtx {
    path: String,
    content: Block,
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
            rules: joined(request.rules).map(Block::trusted),
            only_rules: !(asks_for_breaks || request.others_settled),
        }
    }
}

fn lines(items: &[String]) -> Option<Block> {
    joined(items).map(|lines| Block::fenced(&lines))
}

fn joined(items: &[String]) -> Option<String> {
    let lines: Vec<String> = items.iter().map(|item| one_line(item)).collect();
    (!lines.is_empty()).then(|| lines.join("\n"))
}

fn earlier(breaks: &[EarlierBreak]) -> Vec<EarlierCtx> {
    let shown = breaks.iter().map(|brk| EarlierCtx {
        test: Block::fenced(&one_line(&brk.test)),
        behaviour: Block::fenced(&brk.behaviour),
        detail: Block::trusted(brk.detail.as_str()),
    });
    shown.collect()
}

fn files(files: &[(String, String)]) -> Vec<SourceCtx> {
    let shown = files.iter().map(|(path, content)| SourceCtx {
        path: path.clone(),
        content: Block::fenced(content),
    });
    shown.collect()
}

#[cfg(test)]
mod tests;
