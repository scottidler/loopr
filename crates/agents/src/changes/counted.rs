//! `ChangedFiles`: what an attempt did to the files of its Work, for the record.

use std::collections::{BTreeMap, BTreeSet};
use std::ffi::OsStr;
use std::io;
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};

use sha2::{Digest, Sha256};
use tracing::{instrument, warn};

use domain::{ChangedFile, ChangedFiles, FileState};

use super::git::{git, output};
use super::patch::index_copy;
use super::{Now, Snapshot, name};
use crate::evidence::OnDisk;
use crate::scope;

/// Files that a record names. A Work without a scope can change any number.
const FILES_CAP: usize = 200;

/// The allowed files that differ from `base`, and those that changed since
/// `start`. `now` must be the present state of `worktree` against `base`.
#[instrument(level = "debug", skip_all, fields(path = %worktree.display(), base_sha = base))]
pub(crate) async fn changed_files(
    worktree: &Path,
    base: &str,
    scope_files: &[String],
    start: &Snapshot,
    now: &Snapshot,
) -> ChangedFiles {
    let edited: BTreeSet<String> = now.since(start).all().cloned().collect();
    let differing = now.files.iter().map(|(path, entry)| (name(path), Some(&entry.now)));
    let mut all: BTreeMap<String, Option<&Now>> = edited.iter().map(|path| (path.clone(), None)).collect();
    all.extend(differing);
    all.retain(|path, _| scope::out_of_scope_paths(std::slice::from_ref(path), scope_files).is_empty());

    let new_files: Vec<&PathBuf> = now
        .files
        .iter()
        .filter(|(path, entry)| entry.untracked && all.contains_key(&name(path)))
        .map(|(path, _)| path)
        .collect();
    let counts = if all.values().any(Option::is_some) {
        line_counts(worktree, base, &new_files).await.unwrap_or_else(|e| {
            warn!(error = %e, "the changed lines of an attempt could not be counted");
            BTreeMap::new()
        })
    } else {
        BTreeMap::new()
    };

    let mut files = Vec::new();
    for (path, now) in all {
        let state = match now {
            None => FileState::AsInBase,
            Some(Now::Missing) => FileState::Gone,
            Some(Now::There(found)) => match content(found) {
                Some(content) => FileState::Content(content),
                None => return unknown(&path),
            },
            Some(Now::Unreadable) => return unknown(&path),
        };
        let (added, removed) = match (&state, counts.get(&path)) {
            (FileState::AsInBase, _) => (Some(0), Some(0)),
            (_, Some(counted)) => *counted,
            (_, None) => (None, None),
        };
        files.push(ChangedFile {
            own_edit: edited.contains(&path),
            path,
            added,
            removed,
            state,
        });
    }
    // The cut must not hide an edit.
    files.sort_by_key(|file| !file.own_edit);
    let more = u32::try_from(files.len().saturating_sub(FILES_CAP)).unwrap_or(u32::MAX);
    files.truncate(FILES_CAP);
    ChangedFiles::Known { files, more }
}

fn unknown(path: &str) -> ChangedFiles {
    warn!(
        path,
        "a file of the attempt has no content to compare; its changes are unknown"
    );
    ChangedFiles::Unknown
}

/// `None` for what is not read, such as a submodule.
fn content(found: &OnDisk) -> Option<String> {
    match found {
        OnDisk::File { executable, digest, .. } => {
            let mode = if *executable { "755" } else { "644" };
            Some(format!("{mode}:{}", hex(digest)))
        }
        OnDisk::Link(target) => Some(format!("link:{}", hex(&Sha256::digest(target.as_os_str().as_bytes())))),
        OnDisk::Other => None,
    }
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

type Counts = BTreeMap<String, (Option<u32>, Option<u32>)>;

/// Added and removed lines per file, `None` for a binary one. `git diff` skips
/// untracked files, so a copy of the index is told about `new_files`.
async fn line_counts(worktree: &Path, base: &str, new_files: &[&PathBuf]) -> io::Result<Counts> {
    let index = index_copy(worktree).await?;
    let counted = async {
        let listed = new_files
            .iter()
            .flat_map(|p| [p.as_os_str().as_bytes(), b"\0"].concat());
        let mut add = git(worktree);
        add.env("GIT_INDEX_FILE", &index)
            .args(["add", "--intent-to-add"])
            .args(["--pathspec-from-file=-", "--pathspec-file-nul"]);
        output(&mut add, listed.collect()).await?;
        let mut diff = git(worktree);
        diff.env("GIT_INDEX_FILE", &index)
            .args(["-c", "diff.autoRefreshIndex=true", "diff", "--numstat", "-z"])
            .args(["--no-ext-diff", "--no-textconv", "--no-renames", "--no-relative"])
            .args([base, "--"]);
        output(&mut diff, Vec::new()).await
    }
    .await;
    if let Err(e) = tokio::fs::remove_file(&index).await {
        warn!(error = %e, path = %index.display(), "copy of the index not removed");
    }
    Ok(parse_numstat(&counted?))
}

/// `<added>\t<removed>\t<path>`, each ended by a NUL.
fn parse_numstat(raw: &[u8]) -> Counts {
    raw.split(|b| *b == 0)
        .filter_map(|line| {
            let mut fields = line.splitn(3, |b| *b == b'\t');
            let mut count = || Some(std::str::from_utf8(fields.next()?).ok()?.parse().ok());
            let (added, removed) = (count()?, count()?);
            let path = name(Path::new(OsStr::from_bytes(fields.next()?)));
            Some((path, (added, removed)))
        })
        .collect()
}
