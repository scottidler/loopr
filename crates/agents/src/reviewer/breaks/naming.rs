//! Does the output of a failed check show one test as failed? The name has to
//! stand on a line with a failure word: that is how cargo, nextest, pytest,
//! unittest, go, jest, vitest, mocha, node and bun print it.
//!
//! Two tests with the same name in different modules are not told apart.

use crate::check::CheckOutcome;

const WORDS: &[&str] = &["FAILED", "FAIL", "ERROR"];
/// Runners whose tests have free text as their name put one of these first.
const MARKS: &[&str] = &["✕", "✖", "×", "✗", "✘", "●", "(fail)", "not ok"];
const SUITE_SEPARATORS: &[&str] = &[" > ", " › ", " » "];

pub(super) fn shows_failure(check: &CheckOutcome, test: &str) -> bool {
    // The cut can have taken the line out of the short form.
    let full = check
        .persisted_output_path
        .as_ref()
        .and_then(|path| std::fs::read(path).ok())
        .map(|raw| String::from_utf8_lossy(&raw).into_owned());
    let output = without_colors(full.as_deref().unwrap_or(&check.combined_output));
    let test = test.trim();
    let titles = [test, title(test)];
    let name = bare_name(test);
    output.lines().map(str::trim).any(|line| match failed_title(line) {
        Some(title) => titles.iter().any(|wanted| is_title(title, wanted)) || is_title(title, name),
        None => is_named_with_a_word(line, name),
    })
}

/// `walker::tests::a` and `tests/test_x.py::T::a` and `test_x.T.a` are `a`. A
/// title with spaces stays whole.
pub(super) fn bare_name(test: &str) -> &str {
    let name = last_part(test, &["::"]);
    if name.chars().all(|c| is_word(c) || c == '.') {
        last_part(name, &["."])
    } else {
        name
    }
}

/// The title of `a > b` is `b`.
pub(super) fn title(test: &str) -> &str {
    last_part(test, SUITE_SEPARATORS)
}

fn last_part<'a>(name: &'a str, separators: &[&str]) -> &'a str {
    separators
        .iter()
        .filter_map(|s| name.rfind(s).map(|at| at + s.len()))
        .max()
        .map_or(name, |at| &name[at..])
}

/// The rest of a line that starts with a mark, or with `FAIL` in front of a
/// chain of suites.
fn failed_title(line: &str) -> Option<&str> {
    if let Some(rest) = MARKS.iter().find_map(|mark| line.strip_prefix(mark)) {
        // TAP: `not ok 3 - title`
        let numbered = rest.trim_start().trim_start_matches(|c: char| c.is_ascii_digit());
        return Some(numbered.trim_start().strip_prefix("- ").unwrap_or(rest).trim());
    }
    // mocha: `1) title`
    if let Some((number, rest)) = line.split_once(") ")
        && !number.is_empty()
        && number.chars().all(|c| c.is_ascii_digit())
    {
        return Some(rest.trim());
    }
    let rest = line.strip_prefix("FAIL")?;
    SUITE_SEPARATORS.iter().any(|s| rest.contains(s)).then(|| rest.trim())
}

/// `printed` is `wanted`, or ends with it behind its suites. A duration at the
/// end does not count.
fn is_title(printed: &str, wanted: &str) -> bool {
    !wanted.is_empty()
        && [printed, without_duration(printed)].iter().any(|title| {
            title
                .strip_suffix(wanted)
                .is_some_and(|before| before.is_empty() || SUITE_SEPARATORS.iter().any(|s| before.ends_with(s)))
        })
}

/// `title (5 ms)`, `title [0.12ms]` and `title 5ms` without the time.
fn without_duration(title: &str) -> &str {
    let bare = title.trim_end_matches([')', ']']);
    let Some(bare) = bare.strip_suffix("ms").or_else(|| bare.strip_suffix('s')) else {
        return title;
    };
    let number = bare.trim_end();
    let before = number.trim_end_matches(|c: char| c.is_ascii_digit() || c == '.');
    if before.len() == number.len() {
        return title;
    }
    before.trim_end_matches(['(', '[']).trim_end()
}

fn is_named_with_a_word(line: &str, name: &str) -> bool {
    if name.is_empty() {
        return false;
    }
    line.match_indices(name).any(|(at, _)| {
        let (before, after) = (&line[..at], &line[at + name.len()..]);
        // The name itself can hold the word.
        !before.ends_with(is_word) && ends_a_name(after) && (has_failure_word(before) || has_failure_word(after))
    })
}

/// What follows is not more of a name: a longer test, a file, a module. A
/// parameter in brackets and an `rstest` case belong to the test.
fn ends_a_name(after: &str) -> bool {
    match after.chars().next() {
        None => true,
        Some(':') => !after.starts_with("::") || after.starts_with("::case_"),
        Some(c) => c.is_whitespace() || matches!(c, '[' | '(' | ')'),
    }
}

fn has_failure_word(text: &str) -> bool {
    text.split(|c: char| !is_word(c)).any(|word| WORDS.contains(&word))
}

fn without_colors(output: &str) -> String {
    let mut plain = String::with_capacity(output.len());
    let mut chars = output.chars();
    while let Some(c) = chars.next() {
        if c != '\u{1b}' {
            plain.push(c);
        } else if chars.next() == Some('[') {
            // Ends with the first letter.
            let _ = chars.by_ref().find(char::is_ascii_alphabetic);
        }
    }
    plain
}

fn is_word(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

#[cfg(test)]
mod tests;
