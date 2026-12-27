//! The log of one attempt as the Director reads it, from the lines that the
//! attempt left in the trace.
//!
//! Everything foreign stands behind a label on its line, or it is indented, so
//! that no part of it can pass for a heading or for a note from the operator.

use std::collections::{HashMap, HashSet};
use std::fmt::Write;

use context::cut::cut;
use context::{indented, one_line};
use serde_json::Value;
use telemetry::AttemptTrace;

use super::{ATTEMPT_KIND, TOOL_KIND, TURN_KIND};
use crate::conversation::SUMMARY_PROMPT;

const ROLE: &str = "implementer";

/// Characters of a tool's input or of an error, on one line.
const DETAIL_CHARS: usize = 300;

/// The parts of a tool's input that repeat a file.
const FILE_TEXTS: [&str; 3] = ["content", "old_string", "new_string"];

/// The log, or `None` when the trace has no line of the attempt. The lines, the
/// last reply and the end together have at most `limit` characters: the middle of
/// the lines is left out first. What is said about the log itself, the headings
/// and the indentation come on top.
///
/// `worktree` is where the attempt ran. It is left out of the inputs.
pub(crate) fn render(trace: &AttemptTrace, worktree: &str, limit: usize) -> Option<String> {
    let lines: Vec<&Value> = trace.lines.iter().filter(|line| line["role"] == ROLE).collect();
    if lines.is_empty() {
        return None;
    }
    let read = Read::new(&lines);
    let mut rounds = Vec::new();
    let mut last_reply = None;
    let mut end = None;
    for line in &lines {
        let (round, data) = (&line["iteration"], &line["data"]);
        match line["kind"].as_str() {
            Some(TOOL_KIND) => rounds.push(format!("round {round}: {}", read.tool(line, worktree))),
            Some(ATTEMPT_KIND) => end = Some(data),
            Some("call") if data["event"] == "reply" => {
                let is_summary = data["call"].as_u64().is_some_and(|call| read.summaries.contains(&call));
                rounds.extend(reply_note(data, is_summary).map(|note| format!("round {round}: {note}")));
                if !is_summary && data["body"]["content"].is_array() {
                    last_reply = Some((round, &data["body"]["content"]));
                }
            }
            _ => {}
        }
    }

    let last_reply = last_reply.map(|(round, content)| (round, cut(&text_of(content), limit / 4, "")));
    let end = cut(&how_it_ended(end), limit / 4, "");
    let used = end.chars().count() + last_reply.as_ref().map_or(0, |(_, text)| text.chars().count());
    let rounds = without_the_middle(rounds, limit.saturating_sub(used));

    let mut out = read.about(trace);
    let _ = write!(out, "\n{rounds}\n");
    if let Some((round, text)) = last_reply {
        let _ = write!(out, "\nThe last reply, in round {round}:\n{}\n", indented(&text));
    }
    let _ = write!(out, "\nThe end of the attempt:\n{}\n", indented(&end));
    Some(out)
}

/// What one line needs to know about others.
struct Read<'a> {
    /// The tools of each round, without the proposal that loopr makes itself.
    tools: HashMap<u64, Vec<&'a Value>>,
    /// The field `shown` of each round.
    shown: HashMap<u64, &'a Value>,
    /// The calls that summarize the conversation.
    summaries: HashSet<u64>,
}

impl<'a> Read<'a> {
    fn new(lines: &[&'a Value]) -> Self {
        let mut read = Self {
            tools: HashMap::new(),
            shown: HashMap::new(),
            summaries: HashSet::new(),
        };
        for line in lines.iter().copied() {
            let (round, data) = (line["iteration"].as_u64().unwrap_or(0), &line["data"]);
            match line["kind"].as_str() {
                Some(TOOL_KIND) if data["action"]["type"] != "force_propose" => {
                    read.tools.entry(round).or_default().push(line);
                }
                Some(TURN_KIND) => {
                    if let Some(shown) = data.get("shown") {
                        read.shown.insert(round, shown);
                    }
                }
                Some("call") if data["event"] == "request" && is_summary(&data["body"]["system"]) => {
                    read.summaries.extend(data["call"].as_u64());
                }
                _ => {}
            }
        }
        read
    }

    /// What the reader has to know before the lines.
    fn about(&self, trace: &AttemptTrace) -> String {
        let mut out = "One line per tool call: the round, the tool, its main input, how it ended, and how many \
                       characters of its result the implementer was shown.\n"
            .to_string();
        if self.shown.is_empty() {
            out.push_str("How much of the results it was shown is not recorded.\n");
        }
        if trace.unreadable > 0 {
            let _ = writeln!(
                out,
                "{} lines of the trace cannot be read. They can be of this attempt or of another.",
                trace.unreadable
            );
        }
        if trace.lost > 0 {
            let _ = writeln!(
                out,
                "{} lines of the trace were never written. They can be of this attempt or of another.",
                trace.lost
            );
        }
        out
    }

    fn tool(&self, line: &Value, worktree: &str) -> String {
        let data = &line["data"];
        let (tool, input) = asked(&data["action"], worktree);
        let ended = ended(data["result"].as_str().unwrap_or_default(), &data["output"]);
        let mut out = tool;
        if !input.is_empty() {
            let _ = write!(out, " {input}");
        }
        let _ = write!(out, " -> {ended}");
        if let Some(shown) = self.shown_of(line) {
            let _ = write!(out, ", {shown}");
        }
        out
    }

    /// `None` when it is not known, and for a tool whose result nobody waits for.
    fn shown_of(&self, line: &Value) -> Option<String> {
        let has_a_result = !matches!(
            line["data"]["result"].as_str(),
            Some("bundle_created" | "done" | "need_help")
        );
        let round = line["iteration"].as_u64()?;
        let tools = self.tools.get(&round).filter(|_| has_a_result)?;
        let at = tools.iter().position(|tool| std::ptr::eq(*tool, line))?;
        let Some(shown) = self.shown.get(&round)?.as_array() else {
            return Some("not shown, the attempt was over".to_string());
        };
        // With a line missing, the results cannot be told apart.
        if shown.len() != tools.len() {
            return None;
        }
        let (shown, of) = (shown[at]["shown"].as_u64()?, shown[at]["of"].as_u64()?);
        Some(if shown < of {
            format!("only {shown} of {of} characters shown")
        } else {
            format!("all {of} characters shown")
        })
    }
}

/// A call has the prompt as text or as a list of blocks.
fn is_summary(system: &Value) -> bool {
    let text = match system {
        Value::Array(blocks) => blocks.first().and_then(|block| block["text"].as_str()),
        system => system.as_str(),
    };
    text == Some(SUMMARY_PROMPT)
}

/// The name of a tool, and what it was asked for.
fn asked(action: &Value, worktree: &str) -> (String, String) {
    let kind = action["type"].as_str().unwrap_or("unknown");
    if kind == "force_propose" {
        return ("loopr itself proposed what was there".to_string(), String::new());
    }
    let (tool, input) = match kind {
        "run_tool" => (action["tool"].as_str().unwrap_or("unknown"), &action["input"]),
        kind => (kind, action),
    };
    let mut input = input.clone();
    if let Some(fields) = input.as_object_mut() {
        fields.retain(|name, _| name != "type" && !FILE_TEXTS.contains(&name.as_str()));
    }
    let input = input.to_string();
    let input = input
        .strip_prefix('{')
        .and_then(|i| i.strip_suffix('}'))
        .unwrap_or(&input);
    let input = input.replace(&format!("{worktree}/"), "").replace(worktree, ".");
    (one_line(tool), detail(&input))
}

fn ended(result: &str, output: &Value) -> String {
    let detail_of = |output: &Value| detail(output.as_str().unwrap_or(&output.to_string()));
    match result {
        "tool_output" => {
            let mut out = match output["exit_code"].as_i64() {
                _ if output["timed_out"] == true => "stopped at its time limit".to_string(),
                Some(code) => format!("exit code {code}"),
                None => "ok".to_string(),
            };
            if output["truncated"] == true {
                out.push_str(", the tool left a part out");
            }
            out
        }
        "error" | "dispatch_error" => format!("failed: {}", detail_of(output)),
        "committed" | "nothing_to_commit" => {
            let what = result.replace('_', " ");
            match output["dropped"].as_array() {
                Some(dropped) if !dropped.is_empty() => {
                    format!("{what}, left out as out of scope: {}", detail_of(&output["dropped"]))
                }
                _ => what,
            }
        }
        "files_answered" => {
            let requests = output["requests"].as_array().map(Vec::as_slice).unwrap_or_default();
            let answers = requests.iter().map(|request| {
                let of = |field: &str| request[field].as_str().unwrap_or("unknown").to_string();
                if of("answer") == "allow" && of("answered_by") == "code" {
                    return format!("{} is new and on the list now", of("path"));
                }
                format!("{} {}: {}", of("answer"), of("path"), of("answer_text"))
            });
            match answers.collect::<Vec<_>>() {
                answers if answers.is_empty() => "nothing new".to_string(),
                answers => detail(&answers.join("; ")),
            }
        }
        result => one_line(&result.replace('_', " ")),
    }
}

/// What a reply says that no line of a tool does.
fn reply_note(reply: &Value, is_summary: bool) -> Option<String> {
    if reply["error"].is_string() {
        let error = detail(reply["error"].as_str().unwrap_or_default());
        return Some(format!("a call of the model failed: {error}"));
    }
    if is_summary {
        return Some("loopr replaced the older messages by a summary".to_string());
    }
    let stop_reason = reply["stop_reason"].as_str().unwrap_or_default();
    if matches!(stop_reason, "max_tokens" | "model_context_window_exceeded") {
        return Some(format!("the reply was cut off ({stop_reason})"));
    }
    let asks = |block: &Value| block["type"] == "tool_use";
    let content = reply["body"]["content"].as_array()?;
    (!content.iter().any(asks)).then(|| format!("a reply without a tool ({})", one_line(stop_reason)))
}

/// The text of a reply, and the tools that it asked for.
fn text_of(content: &Value) -> String {
    let blocks = content.as_array().map(Vec::as_slice).unwrap_or_default();
    let mut texts: Vec<String> = blocks
        .iter()
        .filter_map(|block| block["text"].as_str())
        .map(str::to_string)
        .collect();
    let tools: Vec<&str> = blocks
        .iter()
        .filter(|block| block["type"] == "tool_use")
        .filter_map(|block| block["name"].as_str())
        .collect();
    if !tools.is_empty() {
        texts.push(format!("[asked for: {}]", tools.join(", ")));
    }
    if texts.is_empty() {
        texts.push("[empty]".to_string());
    }
    texts.join("\n")
}

fn how_it_ended(attempt: Option<&Value>) -> String {
    let Some(attempt) = attempt else {
        return "It is not in the trace: loopr was stopped before, or the line is missing.".to_string();
    };
    let reason = attempt["reason"].as_str().unwrap_or("no reason is recorded");
    match attempt["outcome"].as_str() {
        Some("bundle") => "It ended with a Bundle. What became of that is not in this log.".to_string(),
        Some("panic") => format!("loopr crashed in it: {reason}"),
        _ => reason.to_string(),
    }
}

fn detail(text: &str) -> String {
    let line = one_line(text);
    let mut out: String = line.chars().take(DETAIL_CHARS).collect();
    if out.len() < line.len() {
        out.push_str(" [...]");
    }
    out
}

/// At most `limit` characters of `lines`: the first and the last ones, and between
/// them how many are missing.
fn without_the_middle(lines: Vec<String>, limit: usize) -> String {
    let sizes: Vec<usize> = lines.iter().map(|line| line.chars().count() + 1).collect();
    if sizes.iter().sum::<usize>() <= limit {
        return lines.join("\n");
    }
    let fitting = |sizes: &mut dyn Iterator<Item = &usize>, mut room: usize| {
        let fits = sizes.take_while(|size| match room.checked_sub(**size) {
            Some(left) => {
                room = left;
                true
            }
            None => false,
        });
        fits.count()
    };
    let head = fitting(&mut sizes.iter(), limit / 2);
    let room = limit - sizes[..head].iter().sum::<usize>();
    let tail = lines.len() - fitting(&mut sizes[head..].iter().rev(), room);
    let marker = format!("[... {} of {} lines are missing here ...]", tail - head, lines.len());
    [&lines[..head], &[marker], &lines[tail..]].concat().join("\n")
}

#[cfg(test)]
mod tests;
