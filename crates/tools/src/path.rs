//! Which paths a Work may get as one that it changes. A decomposition may name folders
//! ([`invalid_change`]), a request for more files may not ([`invalid_file`]).

use std::io;
use std::path::{Component, Path};

use crate::builtin::path::canonicalize_relaxed;

const NO_FILE: &str = "it names no file";
const NOT_OURS: &str = "it belongs to git or to loopr";
pub const THROUGH_A_LINK: &str = "a folder in it is a symbolic link (write the path that the link leads to)";

/// What stands at a path.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Found {
    Nothing,
    File,
    Folder,
    Link,
}

/// What stands at `path` below `root`. A link is not followed, at the end of `path`.
pub fn on_disk(root: &Path, path: &str) -> io::Result<Found> {
    match root.join(path).symlink_metadata() {
        Ok(found) if found.is_symlink() => Ok(Found::Link),
        Ok(found) if found.is_dir() => Ok(Found::Folder),
        Ok(_) => Ok(Found::File),
        Err(e) if matches!(e.kind(), io::ErrorKind::NotFound | io::ErrorKind::NotADirectory) => Ok(Found::Nothing),
        Err(e) => Err(e),
    }
}

/// The name of `path` below `root` as git has it, when a tool is asked to write there: the
/// file tools follow links in the folders above it. `None` when it leads out of `root`.
pub fn name_below(root: &Path, path: &str) -> Option<String> {
    let written = canonicalize_relaxed(&root.join(path));
    let root = root.canonicalize().ok()?;
    let name = written.strip_prefix(root).ok()?;
    name.to_str().map(str::to_string)
}

/// Reject a scope entry that cannot be a repo-relative forward-slash path. Returns a
/// static reason on rejection.
pub fn invalid_scope_path(path: &str) -> Option<&'static str> {
    if path.contains('\\') {
        return Some("backslash path separator (use forward slashes)");
    }
    let parts = Path::new(path);
    if parts.is_absolute() || path.starts_with('~') {
        return Some("absolute path (must be repo-relative)");
    }
    if parts.components().any(|c| matches!(c, Component::ParentDir)) {
        return Some("parent-directory traversal (`..`)");
    }
    None
}

/// Why a decomposition cannot give a Work `path` as one that it changes. A folder is
/// possible, with a `/` at its end. `is_folder` says whether a path is one.
pub fn invalid_change(path: &str, is_folder: impl Fn(&str) -> bool, target: &Path) -> Option<&'static str> {
    if names_nothing(path) {
        return Some(NO_FILE);
    }
    if path.contains('*') {
        return Some("a wildcard matches nothing (name each file, or a folder with `/` at its end)");
    }
    if is_of_git_or_loopr(path) {
        return Some(NOT_OURS);
    }
    if !path.ends_with('/') && is_folder(path) {
        return Some("it is a folder (put a `/` at its end to allow what is in it)");
    }
    invalid_scope_path(path).or_else(|| goes_through_a_link(path, target).then_some(THROUGH_A_LINK))
}

/// Why nobody can add `path` to the files of a Work: it is no single file inside the repo,
/// or the file tools refuse it because of `denied`. `found` says what stands at a path,
/// so that this works on a commit too. What cannot be told is refused.
pub fn invalid_file(path: &str, denied: &[String], found: impl Fn(&str) -> io::Result<Found>) -> Option<String> {
    let refused = |why: &str| Some(why.to_string());
    if names_nothing(path) {
        return refused(NO_FILE);
    }
    if path.contains('*') {
        return refused("a wildcard matches nothing (name each file)");
    }
    if path.ends_with('/') {
        return refused("it is a folder (name each file)");
    }
    if let Some(why) = invalid_scope_path(path) {
        return refused(why);
    }
    // Git writes a path in one way, and the list of files is compared with that.
    if path.split('/').any(|part| part.is_empty() || part == ".") {
        return refused("a part of it is empty or `.` (write it as git does)");
    }
    if is_of_git_or_loopr(path) || path.split('/').any(|part| part == ".git") {
        return refused(NOT_OURS);
    }
    if let Some(pattern) = denied.iter().find(|pattern| is_denied(Path::new(path), pattern)) {
        return Some(format!("the file tools refuse every path with `{pattern}` in it"));
    }
    for folder in folders_above(path) {
        match found(folder) {
            Ok(Found::Link) => return refused(THROUGH_A_LINK),
            Ok(_) => {}
            Err(e) => return Some(cannot_tell(folder, &e)),
        }
    }
    match found(path) {
        Ok(Found::Link) => refused("it is a symbolic link (name the file that it leads to)"),
        Ok(Found::Folder) => refused("it is a folder (name each file)"),
        Ok(Found::File | Found::Nothing) => None,
        Err(e) => Some(cannot_tell(path, &e)),
    }
}

/// Whether `text`, a sentence of a plan, names the file at `path` or a folder above it.
/// A path in it can leave out the first folders and can have wildcards. A single word
/// without an ending or a `/` is a name only as code: `docs`, and not "the docs". In doubt
/// this says yes, because a person or a model reads the sentence then.
pub fn is_named_in(text: &str, path: &str) -> bool {
    let parts: Vec<&str> = path.split('/').collect();
    let text = with_wildcards(text);
    text.split('`').enumerate().any(|(at, piece)| {
        let is_code = at % 2 == 1;
        piece
            .split(|c: char| c.is_whitespace() || matches!(c, '(' | ')' | '"' | '\'' | '|' | ',' | ';'))
            .any(|word| word_names(word, is_code, &parts))
    })
}

fn word_names(word: &str, is_code: bool, path: &[&str]) -> bool {
    let word = match word.strip_prefix("**") {
        Some(bold) => bold.strip_suffix("**").unwrap_or(bold),
        None => word,
    };
    let word = word.split(':').next().unwrap_or_default();
    let word = word.trim_end_matches(['.', '!', '?']);
    let word = word.strip_prefix('[').and_then(|w| w.strip_suffix(']')).unwrap_or(word);
    let word = word.strip_prefix("./").unwrap_or(word);
    let mut pattern: Vec<&str> = word.split('/').filter(|part| !part.is_empty()).collect();
    let mut looks_like_a_path = is_code || word.starts_with('/') || word.ends_with('/');
    while pattern.last().is_some_and(|part| part.chars().all(|c| c == '*')) {
        looks_like_a_path = true;
        pattern.pop();
    }
    match pattern[..] {
        [] => return false,
        [name] if !(looks_like_a_path || name.contains('.') || path.len() == 1) => return false,
        _ => {}
    }
    (0..path.len()).any(|at| begins_with(&path[at..], &pattern))
}

/// Whether `pattern` fits the first parts of `path`: the file, or a folder above it.
fn begins_with(path: &[&str], pattern: &[&str]) -> bool {
    match pattern {
        [] => true,
        ["**", rest @ ..] => (0..=path.len()).any(|at| begins_with(&path[at..], rest)),
        [first, rest @ ..] => path
            .split_first()
            .is_some_and(|(part, more)| fits(first, part) && begins_with(more, rest)),
    }
}

/// Whether `name` is `pattern`, where a `*` stands for anything.
fn fits(pattern: &str, name: &str) -> bool {
    let Some((start, rest)) = pattern.split_once('*') else {
        return pattern == name;
    };
    let Some(name) = name.strip_prefix(start) else {
        return false;
    };
    let mut ends = name.char_indices().map(|(at, _)| at).chain([name.len()]);
    ends.any(|at| fits(rest, &name[at..]))
}

/// `text` with a `*` for each `{a,b}` and `<name>`.
fn with_wildcards(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(at) = rest.find(['{', '<']) {
        let close = if rest[at..].starts_with('{') { '}' } else { '>' };
        let inside = &rest[at + 1..];
        out.push_str(&rest[..at]);
        match inside.find(|c: char| c == close || c.is_whitespace()) {
            Some(end) if end > 0 && inside[end..].starts_with(close) => {
                out.push('*');
                rest = &inside[end + 1..];
            }
            _ => {
                out.push_str(&rest[at..at + 1]);
                rest = inside;
            }
        }
    }
    out + rest
}

fn cannot_tell(path: &str, error: &io::Error) -> String {
    format!("it cannot be told what stands at `{path}`: {error}")
}

fn names_nothing(path: &str) -> bool {
    path.trim_matches(['.', '/']).is_empty()
}

fn is_of_git_or_loopr(path: &str) -> bool {
    [".git/", ".loopr/"]
        .iter()
        .any(|own| format!("{path}/").starts_with(own))
}

/// Whether `path` goes through a symbolic link of `target`. A tool that writes there writes
/// somewhere else, outside the scope or outside the repo. A link that is the file itself
/// can be meant: the Work can replace it.
pub fn goes_through_a_link(path: &str, target: &Path) -> bool {
    folders_above(path).any(|folder| target.join(folder).is_symlink())
}

fn folders_above(path: &str) -> impl Iterator<Item = &str> {
    let ends = path.char_indices().filter(|(_, c)| *c == '/');
    ends.map(|(at, _)| &path[..at])
}

/// Whether the file tools refuse `path` because of `denied`.
pub fn is_denied_by(path: &str, denied: &[String]) -> bool {
    denied.iter().any(|pattern| is_denied(Path::new(path), pattern))
}

/// Any part of `path` contains `pattern`.
pub(crate) fn is_denied(path: &Path, pattern: &str) -> bool {
    path.components()
        .filter_map(|part| part.as_os_str().to_str())
        .any(|part| part.contains(pattern))
}

#[cfg(test)]
mod tests;
