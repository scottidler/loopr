//! Does a config file still parse? Only its syntax is checked, never what it means, and
//! what comes out is a note: a test can need a broken file. In doubt there is no note.

use std::path::Path;

use serde::Deserialize;
use serde::de::IgnoredAny;

/// A longer file is not parsed. No config that a person writes is as long.
pub const MAX_BYTES: usize = 1024 * 1024;

const MAX_ERROR_CHARS: usize = 300;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Format {
    Json,
    Yaml,
    Toml,
}

/// The file before a change.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Before {
    Nothing,
    Text(Vec<u8>),
    /// It is no config file, too long or not readable, so nobody can say whether it parsed.
    Unknown,
}

/// How far a file is from being fine. A change that makes it worse is worth a note.
#[derive(Debug, Clone, PartialEq, Eq)]
enum State {
    Fine,
    /// JSON whose only fault is what some tools take: comments and commas at the end.
    WithComments(String),
    Broken(String),
}

impl State {
    fn rank(&self) -> u8 {
        match self {
            Self::Fine => 0,
            Self::WithComments(_) => 1,
            Self::Broken(_) => 2,
        }
    }
}

/// Whether `path` is a file that [`note`] can say anything about.
pub fn is_config(path: &Path) -> bool {
    format_of(path).is_some()
}

fn format_of(path: &Path) -> Option<Format> {
    match path.extension()?.to_str()?.to_lowercase().as_str() {
        "json" => Some(Format::Json),
        "yaml" | "yml" => Some(Format::Yaml),
        "toml" => Some(Format::Toml),
        _ => None,
    }
}

/// What stands at `path`, read only when [`note`] needs it. It never fails, because a write
/// does not depend on it.
pub(crate) async fn before_a_write(path: &Path) -> Before {
    if !is_config(path) {
        return Before::Unknown;
    }
    match tokio::fs::metadata(path).await {
        Ok(found) if found.is_file() && found.len() <= MAX_BYTES as u64 => {
            tokio::fs::read(path).await.map_or(Before::Unknown, Before::Text)
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Before::Nothing,
        _ => Before::Unknown,
    }
}

/// What a change has broken in the syntax of the config file at `path`: the error of the
/// parser with its line, on one line. `None` when the file parses, when it did not parse
/// before either, and when nobody can say.
pub fn note(path: &Path, before: &Before, after: &[u8]) -> Option<String> {
    let format = format_of(path)?;
    let after = state(format, after)?;
    let before = match before {
        Before::Nothing => State::Fine,
        Before::Text(text) => state(format, text)?,
        Before::Unknown => return None,
    };
    if after.rank() <= before.rank() {
        return None;
    }
    match after {
        State::Fine => None,
        State::WithComments(why) => Some(format!(
            "this file is JSON only with comments or commas at the end of a list, which not every tool takes: {why}"
        )),
        State::Broken(why) => {
            let format = format!("{format:?}").to_uppercase();
            Some(format!("this file does not parse as {format}: {why}"))
        }
    }
}

/// `None` when nobody can say: a file that is too long, or a template of something.
fn state(format: Format, text: &[u8]) -> Option<State> {
    if text.len() > MAX_BYTES {
        return None;
    }
    let text = match std::str::from_utf8(text) {
        Ok(text) => text,
        Err(e) => {
            let line = text[..e.valid_up_to()].iter().filter(|byte| **byte == b'\n').count() + 1;
            return Some(State::Broken(format!("it is not UTF-8 at line {line}")));
        }
    };
    let Err(why) = parse(format, text) else {
        return Some(State::Fine);
    };
    // Beyond what the parser takes: that says nothing about the file.
    if is_a_template(text)
        || ["recursion", "repetition limit"]
            .iter()
            .any(|limit| why.contains(limit))
    {
        return None;
    }
    let why: String = why
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .chars()
        .take(MAX_ERROR_CHARS)
        .collect();
    let is_with_comments =
        format == Format::Json && serde_json::from_str::<IgnoredAny>(&without_comments(text)).is_ok();
    Some(match is_with_comments {
        true => State::WithComments(why),
        false => State::Broken(why),
    })
}

fn parse(format: Format, text: &str) -> Result<(), String> {
    match format {
        Format::Json => serde_json::from_str::<IgnoredAny>(text)
            .map(drop)
            .map_err(|e| e.to_string()),
        // One file can have several documents.
        Format::Yaml => serde_yaml::Deserializer::from_str(text)
            .try_for_each(|document| IgnoredAny::deserialize(document).map(drop))
            .map_err(|e| e.to_string()),
        Format::Toml => toml::from_str::<toml::Table>(text).map(drop).map_err(|e| {
            let line = e.span().map(|span| text[..span.start].matches('\n').count() + 1);
            let at = line.map(|line| format!(" at line {line}")).unwrap_or_default();
            format!("{}{at}", e.message())
        }),
    }
}

/// Whether `text` has a mark of Jinja, Go, Handlebars or ERB outside of `${{ }}`, which is
/// plain text to YAML. What comes out of the template is the config, and not this file.
fn is_a_template(text: &str) -> bool {
    let is_expression = |(at, _): (usize, &str)| {
        let rest = text[at + 2..].trim_start_matches(['-', '~', '{', ' ']);
        let begins =
            rest.starts_with(|c: char| c.is_alphabetic() || matches!(c, '.' | '$' | '_' | '#' | '/' | '>' | '!'));
        begins && !text[..at].ends_with('$') && rest.contains("}}")
    };
    text.contains("{%") || text.contains("<%") || text.match_indices("{{").any(is_expression)
}

/// JSON without `//` and `/* */`, and without the comma before a closing bracket.
fn without_comments(text: &str) -> String {
    let mut plain = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(c) = rest.chars().next() {
        let taken = if c == '"' {
            let end = string_end(rest);
            plain.push_str(&rest[..end]);
            end
        } else if rest.starts_with("//") {
            rest.find('\n').unwrap_or(rest.len())
        } else if rest.starts_with("/*") {
            rest.find("*/").map_or(rest.len(), |end| end + 2)
        } else {
            if matches!(c, ']' | '}') {
                let end = plain.trim_end();
                if end.ends_with(',') {
                    plain.truncate(end.len() - 1);
                }
            }
            plain.push(c);
            c.len_utf8()
        };
        rest = &rest[taken..];
    }
    plain
}

/// The length of the string at the start of `text`, with its quotation marks.
fn string_end(text: &str) -> usize {
    let mut is_escaped = false;
    for (at, c) in text.char_indices().skip(1) {
        match c {
            _ if is_escaped => is_escaped = false,
            '\\' => is_escaped = true,
            '"' => return at + 1,
            _ => {}
        }
    }
    text.len()
}

#[cfg(test)]
mod tests;
