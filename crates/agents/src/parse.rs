//! Parse an LLM free-form response into a `Vec<AgentAction>`.
//!
//! The LLM is asked to return a JSON array of actions. In practice
//! the response may:
//! - be wrapped in a ```json ... ``` markdown fence
//! - be preceded or followed by prose the model "helpfully" added
//! - use `"action"` instead of the canonical `"type"` discriminator
//!
//! `parse_actions` handles each of these: strip fences, normalize
//! the discriminator, try direct deserialization, then fall back to
//! balanced-bracket scanning to locate a JSON array embedded in
//! prose. `rfind(']')` would be wrong: it greedily captures any
//! trailing `]` in surrounding text.
//!
//! Only the first action array in a reply is accepted. Later ones are
//! counted into a [`DropReport`] and never executed: a model can write
//! an invented tool result between two arrays, and the actions after it
//! rest on output no tool produced.
//!
//! A reply that was cut off at the output limit goes to
//! `parse_cut_off_actions` instead.

use serde::de::DeserializeOwned;
use tracing::{debug, instrument};

use crate::action::AgentAction;

#[derive(Debug, thiserror::Error)]
pub enum ParseError {
    #[error("response contained no JSON array")]
    NoArrayFound,
    #[error("parsed array was empty")]
    EmptyArray,
    #[error("JSON deserialization failed: {0}")]
    Serde(String),
    #[error("the first action was not complete")]
    NoCompleteAction,
}

/// The accepted actions of a reply, plus what the reply held beyond them.
#[derive(Debug)]
pub struct Parsed<A> {
    pub actions: Vec<A>,
    pub dropped: DropReport,
}

/// Action arrays found after the accepted one. None of them run.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct DropReport {
    pub arrays: usize,
    pub actions: usize,
    /// Kind of every dropped action, in reply order.
    pub kinds: Vec<&'static str>,
}

impl DropReport {
    pub fn is_empty(&self) -> bool {
        self.arrays == 0
    }
}

/// Parse an LLM response string into its first array of `AgentAction`.
///
/// Pipeline:
/// 1. Strip markdown code fences (` ```json ` / ` ``` `) if present.
/// 2. Normalize `"action"` key to `"type"`.
/// 3. Try to deserialize the full stripped string.
/// 4. On failure, extract a JSON array via balanced-bracket scan.
/// 5. Try to deserialize the extracted substring.
/// 6. Count the action arrays that follow the accepted one.
///
/// Returns `Err(EmptyArray)` if parsing succeeds but the array has
/// zero elements (the LLM emitted nothing actionable).
#[instrument(level = "debug", skip_all, fields(raw_chars = raw.len(), action_count = tracing::field::Empty), err)]
pub fn parse_actions(raw: &str) -> Result<Parsed<AgentAction>, ParseError> {
    let stripped = strip_markdown_fences(raw);
    let normalized = normalize_action_key(stripped);
    let span = tracing::Span::current();

    if let Ok(actions) = serde_json::from_str::<Vec<AgentAction>>(&normalized) {
        let actions = finalize(actions)?;
        span.record("action_count", actions.len());
        debug!(action_count = actions.len(), path = "direct", "parse: actions parsed");
        return Ok(Parsed {
            actions,
            dropped: DropReport::default(),
        });
    }

    // Scan every `[` position in order; first that yields a balanced
    // substring parsing cleanly as `Vec<AgentAction>` wins. A single
    // `[` position is not enough: prose like "The result [is good]:
    // [...]" has a bracket-balanced non-array before the real one.
    //
    // `normalize_action_key` is re-applied per candidate (not just to
    // the whole `stripped` body above): when the whole response fails
    // to parse as JSON (because of surrounding prose), the earlier
    // whole-body normalization was a no-op, so any legacy `"action"`
    // key in the isolated candidate still needs renaming here, once
    // it is standalone valid JSON.
    let mut last_serde_err: Option<String> = None;
    for start in bracket_start_positions(&normalized) {
        if let Some(candidate) = extract_array_substring_from(&normalized, start) {
            match serde_json::from_str::<Vec<AgentAction>>(&normalize_action_key(candidate)) {
                Ok(actions) => {
                    let actions = finalize(actions)?;
                    span.record("action_count", actions.len());
                    debug!(
                        action_count = actions.len(),
                        path = "extracted",
                        "parse: actions parsed"
                    );
                    let dropped = count_later_arrays(
                        &normalized,
                        start + candidate.len(),
                        |block| serde_json::from_str::<Vec<AgentAction>>(&normalize_action_key(block)).ok(),
                        AgentAction::kind,
                    );
                    return Ok(Parsed { actions, dropped });
                }
                Err(e) => last_serde_err = Some(e.to_string()),
            }
        }
    }

    if let Some(msg) = last_serde_err {
        return Err(ParseError::Serde(msg));
    }

    Err(ParseError::NoArrayFound)
}

/// The complete actions at the start of a reply that was cut off, never an empty
/// list. All or nothing: a complete object that is no action, or anything but a
/// comma between two objects, is an error, as in a complete reply.
///
/// The first `{` of the text has to follow a `[`, or nothing runs. `parse_actions`
/// tries every `[`, and here it could find a smaller array inside an unfinished
/// object, for example in the content of a file. Prose with a `{` before the
/// array is refused for that reason too.
#[instrument(level = "debug", skip_all, fields(raw_chars = raw.len()), err)]
pub(crate) fn parse_cut_off_actions(raw: &str) -> Result<Vec<AgentAction>, ParseError> {
    let mut rest = raw
        .find('{')
        .filter(|&at| raw[..at].trim_end().ends_with('['))
        .map(|at| &raw[at..])
        .ok_or(ParseError::NoArrayFound)?;
    let mut actions = Vec::new();
    while rest.starts_with('{') {
        let mut objects = serde_json::Deserializer::from_str(rest).into_iter::<serde_json::Value>();
        let mut object = match objects.next() {
            Some(Ok(object)) => object,
            Some(Err(e)) if !e.is_eof() => return Err(ParseError::Serde(e.to_string())),
            _ => break,
        };
        rename_top_level_action_keys(&mut object);
        actions.push(serde_json::from_value(object).map_err(|e| ParseError::Serde(e.to_string()))?);

        let after = rest[objects.byte_offset()..].trim_start();
        if after.is_empty() || after.starts_with(']') {
            break;
        }
        rest = after
            .strip_prefix(',')
            .map(str::trim_start)
            .filter(|next| next.is_empty() || next.starts_with('{'))
            .ok_or_else(|| ParseError::Serde("expected `,` and an object, or `]`, after an action".to_string()))?;
    }
    if actions.is_empty() {
        return Err(ParseError::NoCompleteAction);
    }
    debug!(action_count = actions.len(), "parse: actions of a cut-off reply parsed");
    Ok(actions)
}

pub(crate) fn bracket_start_positions(input: &str) -> impl Iterator<Item = usize> + '_ {
    input
        .char_indices()
        .filter_map(|(i, c)| if c == '[' { Some(i) } else { None })
}

/// Count the non-empty action arrays that start at or after byte offset
/// `from`. A counted array is skipped whole, so an array nested inside
/// one of its actions' input is never counted on its own.
pub(crate) fn count_later_arrays<A: DeserializeOwned>(
    input: &str,
    mut from: usize,
    decode: impl Fn(&str) -> Option<Vec<A>>,
    kind: impl Fn(&A) -> &'static str,
) -> DropReport {
    let mut report = DropReport::default();
    for start in bracket_start_positions(input) {
        if start < from {
            continue;
        }
        let Some(block) = extract_array_substring_from(input, start) else {
            continue;
        };
        let Some(actions) = decode(block).filter(|a| !a.is_empty()) else {
            continue;
        };
        from = start + block.len();
        report.arrays += 1;
        report.actions += actions.len();
        report.kinds.extend(actions.iter().map(&kind));
    }
    report
}

/// Parse a single action (used by the correctable-tool-error
/// re-prompt path: the LLM is asked for exactly one corrected
/// action, not an array).
#[instrument(level = "debug", skip_all, fields(raw_chars = raw.len()), err)]
pub fn parse_one(raw: &str) -> Result<AgentAction, ParseError> {
    let stripped = strip_markdown_fences(raw);
    let normalized = normalize_action_key(stripped);
    if let Ok(action) = serde_json::from_str::<AgentAction>(&normalized) {
        return Ok(action);
    }
    // Fall back to array-parse and take the first element if the LLM
    // ignored our instruction and emitted an array anyway.
    let parsed = parse_actions(raw)?;
    parsed.actions.into_iter().next().ok_or(ParseError::EmptyArray)
}

fn finalize(actions: Vec<AgentAction>) -> Result<Vec<AgentAction>, ParseError> {
    if actions.is_empty() { Err(ParseError::EmptyArray) } else { Ok(actions) }
}

/// Strip ``` ```json ... ``` ``` and ``` ``` ... ``` ``` fences, if
/// present, returning the inner content trimmed of surrounding
/// whitespace. A fence-less input is returned as-is (trimmed).
pub(crate) fn strip_markdown_fences(raw: &str) -> &str {
    let trimmed = raw.trim();
    if let Some(rest) = trimmed.strip_prefix("```json") {
        let rest = rest.trim_start_matches(char::is_whitespace);
        if let Some(inner) = rest.strip_suffix("```") {
            return inner.trim();
        }
    }
    if let Some(rest) = trimmed.strip_prefix("```") {
        let rest = rest.trim_start_matches(char::is_whitespace);
        if let Some(inner) = rest.strip_suffix("```") {
            return inner.trim();
        }
    }
    trimmed
}

/// Rename the legacy `"action"` discriminator key to `"type"` on the
/// top-level action object(s) only. The LLM sometimes emits the v3 key
/// name; serde's tag discriminator expects `type`.
///
/// JSON-aware, not a blind string replace: `input` is parsed to a
/// `serde_json::Value` and only each top-level object's own `"action"`
/// key is renamed (an array of action objects, or a single action
/// object). Nested content is never touched, so a `run_tool` action
/// whose `input` writes a file containing the literal text `"action":`
/// (e.g. this very module's own doc comments, or any JSON/code the
/// implementer is writing) survives byte-for-byte. A prior blind
/// `input.replace("\"action\":", "\"type\":")` corrupted exactly that
/// case: every occurrence of the substring anywhere in the response,
/// including inside quoted file content, was rewritten.
///
/// Returns `input` unchanged (as an owned `String`) when it does not
/// parse as JSON at all - e.g. the model wrapped the array in prose.
/// Callers that later isolate a JSON substring via balanced-bracket
/// extraction (see `bracket_start_positions` / `extract_array_substring_from`)
/// re-apply this function to that substring, where it will parse
/// cleanly once isolated from the surrounding prose.
fn normalize_action_key(input: &str) -> String {
    let Ok(mut value) = serde_json::from_str::<serde_json::Value>(input) else {
        return input.to_string();
    };
    rename_top_level_action_keys(&mut value);
    serde_json::to_string(&value).unwrap_or_else(|_| input.to_string())
}

/// Rename `"action"` -> `"type"` on the object itself, or on every
/// object in a top-level array. Never descends into nested objects or
/// arrays (tool-input payloads), which may legitimately carry
/// unrelated `action`/`type` keys of their own.
fn rename_top_level_action_keys(value: &mut serde_json::Value) {
    match value {
        serde_json::Value::Object(map) => {
            if let Some(v) = map.remove("action") {
                map.insert("type".to_string(), v);
            }
        }
        serde_json::Value::Array(items) => {
            for item in items {
                if let serde_json::Value::Object(map) = item
                    && let Some(v) = map.remove("action")
                {
                    map.insert("type".to_string(), v);
                }
            }
        }
        _ => {}
    }
}

/// Locate the first well-balanced `[ ... ]` substring starting at
/// byte offset `start`. Scans character-by-character, tracking
/// bracket depth and ignoring brackets inside string literals.
/// Returns the substring (including outer brackets) on success.
pub(crate) fn extract_array_substring_from(input: &str, start: usize) -> Option<&str> {
    let bytes = input.as_bytes();
    if start >= bytes.len() || bytes[start] != b'[' {
        return None;
    }
    let mut depth: i32 = 0;
    let mut in_string = false;
    let mut escaped = false;
    for (i, &c) in bytes.iter().enumerate().skip(start) {
        if in_string {
            if escaped {
                escaped = false;
                continue;
            }
            if c == b'\\' {
                escaped = true;
            } else if c == b'"' {
                in_string = false;
            }
            continue;
        }
        match c {
            b'"' => in_string = true,
            b'[' => depth += 1,
            b']' => {
                depth -= 1;
                if depth == 0 {
                    return Some(&input[start..=i]);
                }
            }
            _ => {}
        }
    }
    None
}

#[cfg(test)]
mod tests;
