//! Finding action arrays in the free text of a model. The Director answers with
//! a JSON array of actions, which can be wrapped in a markdown fence or in prose.
//!
//! Only the first action array in a reply is accepted. Later ones are
//! counted into a [`DropReport`] and never executed: a model can write
//! an invented tool result between two arrays, and the actions after it
//! rest on output no tool produced.

use serde::de::DeserializeOwned;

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
