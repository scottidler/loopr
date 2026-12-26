//! A break in place, and its way back: after the run, on drop, and by the next
//! review after a kill.

use std::fs::{File, OpenOptions, Permissions};
use std::io::{self, Write};
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use serde::{Deserialize, Serialize};
use tracing::{error, instrument, warn};

use super::edit::Edit;
use super::{BreaksError, same_head};
use crate::changes::git::{git, output};

/// Name of the stored original in the checkout's own git directory. It is not
/// in the worktree, so no check sees it, and it goes away with the checkout.
const STORE: &str = "loopr-break.json";

/// Cargo compares times and Python whole seconds. A file whose time does not
/// move by one keeps its old build.
const STEP: Duration = Duration::from_secs(1);

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "kebab-case")]
struct Stored {
    commit: String,
    file: String,
    mode: u32,
    original: String,
    broken: String,
}

pub(super) async fn store(checkout: &Path) -> io::Result<PathBuf> {
    let raw = output(git(checkout).args(["rev-parse", "--absolute-git-dir"]), Vec::new()).await?;
    let dir = String::from_utf8(raw).map_err(io::Error::other)?;
    Ok(Path::new(dir.trim_end_matches('\n')).join(STORE))
}

/// Holds a broken file, and restores it on drop.
pub(super) struct Applied {
    store: PathBuf,
    path: PathBuf,
    permissions: Permissions,
    original: String,
    /// The time of the broken file.
    broken_at: SystemTime,
    done: bool,
}

impl Applied {
    /// Has no await point, so a dropped task cannot stop between the two
    /// writes.
    pub(super) fn write(store: &Path, commit: &str, file: &str, edit: Edit) -> io::Result<Self> {
        let Edit {
            path,
            permissions,
            original,
            broken,
        } = edit;
        let stored = Stored {
            commit: commit.to_string(),
            file: file.to_string(),
            mode: permissions.mode(),
            original,
            broken,
        };
        save(store, &stored)?;
        let mut applied = Self {
            store: store.to_path_buf(),
            path,
            permissions,
            original: stored.original,
            broken_at: SystemTime::UNIX_EPOCH,
            done: false,
        };
        applied.broken_at = replace(
            &applied.path,
            &stored.broken,
            &applied.permissions,
            SystemTime::UNIX_EPOCH,
        )?;
        Ok(applied)
    }

    pub(super) fn restore(mut self) -> io::Result<()> {
        self.put_back()
    }

    /// Whatever the file holds now: a check can have reformatted the edit. When
    /// this fails, the stored bytes stay for the next review.
    fn put_back(&mut self) -> io::Result<()> {
        self.done = true;
        replace(&self.path, &self.original, &self.permissions, self.broken_at)?;
        std::fs::remove_file(&self.store)
    }
}

impl Drop for Applied {
    fn drop(&mut self) {
        if self.done {
            return;
        }
        if let Err(e) = self.put_back() {
            error!(file = %self.path.display(), error = %e, "breaks: the original bytes could not be written back");
        }
    }
}

/// Undo the break that a killed review left in `checkout`, and say in which
/// file. Has to run before the checks of a review.
#[instrument(level = "debug", skip_all, fields(checkout = %checkout.display()), err)]
pub async fn restore_leftover(checkout: &Path) -> Result<Option<String>, BreaksError> {
    let store = store(checkout).await?;
    let raw = match std::fs::read(&store) {
        Ok(raw) => raw,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e.into()),
    };
    let stored: Stored = serde_json::from_slice(&raw).map_err(io::Error::other)?;
    let path = checkout.canonicalize()?.join(&stored.file);
    let now = std::fs::read(&path).ok();
    let is_broken = now.as_deref() == Some(stored.broken.as_bytes());
    if now.as_deref() != Some(stored.original.as_bytes()) {
        if !is_broken {
            match same_head(checkout, &stored.commit).await {
                Ok(()) => {}
                Err(moved @ BreaksError::WrongHead { .. }) => {
                    // The file belongs to another commit, and the edit is gone.
                    warn!(file = %stored.file, reason = %moved, "breaks: dropped the leftover of another commit");
                    std::fs::remove_file(&store)?;
                    return Ok(None);
                }
                Err(e) => return Err(e),
            }
        }
        let permissions = Permissions::from_mode(stored.mode);
        replace(&path, &stored.original, &permissions, SystemTime::UNIX_EPOCH).map_err(|source| {
            BreaksError::NotRestored {
                file: stored.file.clone(),
                source,
            }
        })?;
    }
    let _ = std::fs::remove_file(temporary(&path)?);
    std::fs::remove_file(&store)?;
    warn!(file = %stored.file, "breaks: restored the file that a killed review left broken");
    Ok(Some(stored.file))
}

/// On disk before the break is, or a power loss could keep only the break.
fn save(store: &Path, stored: &Stored) -> io::Result<()> {
    let tmp = store.with_extension("tmp");
    let mut file = File::create(&tmp)?;
    file.write_all(&serde_json::to_vec(stored).map_err(io::Error::other)?)?;
    file.sync_all()?;
    std::fs::rename(&tmp, store)
}

fn temporary(path: &Path) -> io::Result<PathBuf> {
    let name = path
        .file_name()
        .ok_or_else(|| io::Error::other("the path has no file name"))?;
    Ok(path.with_file_name(format!(".{}.loopr-break", name.to_string_lossy())))
}

/// Swap the content of `path` in one step and return its new time: at least
/// `STEP` after `floor` and after the time it had. Never writes through a
/// symlink that took the place of the file or of a folder above it.
fn replace(path: &Path, content: &str, permissions: &Permissions, floor: SystemTime) -> io::Result<SystemTime> {
    let folder = path
        .parent()
        .ok_or_else(|| io::Error::other("the path has no folder"))?;
    if folder.canonicalize()? != folder {
        return Err(io::Error::other(format!(
            "{} is reached through a symlink",
            path.display()
        )));
    }
    let had = match std::fs::symlink_metadata(path) {
        Ok(meta) => meta.modified()?,
        Err(e) if e.kind() == io::ErrorKind::NotFound => floor,
        Err(e) => return Err(e),
    };
    let time = SystemTime::now().max(had.max(floor) + STEP);
    let tmp = temporary(path)?;
    let _ = std::fs::remove_file(&tmp);
    let mut file = OpenOptions::new().write(true).create_new(true).open(&tmp)?;
    let written = file
        .write_all(content.as_bytes())
        .and_then(|()| file.set_permissions(permissions.clone()))
        .and_then(|()| file.set_modified(time))
        .and_then(|()| std::fs::rename(&tmp, path));
    if written.is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    written.map(|()| time)
}
