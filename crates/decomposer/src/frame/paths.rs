//! The paths of a phase. A path in its text is no permission: the model says whether
//! the phase changes it, reads it or only mentions it.

use std::collections::{BTreeSet, HashSet};

use domain::SortedPath;

use crate::decompose::invalid_scope_path;

/// The paths in backticks in `texts`: words with a `/` whose last part is a file with
/// an ending, or empty as in `src/doc/`. A name without a folder counts when one of
/// `files` has it, because `ctx.update` is written the same way as `page.rs`.
pub(super) fn named_paths<'a>(texts: impl Iterator<Item = &'a str>, files: &[String]) -> Vec<String> {
    let names: HashSet<&str> = files.iter().filter_map(|file| file.rsplit('/').next()).collect();
    let mut paths = Vec::new();
    for text in texts {
        for path in text.split('`').skip(1).step_by(2).flat_map(str::split_whitespace) {
            // "src/doc.rs:12", "src/doc.rs:read_doc(text)".
            let path = path.split(':').next().unwrap_or_default();
            let path = path.trim_matches(|c| matches!(c, '"' | '\'' | '(' | ')' | ',' | ';'));
            let path = path.strip_prefix("./").unwrap_or(path).trim_end_matches('.');
            if (is_path(path) || names.contains(path)) && !paths.iter().any(|known| known == path) {
                paths.push(path.to_string());
            }
        }
    }
    paths
}

fn is_path(text: &str) -> bool {
    let is_plain = |c: char| c.is_alphanumeric() || matches!(c, '/' | '.' | '-' | '_' | '+' | '@');
    let Some((_, file)) = text.rsplit_once('/') else {
        return false;
    };
    let is_inside = !text.starts_with(['/', '-']) && !text.split('/').any(|part| part == "..");
    is_inside && text.chars().all(is_plain) && (file.is_empty() || file.contains('.'))
}

/// One entry per path. The second list has the paths with two uses.
pub(super) fn sort_paths(paths: Vec<SortedPath>) -> (Vec<SortedPath>, BTreeSet<String>) {
    let mut sorted: Vec<SortedPath> = Vec::new();
    let mut unclear = BTreeSet::new();
    for entry in paths {
        let path = entry.path.trim();
        let path = path.strip_prefix("./").unwrap_or(path).to_string();
        match sorted.iter().find(|known| known.path == path) {
            Some(known) if known.purpose != entry.purpose => {
                unclear.insert(path);
            }
            Some(_) => {}
            None => sorted.push(SortedPath {
                path,
                purpose: entry.purpose,
            }),
        }
    }
    (sorted, unclear)
}

/// Whether the reply says what `named` is for. The doc can leave out the first
/// folders, and a folder in one of them can stand for what is in it in the other.
pub(super) fn is_sorted(named: &str, sorted: &[SortedPath]) -> bool {
    let named = format!("/{}/", named.trim_matches('/'));
    sorted.iter().any(|entry| {
        let path = format!("/{}/", entry.path.trim_matches('/'));
        path.contains(&named) || named.contains(&path)
    })
}

/// Why a Work cannot get `path` as one that it changes.
pub(super) fn invalid_change(path: &str) -> Option<&'static str> {
    if path.trim_matches(['.', '/']).is_empty() {
        return Some("it names no file");
    }
    if path.contains('*') {
        return Some("a wildcard matches nothing (name each file, or a folder with `/` at its end)");
    }
    if [".git/", ".loopr/"]
        .iter()
        .any(|own| format!("{path}/").starts_with(own))
    {
        return Some("it belongs to git or to loopr");
    }
    invalid_scope_path(path)
}

#[cfg(test)]
mod tests;
