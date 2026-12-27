//! What `codex exec --json` prints, and what the script of the jail adds. Codex can
//! print more than is read here, and other programs print between its lines.

use domain::TokenCount;
use serde_json::Value;

use super::login::Login;

/// How much of a line is kept for a reason or for the log.
const SHOWN_CHARS: usize = 500;

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Event {
    /// The name of the conversation.
    Began(String),
    /// Codex ran a command.
    Ran {
        command: String,
        exit: Option<i64>,
    },
    /// The last one of a run is the report.
    Said(String),
    Failed(String),
    /// What the conversation has used so far, all runs together.
    Used(TokenCount),
    /// The run is over, with this exit code.
    Ended(i64),
    /// The jail has no program that brings Codex to the proxy.
    NoSocat,
    Other,
    /// No event at all, for example an error of the sandbox. Empty lines are `Other`.
    Noise(String),
}

/// Nothing in the event has a part of `login`.
pub(super) fn read(line: &str, login: &Login) -> Event {
    if line.trim().is_empty() {
        return Event::Other;
    }
    let event = match login.decode(line) {
        Some(event @ Value::Object(_)) => event,
        _ => return Event::Noise(short(&login.hide(line))),
    };
    let text = |value: &Value| value.as_str().map(str::to_string);
    let read = match event["type"].as_str() {
        Some("thread.started") => text(&event["thread_id"]).map(Event::Began),
        Some("item.completed") => of_item(&event["item"]),
        Some("turn.completed") => used(&event["usage"]),
        Some("turn.failed") => Some(Event::Failed(why(&event["error"]))),
        Some("loopr.ended") => event["exit"].as_i64().map(Event::Ended),
        Some("loopr.no-socat") => Some(Event::NoSocat),
        // A line of Codex's own record of the conversation.
        _ => used(&event["payload"]["info"]["total_token_usage"]),
    };
    read.unwrap_or(Event::Other)
}

fn of_item(item: &Value) -> Option<Event> {
    match item["type"].as_str()? {
        "command_execution" => Some(Event::Ran {
            command: short(item["command"].as_str().unwrap_or_default()),
            exit: item["exit_code"].as_i64(),
        }),
        "agent_message" => Some(Event::Said(item["text"].as_str()?.to_string())),
        _ => None,
    }
}

fn used(usage: &Value) -> Option<Event> {
    let count = |name: &str| usage[name].as_u64();
    Some(Event::Used(TokenCount {
        input: count("input_tokens")?,
        cached_input: count("cached_input_tokens").unwrap_or(0),
        output: count("output_tokens")?,
    }))
}

fn why(error: &Value) -> String {
    match error["message"].as_str() {
        Some(message) => short(message),
        None => short(&error.to_string()),
    }
}

fn short(text: &str) -> String {
    context::one_line(&text.chars().take(SHOWN_CHARS).collect::<String>())
}

#[cfg(test)]
mod tests;
