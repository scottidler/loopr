//! `Snapshot`: every path in a worktree that differs from its base, and what
//! is there now. Two of them tell which files a turn or an attempt changed,
//! whatever changed them: a tool, a command, a hook.
//!
//! Files that git ignores are not in it, and neither is the harness's own
//! store. A file that becomes ignored on the way looks deleted.

pub(crate) mod counted;
pub(crate) mod git;
pub(crate) mod patch;

use std::collections::{BTreeMap, BTreeSet};
use std::ffi::{OsStr, OsString};
use std::io;
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};

use serde::Serialize;
use tracing::instrument;

use crate::evidence::{OnDisk, on_disk};
use crate::scope;

use git::{git, output};

/// Mode of a path that is not in the base.
const NO_MODE: &str = "000000";

#[derive(Debug, Clone)]
pub(crate) struct Snapshot {
    files: BTreeMap<PathBuf, Entry>,
}

#[derive(Debug, Clone)]
struct Entry {
    /// `None` when the base does not have the path.
    base: Option<BaseBlob>,
    now: Now,
    /// Not in the worktree's index, also when it was taken out of it.
    untracked: bool,
}

#[derive(Debug, Clone)]
struct BaseBlob {
    mode: String,
    id: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum Now {
    Missing,
    There(OnDisk),
    /// It is there, and nothing more is known.
    Unreadable,
}

/// Paths by what happened to them, sorted, relative to the worktree.
#[derive(Debug, Default, Clone, PartialEq, Eq, Serialize)]
pub(crate) struct FileLists {
    pub(crate) changed: Vec<String>,
    pub(crate) created: Vec<String>,
    pub(crate) deleted: Vec<String>,
}

impl FileLists {
    pub(crate) fn all(&self) -> impl Iterator<Item = &String> {
        self.changed.iter().chain(&self.created).chain(&self.deleted)
    }
}

impl Snapshot {
    #[instrument(level = "debug", skip_all, fields(path = %worktree.display(), base_sha = base), err)]
    pub(crate) async fn take(worktree: &Path, base: &str) -> io::Result<Self> {
        let raw = output(
            git(worktree)
                .args(["-c", "diff.autoRefreshIndex=true", "diff", "--raw", "--no-abbrev", "-z"])
                .args(["--no-renames", "--no-relative", "--ignore-submodules=none", base, "--"]),
            Vec::new(),
        )
        .await?;
        let differing = parse_raw(&raw)?;
        let others = output(
            git(worktree).args(["ls-files", "--others", "--exclude-standard", "-z"]),
            Vec::new(),
        )
        .await?;
        let untracked: BTreeSet<PathBuf> = others
            .split(|b| *b == 0)
            .filter(|p| !p.is_empty())
            .map(|p| PathBuf::from(OsStr::from_bytes(p)))
            .collect();

        let root = worktree.to_path_buf();
        let mut files = tokio::task::spawn_blocking(move || look_at(&root, differing, &untracked))
            .await
            .map_err(io::Error::other)?;

        // Git lists a path that was only taken out of the index as deleted,
        // whatever its content is.
        let mut restored = Vec::new();
        for (path, entry) in files.iter().filter(|(_, e)| e.untracked) {
            if let Some(base) = &entry.base
                && is_as_in_base(worktree, path, base, &entry.now).await?
            {
                restored.push(path.clone());
            }
        }
        files.retain(|path, _| !restored.contains(path));
        Ok(Self { files })
    }

    /// The paths that differ from the base.
    pub(crate) fn paths(&self) -> impl Iterator<Item = String> {
        self.files.keys().map(|p| name(p))
    }

    /// What happened to the files between `earlier` and `self`. Both must be
    /// of the same worktree and base.
    pub(crate) fn since(&self, earlier: &Self) -> FileLists {
        let mut lists = FileLists::default();
        let paths: BTreeSet<&PathBuf> = earlier.files.keys().chain(self.files.keys()).collect();
        for path in paths {
            let (then, now) = (earlier.files.get(path), self.files.get(path));
            // A path that is in one of the two only is as in the base in the
            // other one.
            let in_base = then.or(now).is_some_and(|e| e.base.is_some());
            let exists = |entry: Option<&Entry>| entry.map_or(in_base, |e| e.now != Now::Missing);
            match (exists(then), exists(now)) {
                (false, true) => lists.created.push(name(path)),
                (true, false) => lists.deleted.push(name(path)),
                (true, true) if then.map(|e| &e.now) != now.map(|e| &e.now) => lists.changed.push(name(path)),
                _ => {}
            }
        }
        lists
    }
}

fn name(path: &Path) -> String {
    path.to_string_lossy().into_owned()
}

/// Parse `git diff --raw -z --no-renames`: `:<mode> <mode> <id> <id> <status>`,
/// then the path, each ended by a NUL.
fn parse_raw(raw: &[u8]) -> io::Result<BTreeMap<PathBuf, Option<BaseBlob>>> {
    let mut found: BTreeMap<PathBuf, Option<BaseBlob>> = BTreeMap::new();
    let mut fields = raw.split(|b| *b == 0).filter(|f| !f.is_empty());
    while let Some(info) = fields.next() {
        let info = String::from_utf8_lossy(info);
        let mut parts = info.trim_start_matches(':').split(' ');
        let (Some(mode), Some(id), Some(path)) = (parts.next(), parts.nth(1), fields.next()) else {
            return Err(io::Error::other(format!(
                "cannot read this line of git diff --raw: {info}"
            )));
        };
        let base = (mode != NO_MODE).then(|| BaseBlob {
            mode: mode.to_string(),
            id: id.to_string(),
        });
        // An unmerged path has a second line, which knows its base.
        let known = found
            .entry(PathBuf::from(OsString::from(OsStr::from_bytes(path))))
            .or_default();
        *known = known.take().or(base);
    }
    Ok(found)
}

fn look_at(
    root: &Path,
    differing: BTreeMap<PathBuf, Option<BaseBlob>>,
    untracked: &BTreeSet<PathBuf>,
) -> BTreeMap<PathBuf, Entry> {
    let mut all = differing;
    for path in untracked {
        all.entry(path.clone()).or_default();
    }
    all.into_iter()
        .filter(|(path, _)| !scope::is_harness_store(&name(path)))
        .map(|(path, base)| {
            let now = match on_disk(&root.join(&path)) {
                Ok(Some(found)) => Now::There(found),
                Ok(None) => Now::Missing,
                Err(_) => Now::Unreadable,
            };
            let untracked = untracked.contains(&path);
            (path, Entry { base, now, untracked })
        })
        // Gone again, and the base never had it.
        .filter(|(_, entry)| entry.base.is_some() || entry.now != Now::Missing)
        .collect()
}

/// Regular files only: a link that was taken out of the index counts as changed.
async fn is_as_in_base(worktree: &Path, path: &Path, base: &BaseBlob, now: &Now) -> io::Result<bool> {
    let Now::There(OnDisk::File { executable, .. }) = now else {
        return Ok(false);
    };
    if base.mode != if *executable { "100755" } else { "100644" } {
        return Ok(false);
    }
    let id = output(git(worktree).args(["hash-object", "--"]).arg(path), Vec::new()).await?;
    Ok(String::from_utf8_lossy(&id).trim() == base.id)
}

#[cfg(test)]
mod tests;
