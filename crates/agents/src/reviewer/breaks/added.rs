//! The tests that a Bundle adds, read from the files of its two commits. The
//! diff in the prompt can be cut.

use std::collections::HashSet;
use std::io;
use std::path::Path;
use std::process::Stdio;

use context::one_line;
use tracing::{debug, instrument};

use super::ask::{self, Match, Name};
use super::naming;
use super::paths::{is_code, is_test_file};
use super::source::Language;
use crate::changes::git::{git, output};

mod find;

use find::{Found, find};

/// A test that the Bundle adds.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NewTest {
    pub file: String,
    /// With its modules, classes or suites.
    pub name: String,
}

impl NewTest {
    /// As the reviewer sees it, on one line.
    pub fn label(&self) -> String {
        one_line(&format!("{}: {}", self.file, self.name))
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct NewTests {
    pub tests: Vec<NewTest>,
    /// Changed test files that can hold more: of a language that is not read
    /// here, or with test names that are no plain strings.
    pub unlisted: Vec<String>,
}

impl NewTests {
    pub fn is_empty(&self) -> bool {
        self.tests.is_empty() && self.unlisted.is_empty()
    }

    /// For the Review: what nobody checked.
    pub fn note(&self) -> Option<String> {
        (!self.unlisted.is_empty()).then(|| {
            format!(
                "loopr cannot list the tests in {}: only the reviewer's own list counted there, and a new test \
                 without a break was not noticed",
                self.unlisted.join(", ")
            )
        })
    }
}

/// The tests that `head` has and `base` has not. A test that moved, inside its
/// file or to another one, is not new.
#[instrument(level = "debug", skip(repo), fields(repo = %repo.display()), err)]
pub async fn new_tests(repo: &Path, base: &str, head: &str) -> io::Result<NewTests> {
    Ok(compare(repo, base, head).await?.0)
}

/// The tests that `base` has and `head` has not, one line each. A test that moved is
/// not gone, and one with another name is. In a language that is not read here, and
/// for a computed title, only the file is known.
#[instrument(level = "debug", skip(repo), fields(repo = %repo.display()), err)]
pub async fn gone_tests(repo: &Path, base: &str, head: &str) -> io::Result<Vec<String>> {
    Ok(compare(repo, base, head).await?.1)
}

/// A test that is not in its file any more.
struct Gone {
    language: Language,
    name: String,
    label: String,
}

async fn compare(repo: &Path, base: &str, head: &str) -> io::Result<(NewTests, Vec<String>)> {
    let mut added = NewTests::default();
    let mut gone: Vec<Gone> = Vec::new();
    let mut unread = Vec::new();
    let mut found = Vec::new();
    let files = changed(repo, base, head).await?;
    let is_elsewhere = |blob: &String| files.iter().any(|f| f.new.as_ref() == Some(blob));
    for file in &files {
        let path = file.path.clone();
        if !is_code(&path) {
            continue;
        }
        let language = Language::of(&path);
        if language == Language::Other {
            if is_test_file(&path) {
                match (&file.old, &file.new) {
                    (_, Some(_)) => added.unlisted.push(path),
                    (Some(old), None) if !is_elsewhere(old) => unread.push(format!("the file {}", one_line(&path))),
                    _ => {}
                }
            }
            continue;
        }
        let old = tests_of(repo, &path, file.old.as_deref()).await?;
        let new = tests_of(repo, &path, file.new.as_deref()).await?;
        if new.unnamed > old.unnamed {
            added.unlisted.push(path.clone());
        }
        if new.unnamed < old.unnamed {
            let count = old.unnamed - new.unnamed;
            unread.push(format!("{count} with a computed title in {}", one_line(&path)));
        }
        let (before, after): (HashSet<_>, HashSet<_>) = (old.tests.iter().collect(), new.tests.iter().collect());
        gone.extend(old.tests.iter().filter(|t| !after.contains(t)).map(|t| {
            let (file, name) = (path.clone(), t.full_name(language));
            Gone {
                language,
                name: t.name.clone(),
                label: NewTest { file, name }.label(),
            }
        }));
        let mut seen = HashSet::new();
        for test in new.tests.iter().filter(|t| !before.contains(t) && seen.insert(*t)) {
            found.push((language, path.clone(), test.clone()));
        }
    }
    for (language, file, test) in found {
        if let Some(at) = gone.iter().position(|g| g.language == language && g.name == test.name) {
            gone.swap_remove(at);
            continue;
        }
        added.tests.push(NewTest {
            file,
            name: test.full_name(language),
        });
    }
    let mut labels: Vec<String> = Vec::new();
    for label in gone.into_iter().map(|g| g.label).chain(unread) {
        if !labels.contains(&label) {
            labels.push(label);
        }
    }
    debug!(
        tests = added.tests.len(),
        unlisted = added.unlisted.len(),
        gone = labels.len(),
        "breaks: tests compared"
    );
    Ok((added, labels))
}

/// Whether `commit` has a test that `named` can mean. A name in a test file that
/// is not read here counts.
#[instrument(level = "debug", skip(repo), fields(repo = %repo.display()), err)]
pub(super) async fn has_test(repo: &Path, commit: &str, named: &str) -> io::Result<bool> {
    let words = [naming::bare_name(named), naming::title(named)].map(str::trim);
    if words.iter().any(|word| word.is_empty()) {
        return Ok(false);
    }
    let found = git(repo)
        .args(["grep", "-l", "-z", "-F", "-e", words[0], "-e", words[1], commit, "--"])
        .stdin(Stdio::null())
        .output()
        .await?;
    match found.status.code() {
        Some(0) => {}
        Some(1) => return Ok(false),
        _ => return Err(io::Error::other(String::from_utf8_lossy(&found.stderr).into_owned())),
    }
    // `<commit>:<path>`
    for blob in String::from_utf8_lossy(&found.stdout).split_terminator('\0') {
        let path = blob.split_once(':').map_or(blob, |(_, path)| path);
        let language = Language::of(path);
        if !is_code(path) || (language == Language::Other && !is_test_file(path)) {
            continue;
        }
        let tests = tests_of(repo, path, Some(blob)).await?;
        if language == Language::Other || tests.unnamed > 0 {
            return Ok(true);
        }
        let tests: Vec<NewTest> = tests
            .tests
            .iter()
            .map(|test| NewTest {
                file: path.to_string(),
                name: test.full_name(language),
            })
            .collect();
        let labels: Vec<String> = tests.iter().map(NewTest::label).collect();
        let names = tests.iter().zip(&labels).map(|(test, label)| Name {
            label,
            test: &test.name,
            open: true,
        });
        if ask::find(&names.collect::<Vec<_>>(), named) != Match::None {
            return Ok(true);
        }
    }
    Ok(false)
}

async fn tests_of(repo: &Path, path: &str, blob: Option<&str>) -> io::Result<Found> {
    let Some(blob) = blob else {
        return Ok(Found::default());
    };
    let text = read_blob(repo, blob).await?;
    Ok(find(path, &String::from_utf8_lossy(&text)))
}

/// A regular file that differs between two commits, with its two blobs.
pub(super) struct Changed {
    pub(super) path: String,
    pub(super) old: Option<String>,
    pub(super) new: Option<String>,
}

/// Without the files of loopr. A file that moved is one that is gone and one
/// that is new.
pub(super) async fn changed(repo: &Path, base: &str, head: &str) -> io::Result<Vec<Changed>> {
    let raw = output(
        git(repo).args([
            "diff-tree",
            "-r",
            "--raw",
            "--no-renames",
            "--no-abbrev",
            "-z",
            base,
            head,
        ]),
        Vec::new(),
    )
    .await?;
    let raw = String::from_utf8_lossy(&raw);
    let mut fields = raw.split_terminator('\0');
    let mut files = Vec::new();
    // `:<old mode> <new mode> <old blob> <new blob> <status>`, then the path.
    while let (Some(entry), Some(path)) = (fields.next(), fields.next()) {
        let parts: Vec<&str> = entry.trim_start_matches(':').split(' ').collect();
        let [old_mode, new_mode, old, new, _] = parts[..] else {
            return Err(io::Error::other(format!(
                "git diff-tree printed an unknown line: {entry}"
            )));
        };
        let (old, new) = (regular(old_mode, old), regular(new_mode, new));
        if !path.starts_with(".loopr/") && (old.is_some() || new.is_some()) {
            files.push(Changed {
                path: path.to_string(),
                old,
                new,
            });
        }
    }
    Ok(files)
}

fn regular(mode: &str, blob: &str) -> Option<String> {
    is_regular(mode).then(|| blob.to_string())
}

pub(super) fn is_regular(mode: &str) -> bool {
    matches!(mode, "100644" | "100755")
}

pub(super) async fn read_blob(repo: &Path, blob: &str) -> io::Result<Vec<u8>> {
    output(git(repo).args(["cat-file", "blob", blob]), Vec::new()).await
}

#[cfg(test)]
mod tests;
