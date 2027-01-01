//! Lines of the form "**Model:** opus", which a planning doc uses for what it
//! says about itself or about a phase.

/// What a planning doc says about a phase in such a line. With another label the
/// line can be a task.
const PHASE_LABELS: &[&str] = &["depends on", "model", "part", "repo", "repos"];

/// Known labels with a short value, such as "**Effort:** small". With a longer value, or
/// with any other label, the line can ask for something: "**Task:** Remove secrets."
const SHORT_LABELS: &[&str] = &[
    "branch",
    "complexity",
    "crates",
    "crates touched",
    "date",
    "effort",
    "est",
    "estimate",
    "files",
    "files touched",
    "jira",
    "owner",
    "pr",
    "priority",
    "reviewer",
    "risk",
    "shipped in",
    "size",
    "status",
    "ticket",
    "touches",
    "tracking",
];
const SHORT_VALUE_MAX_WORDS: usize = 3;

/// The label in lower case, and its value. A value ends where the next bold label
/// on the same line begins.
pub(crate) fn label_value(line: &str) -> Option<(String, &str)> {
    const MARKUP: [char; 3] = ['*', '_', ' '];
    let (label, value) = line.split_once(':')?;
    let value = value.trim_start_matches(MARKUP);
    let value = value.split(" **").next().unwrap_or_default();
    Some((label.trim_matches(MARKUP).to_lowercase(), value.trim_matches(MARKUP)))
}

/// The values of these labels in `text`: at its start, and wherever a label is bold. A
/// line can have several, and a wrapped sentence can have a colon too.
pub(crate) fn values_of<'a>(text: &'a str, labels: &[&str]) -> impl Iterator<Item = &'a str> {
    let fields = text.lines().enumerate().flat_map(|(line, words)| {
        let fields = words.split(" **").enumerate();
        fields.filter(move |(at, field)| line == 0 || *at > 0 || field.starts_with("**"))
    });
    let labelled = fields.filter_map(|(_, field)| label_value(field));
    labelled
        .filter(|(label, _)| labels.contains(&label.as_str()))
        .map(|(_, value)| value)
}

pub(crate) fn is_about_the_phase(line: &str) -> bool {
    label_value(line).is_some_and(|(label, _)| PHASE_LABELS.contains(&label.as_str()))
}

/// "model": a label that says something about a phase, whatever its value is.
pub(crate) fn is_phase_label(label: &str) -> bool {
    PHASE_LABELS.contains(&label)
}

/// Whether `line` says something short about its phase and asks for nothing.
pub(crate) fn is_short_note(line: &str) -> bool {
    label_value(line).is_some_and(|(label, value)| {
        SHORT_LABELS.contains(&label.as_str()) && value.split_whitespace().count() <= SHORT_VALUE_MAX_WORDS
    })
}

#[cfg(test)]
mod tests;
