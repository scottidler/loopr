//! Finding action arrays in the free text of a model. The Director answers with
//! a JSON array of actions, which can be wrapped in a markdown fence or in prose.
//!
//! Only the first action array in a reply is accepted. Later ones are
//! counted into a [`DropReport`] and never executed: a model can write
//! an invented tool result between two arrays, and the actions after it
//! rest on output no tool produced.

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

    pub(crate) fn count(&mut self, kinds: impl IntoIterator<Item = &'static str>) {
        let before = self.kinds.len();
        self.kinds.extend(kinds);
        self.arrays += 1;
        self.actions += self.kinds.len() - before;
    }
}

/// The arrays of objects in `input`, in order and none inside another. An array
/// that never closes runs to the end, so that what stands in it is not taken for
/// a list of its own.
pub(crate) fn object_arrays(input: &str) -> Vec<&str> {
    let mut found = Vec::new();
    let mut from = 0;
    for (start, _) in input.match_indices('[') {
        if start < from || !input[start + 1..].trim_start().starts_with('{') {
            continue;
        }
        let block = extract_array_substring_from(input, start).unwrap_or(&input[start..]);
        from = start + block.len();
        found.push(block);
    }
    found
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
fn extract_array_substring_from(input: &str, start: usize) -> Option<&str> {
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
