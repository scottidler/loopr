//! The paths of a phase. A path in its text is no permission: the model says whether
//! the phase changes it, reads it or only mentions it. What a Work may change is
//! `domain::scope_allows`, here as well as while the Work is built.

use std::collections::BTreeSet;
use std::path::Path;

use domain::{PathUse, SortedPath, scope_allows};

use crate::decompose::invalid_scope_path;

/// How many places of an abbreviated path the model is shown.
const SHOWN_PLACES: usize = 3;

/// The files and folders of the target.
#[derive(Debug, Default)]
pub(super) struct Tree {
    files: BTreeSet<String>,
    /// Each with a `/` at its end.
    folders: BTreeSet<String>,
}

impl Tree {
    pub fn new(files: &[String]) -> Self {
        let folders = files.iter().flat_map(|file| {
            let ends = file.char_indices().filter(|(_, c)| *c == '/');
            ends.map(|(at, _)| file[..=at].to_string())
        });
        Self {
            files: files.iter().cloned().collect(),
            folders: folders.collect(),
        }
    }

    /// What `path` can mean: itself when it is there, and else everything that ends with
    /// it, because a doc can leave out the first folders. Empty for something new.
    fn places(&self, path: &str) -> Vec<&str> {
        let bare = path.trim_end_matches('/');
        let folder = format!("{bare}/");
        let (known, wanted) = match self.files.contains(path) || !(path.ends_with('/') || self.is_folder(bare)) {
            true => (&self.files, path),
            false => (&self.folders, folder.as_str()),
        };
        match known.get(wanted) {
            Some(place) => vec![place],
            None => known
                .iter()
                .map(String::as_str)
                .filter(|p| ends_with(p, wanted))
                .collect(),
        }
    }

    fn is_folder(&self, bare: &str) -> bool {
        let folder = format!("{bare}/");
        self.folders.contains(&folder) || self.folders.iter().any(|known| ends_with(known, &folder))
    }

    /// Whether `path` is there, or is new in a folder that is there.
    fn has_its_place(&self, path: &str) -> bool {
        let bare = path.trim_end_matches('/');
        let parent = bare.rfind('/').map(|at| &bare[..=at]);
        self.files.contains(path)
            || self.folders.contains(&format!("{bare}/"))
            || parent.is_some_and(|parent| self.folders.contains(parent))
    }
}

/// Whether `path` is `end` with more folders in front.
fn ends_with(path: &str, end: &str) -> bool {
    path.strip_suffix(end).is_some_and(|front| front.ends_with('/'))
}

/// The paths in backticks in `texts`: words with a `/` whose last part is a file with
/// an ending, or empty as in `src/doc/`. Another word with a `/` counts when `tree` has it,
/// or has its folder: `bin/lint`, and not `origin/main`. A name without a folder counts
/// when a file has it, because `ctx.update` is written the same way as `page.rs`. What
/// can only be one path of `tree` is given in full.
pub(super) fn named_paths<'a>(texts: impl Iterator<Item = &'a str>, tree: &Tree) -> Vec<String> {
    let mut paths = Vec::new();
    for word in texts.flat_map(words_in_backticks) {
        let path = path_in(word);
        if !is_a_path(path, tree) {
            continue;
        }
        let path = match tree.places(path)[..] {
            [only] if only.ends_with('/') || !tree.has_its_place(path) => only,
            _ => path,
        };
        if !paths.iter().any(|known| known == path) {
            paths.push(path.to_string());
        }
    }
    paths
}

fn words_in_backticks(text: &str) -> impl Iterator<Item = &str> {
    text.split('`').skip(1).step_by(2).flat_map(str::split_whitespace)
}

/// "src/doc.rs" of "src/doc.rs:12" and "./src/doc.rs:read_doc(text)".
fn path_in(word: &str) -> &str {
    let path = word.split(':').next().unwrap_or_default();
    let path = path.trim_matches(|c| matches!(c, '"' | '\'' | '(' | ')' | ',' | ';'));
    path.strip_prefix("./").unwrap_or(path).trim_end_matches('.')
}

fn is_a_path(text: &str, tree: &Tree) -> bool {
    let is_plain = |c: char| c.is_alphanumeric() || matches!(c, '/' | '.' | '-' | '_' | '+' | '@');
    let Some((_, file)) = text.rsplit_once('/') else {
        return !text.is_empty() && !tree.places(text).is_empty() && !tree.is_folder(text);
    };
    let is_inside = !text.starts_with(['/', '-']) && !text.split('/').any(|part| part == "..");
    let is_known = || tree.has_its_place(text) || !tree.places(text).is_empty();
    is_inside && text.chars().all(is_plain) && (file.is_empty() || file.contains('.') || is_known())
}

/// The paths that a task says to change: "Edit `src/a.rs` and `src/b.rs`, ...". Only a
/// verb at its start and a path in full are as clear as that.
pub(super) fn paths_to_change<'a>(task: &'a str, tree: &Tree) -> Vec<&'a str> {
    const VERBS: [&str; 6] = ["change", "create", "delete", "edit", "modify", "rewrite"];
    let task = task.trim_start_matches(|c: char| !c.is_alphabetic() && c != '`');
    let Some((verb, mut rest)) = task.split_once(' ') else {
        return Vec::new();
    };
    let mut paths = Vec::new();
    if !VERBS.contains(&verb.to_lowercase().as_str()) {
        return paths;
    }
    while let Some((word, after)) = rest.trim_start().strip_prefix('`').and_then(|r| r.split_once('`')) {
        let path = path_in(word);
        if !is_a_path(path, tree) || word.contains(char::is_whitespace) {
            break;
        }
        if abbreviated(path, tree).is_none() {
            paths.push(path);
        }
        rest = after.trim_start_matches([',', ' ']);
        rest = rest.strip_prefix("and ").unwrap_or(rest);
    }
    paths
}

/// One entry per path.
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

/// Why a path of the reply does not say which file it is. "./README.md" is always the one
/// at the root, and so is a path into a folder that is there.
pub(super) fn abbreviated(path: &str, tree: &Tree) -> Option<String> {
    let path = path.trim();
    if path.starts_with("./") || tree.has_its_place(path) {
        return None;
    }
    let places = tree.places(path);
    let shown: Vec<String> = places.iter().take(SHOWN_PLACES).map(|p| format!("`{p}`")).collect();
    (!places.is_empty()).then(|| {
        format!(
            "{path:?} can be {} (write it in full, and a new file at the root as \"./{path}\")",
            shown.join(" or ")
        )
    })
}

/// Paths that stay as they are, with the entry that allows to change them.
pub(super) fn conflicts(sorted: &[SortedPath]) -> Vec<(&str, &str)> {
    let of = |purpose: PathUse| sorted.iter().filter(move |entry| entry.purpose == purpose);
    let pairs = of(PathUse::Read).flat_map(|read| {
        let allowing =
            of(PathUse::Change).filter(|change| scope_allows(std::slice::from_ref(&change.path), &read.path));
        allowing.map(|change| (read.path.as_str(), change.path.as_str()))
    });
    pairs.collect()
}

/// Whether one of the `paths` of the reply is `named`, a folder over it, or a file in it
/// when it is a folder. `named` can leave out the first folders. A reply can do that only
/// for a path that it does not change, and then it says the name as the doc does.
pub(super) fn is_among<'a>(named: &str, tree: &Tree, mut paths: impl Iterator<Item = &'a SortedPath>) -> bool {
    let places = tree.places(named);
    paths.any(|entry| {
        if entry.path == named {
            return true;
        }
        let mut path = entry.path.clone();
        // What stays as it is needs no permission, so a folder needs no "/" there.
        if entry.purpose != PathUse::Change && (named.ends_with('/') || tree.is_folder(&path)) {
            path = format!("{}/", path.trim_end_matches('/'));
        }
        let covers = |place: &str| {
            scope_allows(std::slice::from_ref(&path), place) || (place.ends_with('/') && path.starts_with(place))
        };
        match places.is_empty() {
            // The name can also be that of a new file beside them.
            false => places.iter().any(|place| covers(place)) || ends_with(&path, named),
            true => covers(named) || is_the_new(named, &path),
        }
    })
}

/// Whether `path` is `named`, which is not there yet, with the folders that the doc left
/// out: "crates/x/src/new/a.rs" or "crates/x/src/new/" for "src/new/a.rs".
fn is_the_new(named: &str, path: &str) -> bool {
    let ends = named
        .char_indices()
        .filter(|(_, c)| *c == '/')
        .map(|(at, _)| &named[..=at]);
    ends_with(path, named)
        || ends.into_iter().any(|folder| ends_with(path, folder))
        || (named.ends_with('/') && path.contains(&format!("/{named}")))
}

/// Why a Work cannot get `path` as one that it changes.
pub(super) fn invalid_change(path: &str, tree: &Tree, target: &Path) -> Option<&'static str> {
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
    if !path.ends_with('/') && tree.folders.contains(&format!("{path}/")) {
        return Some("it is a folder (put a `/` at its end to allow what is in it)");
    }
    invalid_scope_path(path).or_else(|| goes_through_a_link(path, target).then_some(THROUGH_A_LINK))
}

pub(crate) const THROUGH_A_LINK: &str = "a folder in it is a symbolic link (write the path that the link leads to)";

/// Whether `path` goes through a symbolic link of `target`. A tool that writes there writes
/// somewhere else, outside the scope or outside the repo. A link that is the file itself
/// can be meant: the Work can replace it.
pub(crate) fn goes_through_a_link(path: &str, target: &Path) -> bool {
    let ends = path
        .char_indices()
        .filter(|(_, c)| *c == '/')
        .map(|(at, _)| &path[..at]);
    ends.into_iter().any(|folder| target.join(folder).is_symlink())
}

#[cfg(test)]
mod tests;
