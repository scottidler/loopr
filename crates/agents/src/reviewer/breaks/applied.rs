//! A break in place, and its way back: after the run, on drop, and by the next
//! review after a kill.

use std::fs::{File, OpenOptions, Permissions};
use std::io::{self, Write};
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use serde::{Deserialize, Serialize};
use tracing::{error, instrument, warn};
use uuid::Uuid;

use super::edit::{Edit, check_file};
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
    /// The name of the temporary file beside `file`.
    temporary: String,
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
    temporary: PathBuf,
    permissions: Permissions,
    original: String,
    broken: String,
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
            temporary: format!("{}{}", temporary_prefix(&path)?, Uuid::now_v7()),
            mode: permissions.mode(),
            original,
            broken,
        };
        save(store, &stored)?;
        let mut applied = Self {
            store: store.to_path_buf(),
            temporary: path.with_file_name(&stored.temporary),
            path,
            permissions,
            original: stored.original,
            broken: stored.broken,
            broken_at: SystemTime::UNIX_EPOCH,
            done: false,
        };
        applied.broken_at = replace(
            &applied.path,
            &applied.temporary,
            &applied.broken,
            &applied.permissions,
            SystemTime::UNIX_EPOCH,
        )?;
        Ok(applied)
    }

    /// Whether the file still has exactly the edit.
    pub(super) fn is_in_place(&self) -> bool {
        let is_file = std::fs::symlink_metadata(&self.path).is_ok_and(|meta| meta.is_file());
        is_file && std::fs::read(&self.path).is_ok_and(|now| now == self.broken.as_bytes())
    }

    pub(super) fn restore(mut self) -> io::Result<()> {
        self.put_back()
    }

    /// Whatever the file holds now: a check can have reformatted the edit. When
    /// this fails, the stored bytes stay for the next review.
    fn put_back(&mut self) -> io::Result<()> {
        self.done = true;
        replace(
            &self.path,
            &self.temporary,
            &self.original,
            &self.permissions,
            self.broken_at,
        )?;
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
/// file. Has to run before the checks of a review. The checks can write where
/// the leftover is, so what it names is checked like the file of a break.
#[instrument(level = "debug", skip_all, fields(checkout = %checkout.display()), err)]
pub async fn restore_leftover(checkout: &Path) -> Result<Option<String>, BreaksError> {
    let store = store(checkout).await?;
    let raw = match std::fs::read(&store) {
        Ok(raw) => raw,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e.into()),
    };
    let stored: Stored = serde_json::from_slice(&raw).map_err(io::Error::other)?;
    if let Err(why) = check_stored(checkout, &stored).await? {
        return Err(BreaksError::BadLeftover { store, why });
    }
    let path = checkout.canonicalize()?.join(&stored.file);
    let temporary = path.with_file_name(&stored.temporary);
    // Half written when the kill came while the file was replaced.
    match std::fs::remove_file(&temporary) {
        Err(e) if e.kind() != io::ErrorKind::NotFound => return Err(e.into()),
        _ => {}
    }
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
        let restored = replace(
            &path,
            &temporary,
            &stored.original,
            &permissions,
            SystemTime::UNIX_EPOCH,
        );
        restored.map_err(|source| BreaksError::NotRestored {
            file: stored.file.clone(),
            source,
        })?;
    }
    std::fs::remove_file(&store)?;
    warn!(file = %stored.file, "breaks: restored the file that a killed review left broken");
    Ok(Some(stored.file))
}

async fn check_stored(checkout: &Path, stored: &Stored) -> io::Result<Result<(), String>> {
    let Stored {
        commit,
        file,
        temporary,
        ..
    } = stored;
    if commit.is_empty() || !commit.chars().all(|c| c.is_ascii_hexdigit()) {
        return Ok(Err(format!("`{commit}` is not a commit")));
    }
    if let Err(why) = check_file(checkout, commit, file).await? {
        return Ok(Err(why));
    }
    let own = temporary.strip_prefix(&temporary_prefix(Path::new(file))?);
    if !own.is_some_and(|id| Uuid::parse_str(id).is_ok()) {
        return Ok(Err(format!("`{temporary}` is not the temporary file of `{file}`")));
    }
    Ok(Ok(()))
}

/// On disk before the break is, or a power loss could keep only the break.
fn save(store: &Path, stored: &Stored) -> io::Result<()> {
    let tmp = store.with_extension("tmp");
    let mut file = File::create(&tmp)?;
    file.write_all(&serde_json::to_vec(stored).map_err(io::Error::other)?)?;
    file.sync_all()?;
    std::fs::rename(&tmp, store)
}

/// The id behind it makes the name one that nobody else has.
fn temporary_prefix(path: &Path) -> io::Result<String> {
    let name = path
        .file_name()
        .ok_or_else(|| io::Error::other("the path has no file name"))?;
    Ok(format!(".{}.loopr-break-", name.to_string_lossy()))
}

/// Swap the content of `path` in one step and return its new time: at least
/// `STEP` after `floor` and after the time it had. Never writes through a
/// symlink that took the place of the file or of a folder above it, and never
/// to a `temporary` that is there already.
fn replace(
    path: &Path,
    temporary: &Path,
    content: &str,
    permissions: &Permissions,
    floor: SystemTime,
) -> io::Result<SystemTime> {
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
    let mut file = OpenOptions::new().write(true).create_new(true).open(temporary)?;
    let written = file
        .write_all(content.as_bytes())
        .and_then(|()| file.set_permissions(permissions.clone()))
        .and_then(|()| file.set_modified(time))
        .and_then(|()| std::fs::rename(temporary, path));
    if written.is_err() {
        let _ = std::fs::remove_file(temporary);
    }
    written.map(|()| time)
}
