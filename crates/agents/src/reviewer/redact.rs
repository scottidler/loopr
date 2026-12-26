//! Keeps what a path-deny pattern names out of the logs.

/// Redact `text` against a list of path-deny patterns. A line containing
/// any pattern as a substring is replaced with `[redacted: pattern=<p>]`.
pub(super) fn redact_paths(text: &str, patterns: &[String]) -> String {
    if patterns.is_empty() {
        return text.to_string();
    }
    text.lines()
        .map(|line| match patterns.iter().find(|p| line.contains(p.as_str())) {
            Some(p) => format!("[redacted: pattern={p}]"),
            None => line.to_string(),
        })
        .collect::<Vec<_>>()
        .join("\n")
}

#[cfg(test)]
mod tests;
