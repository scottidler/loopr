//! Text of a model or of a check is data. These put it into a summary so that
//! it cannot pass for a heading and cannot close a code fence.

use context::{dynamic_fence, one_line};

/// Prose on one line, behind a list marker or a label.
pub(super) fn inline(text: &str) -> String {
    let line = one_line(text.trim());
    let mut out = String::with_capacity(line.len());
    let digits = line.len() - line.trim_start_matches(|c: char| c.is_ascii_digit()).len();
    for (at, c) in line.char_indices() {
        let opens_a_block = (at == 0 && "#>~-+*=_|".contains(c)) || (digits > 0 && at == digits && ".)".contains(c));
        // A backtick can open a fence, and `<` raw HTML such as `<h1>`.
        if opens_a_block || "\\`<[]".contains(c) {
            out.push('\\');
        }
        out.push(c);
    }
    out
}

/// A name or a path as a code span.
pub(super) fn code(text: &str) -> String {
    let line = one_line(text);
    if line.is_empty() {
        return "(none)".to_string();
    }
    let longest = line.split(|c| c != '`').map(str::len).max().unwrap_or(0);
    let marks = "`".repeat(longest + 1);
    let pad = if line.starts_with('`') || line.ends_with('`') { " " } else { "" };
    format!("{marks}{pad}{line}{pad}{marks}")
}

/// Every line ending that Markdown knows is one here, so that no line of
/// `text` comes without the mark in front of it.
fn lines(text: &str) -> impl Iterator<Item = String> + '_ {
    let text = text.strip_suffix('\n').unwrap_or(text);
    text.split('\n')
        .flat_map(|line| line.strip_suffix('\r').unwrap_or(line).split('\r'))
        .map(|line| line.split('\t').map(one_line).collect::<Vec<_>>().join("\t"))
}

/// A text of several lines, fenced and with its control characters escaped.
pub(super) fn block(text: &str) -> String {
    dynamic_fence(&lines(text).collect::<Vec<_>>().join("\n"))
}

/// The edit as removed and added lines, fenced, under a list item.
pub(super) fn edit(old: &str, new: &str) -> String {
    let removed = lines(old).map(|line| format!("-{line}"));
    let added = lines(new).map(|line| format!("+{line}"));
    let body = removed.chain(added).collect::<Vec<_>>().join("\n");
    dynamic_fence(&body).lines().map(|line| format!("  {line}\n")).collect()
}

#[cfg(test)]
mod tests;
