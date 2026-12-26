//! The source files that a reviewer needs to name breaks for a Bundle that
//! changes no code itself.

use std::collections::BTreeSet;
use std::io;
use std::path::Path;

use domain::{Work, WorkStatus};
use tracing::{debug, instrument};

use super::added::{Changed, changed, is_regular, read_blob};
use super::paths::{is_code, is_test_file};
use super::source::{Language, same_code, without_test_code};
use crate::changes::git::{git, output};
use crate::scope;

/// Files as path and content, both from the Bundle's commit.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Sources {
    /// Of the Works that are done.
    pub others: Vec<(String, String)>,
    /// Changed by the Bundle, but only in Rust test items or comments.
    pub own: Vec<(String, String)>,
    /// Path and size of each file that did not fit.
    pub left_out: Vec<String>,
}

/// Nothing when the Bundle changes source code: then the diff shows what its
/// tests are about. `works` are all Works of the Plan, and `cap` is in bytes.
#[instrument(level = "debug", skip(repo, works), fields(repo = %repo.display(), works = works.len()), err)]
pub async fn sources(repo: &Path, base: &str, head: &str, works: &[Work], cap: usize) -> io::Result<Sources> {
    let mut own = Vec::new();
    for file in changed(repo, base, head).await? {
        if is_source(&file.path) {
            if changes_code(repo, &file).await? {
                return Ok(Sources::default());
            }
            own.push(file.path);
        }
    }

    let raw = output(
        git(repo).args(["ls-tree", "-r", "-l", "--full-tree", "-z", head]),
        Vec::new(),
    )
    .await?;
    let raw = String::from_utf8_lossy(&raw);
    let files: Vec<File<'_>> = raw
        .split_terminator('\0')
        .filter_map(File::parse)
        .filter(|file| is_source(file.path))
        .collect();

    let mut shown = Sources::default();
    let mut left = cap;
    let mut seen = BTreeSet::new();
    for file in files.iter().filter(|file| own.iter().any(|path| path == file.path)) {
        seen.insert(file.path);
        take(repo, file, &mut left, &mut shown.own, &mut shown.left_out).await?;
    }
    // A Work without a scope would bring in the whole repo.
    let done = works
        .iter()
        .filter(|work| work.status == WorkStatus::Done && !work.files.is_empty());
    for work in done {
        for file in &files {
            let is_of_work = scope::out_of_scope_paths(&[file.path.to_string()], &work.files).is_empty();
            if is_of_work && seen.insert(file.path) {
                take(repo, file, &mut left, &mut shown.others, &mut shown.left_out).await?;
            }
        }
    }
    debug!(
        others = shown.others.len(),
        own = shown.own.len(),
        left_out = shown.left_out.len(),
        "breaks: source files read"
    );
    Ok(shown)
}

fn is_source(path: &str) -> bool {
    is_code(path) && !is_test_file(path)
}

async fn changes_code(repo: &Path, file: &Changed) -> io::Result<bool> {
    let (Some(old), Some(new)) = (&file.old, &file.new) else {
        return Ok(true);
    };
    let language = Language::of(&file.path);
    let old = read_blob(repo, old).await?;
    let new = read_blob(repo, new).await?;
    let [old, new] = [old, new].map(|raw| without_test_code(language, &String::from_utf8_lossy(&raw)));
    Ok(!same_code(language, &old, &new))
}

/// A regular file of a commit.
struct File<'a> {
    path: &'a str,
    blob: &'a str,
    size: usize,
}

impl<'a> File<'a> {
    /// `<mode> <type> <blob> <size>\t<path>`
    fn parse(entry: &'a str) -> Option<Self> {
        let (meta, path) = entry.split_once('\t')?;
        let mut meta = meta.split_whitespace();
        let (mode, _, blob, size) = (meta.next()?, meta.next()?, meta.next()?, meta.next()?);
        is_regular(mode).then_some(Self {
            path,
            blob,
            size: size.parse().ok()?,
        })
    }
}

async fn take(
    repo: &Path,
    file: &File<'_>,
    left: &mut usize,
    shown: &mut Vec<(String, String)>,
    left_out: &mut Vec<String>,
) -> io::Result<()> {
    if file.size > *left {
        left_out.push(format!("{} ({} bytes)", file.path, file.size));
        return Ok(());
    }
    // A file that is not text cannot be broken either.
    if let Ok(content) = String::from_utf8(read_blob(repo, file.blob).await?) {
        *left -= file.size;
        shown.push((file.path.to_string(), content));
    }
    Ok(())
}

#[cfg(test)]
mod tests;
