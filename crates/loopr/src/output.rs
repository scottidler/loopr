//! Output formatting for CLI verbs that return structured data.
//!
//! JSON, YAML and text. Text is the form for a person: the timeline of
//! `logs trace`, and the same as YAML for every other verb. Default is chosen based on whether stdout
//! is a TTY: YAML for interactive (readable), JSON for pipes (script-friendly).
//! An explicit `--output <fmt>` always wins. See
//! `docs/design/2026-04-23-cli-plumbing-shape.md` §Data Model / Output format.

use std::io::IsTerminal;

use serde::Serialize;

/// Output format for data-returning CLI verbs.
///
/// `clap::ValueEnum` lets the names parse directly, as in `--output json`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, clap::ValueEnum)]
#[clap(rename_all = "lower")]
pub enum Format {
    Json,
    Yaml,
    Text,
}

impl Format {
    /// Resolve the effective format. Explicit flag wins; otherwise the TTY
    /// status of stdout picks: Yaml for interactive, Json for pipes.
    pub fn resolve(explicit: Option<Format>) -> Format {
        resolve_inner(explicit, std::io::stdout().is_terminal())
    }

    /// [`Format::resolve`] for a verb whose text form is its own: Text for
    /// interactive, Json for pipes.
    pub fn resolve_text(explicit: Option<Format>) -> Format {
        explicit.unwrap_or(match Format::resolve(None) {
            Format::Json => Format::Json,
            Format::Yaml | Format::Text => Format::Text,
        })
    }
}

fn resolve_inner(explicit: Option<Format>, stdout_is_tty: bool) -> Format {
    explicit.unwrap_or(if stdout_is_tty { Format::Yaml } else { Format::Json })
}

/// Render a `Serialize` value as either JSON or YAML.
pub fn render<T: Serialize>(value: &T, fmt: Format) -> Result<String, OutputError> {
    match fmt {
        Format::Json => serde_json::to_string_pretty(value)
            .map(|json| for_a_terminal(&json))
            .map_err(OutputError::Json),
        Format::Yaml | Format::Text => serde_yaml::to_string(value).map_err(OutputError::Yaml),
    }
}

/// `json` with the control characters escaped that JSON allows as they are: a terminal
/// can take them for a command. The data stays the same.
pub(crate) fn for_a_terminal(json: &str) -> String {
    let mut out = String::with_capacity(json.len());
    for c in json.chars() {
        match c {
            '\u{7f}'..='\u{9f}' => out.push_str(&format!("\\u{:04x}", u32::from(c))),
            c => out.push(c),
        }
    }
    out
}

/// Errors producible by [`render`].
#[derive(thiserror::Error, Debug)]
pub enum OutputError {
    #[error("json render: {0}")]
    Json(#[from] serde_json::Error),
    #[error("yaml render: {0}")]
    Yaml(#[from] serde_yaml::Error),
}

#[cfg(test)]
mod tests;
