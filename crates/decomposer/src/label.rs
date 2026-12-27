//! Lines of the form "**Model:** opus", which a planning doc uses for what it
//! says about itself or about a phase.

/// What a planning doc says about a phase in such a line. With another label the
/// line can be a task.
const PHASE_LABELS: &[&str] = &["depends on", "model", "part", "repo", "repos"];

/// The label in lower case, and its value. A value ends where the next bold label
/// on the same line begins.
pub(crate) fn label_value(line: &str) -> Option<(String, &str)> {
    const MARKUP: [char; 3] = ['*', '_', ' '];
    let (label, value) = line.split_once(':')?;
    let value = value.trim_start_matches(MARKUP);
    let value = value.split(" **").next().unwrap_or_default();
    Some((label.trim_matches(MARKUP).to_lowercase(), value.trim_matches(MARKUP)))
}

/// The value of the first line in `text` with this label. A later line counts only
/// when its label is bold: a wrapped sentence can have a colon too.
pub(crate) fn value_of<'a>(text: &'a str, labels: &[&str]) -> Option<&'a str> {
    let lines = text.lines().enumerate();
    let mut labelled = lines
        .filter(|(at, line)| *at == 0 || line.starts_with("**"))
        .filter_map(|(_, line)| label_value(line));
    labelled
        .find(|(label, _)| labels.contains(&label.as_str()))
        .map(|(_, value)| value)
}

pub(crate) fn is_about_the_phase(line: &str) -> bool {
    label_value(line).is_some_and(|(label, _)| PHASE_LABELS.contains(&label.as_str()))
}

#[cfg(test)]
mod tests;
