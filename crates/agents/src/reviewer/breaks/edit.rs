//! Whether an edit may be applied. What it refuses goes back to the reviewer.

use std::fs::Permissions;
use std::io;
use std::path::{Component, Path, PathBuf};

use super::Break;
use super::paths::{is_manifest, is_test_file};
use super::source::{Language, in_rust_test_code, same_code};
use crate::changes::git::{git, output};

/// A checked edit, not applied yet.
pub(super) struct Edit {
    /// Inside the checkout, with no symlink on the way.
    pub(super) path: PathBuf,
    pub(super) permissions: Permissions,
    pub(super) original: String,
    pub(super) broken: String,
}

/// Whether a break may touch `file`, by its path and by what `commit` has there.
/// The outer error says that nothing could be checked, the inner one what is
/// wrong.
pub(super) async fn check_file(checkout: &Path, commit: &str, file: &str) -> io::Result<Result<(), String>> {
    if !is_plain(file) {
        return Ok(Err(format!("`{file}` is not a plain path inside the repo")));
    }
    if file.starts_with(".loopr/") {
        return Ok(Err(format!("`{file}` belongs to loopr")));
    }
    if is_test_file(file) {
        return Ok(Err(format!(
            "`{file}` is a test file, and breaking a test proves nothing"
        )));
    }
    if is_manifest(file) {
        return Ok(Err(format!(
            "`{file}` is a manifest or a lock file: name a break in the source code instead"
        )));
    }
    // A path that goes through a symlink has no entry in the commit.
    let entry = output(
        git(checkout).args(["ls-tree", "--full-tree", "-z", commit, "--", file]),
        Vec::new(),
    )
    .await?;
    let entry = String::from_utf8_lossy(&entry);
    if entry.is_empty() {
        return Ok(Err(format!("`{file}` is not a tracked file of the commit")));
    }
    if !(entry.starts_with("100644 ") || entry.starts_with("100755 ")) {
        return Ok(Err(format!("`{file}` is not a regular file")));
    }
    Ok(Ok(()))
}

/// The two errors are those of `check_file`.
pub(super) async fn check(checkout: &Path, commit: &str, brk: &Break) -> io::Result<Result<Edit, String>> {
    let file = &brk.file;
    if let Err(why) = check_file(checkout, commit, file).await? {
        return Ok(Err(why));
    }
    // The checks can have replaced it since.
    let path = checkout.canonicalize()?.join(file);
    let regular = std::fs::symlink_metadata(&path).ok().filter(|meta| meta.is_file());
    let (Some(meta), true) = (regular, path.canonicalize().is_ok_and(|real| real == path)) else {
        return Ok(Err(format!("`{file}` is not a regular file in the checkout")));
    };
    let Ok(original) = String::from_utf8(std::fs::read(&path)?) else {
        return Ok(Err(format!("`{file}` is not UTF-8 text")));
    };
    Ok(broken(file, &original, brk).map(|broken| Edit {
        path,
        permissions: meta.permissions(),
        original,
        broken,
    }))
}

fn is_plain(file: &str) -> bool {
    let plain: PathBuf = Path::new(file)
        .components()
        .filter(|part| matches!(part, Component::Normal(_)))
        .collect();
    !file.is_empty() && !file.contains('\0') && plain.as_os_str() == file
}

fn broken(file: &str, original: &str, brk: &Break) -> Result<String, String> {
    let Break { old, new, .. } = brk;
    if old.is_empty() {
        return Err("`old` is empty".to_string());
    }
    let Some(at) = original.find(old.as_str()) else {
        return Err(format!("`old` is not in `{file}`"));
    };
    let next = at + old.chars().next().map_or(1, char::len_utf8);
    if original[next..].contains(old.as_str()) {
        return Err(format!("`old` stands in `{file}` more than once"));
    }
    let end = at + old.len();
    let language = Language::of(file);
    if language == Language::Rust && in_rust_test_code(original, at..end) {
        return Err("`old` reaches into `#[cfg(test)]` code, and breaking a test proves nothing".to_string());
    }
    let broken = format!("{}{new}{}", &original[..at], &original[end..]);
    if same_code(language, original, &broken) {
        return Err("the edit changes no code, only comments or white space".to_string());
    }
    Ok(broken)
}
