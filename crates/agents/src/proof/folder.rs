//! `<target>/.loopr/audits/<audit-id>-<unique>`: where the checkouts of a running
//! audit are.

use std::fs::Permissions;
use std::io::{ErrorKind, Result};
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::time::Duration;

use domain::AuditId;
use tracing::warn;
use uuid::Uuid;

/// Killed processes can write for a moment longer.
const REMOVALS: usize = 50;
const BETWEEN_REMOVALS: Duration = Duration::from_millis(100);

/// Removed when it is dropped.
#[derive(Debug)]
pub(super) struct Folder(PathBuf);

impl Folder {
    /// An audit that begins again has the same id, so the id alone is not enough:
    /// its old folder can still be on its way out.
    pub(super) fn new(target: &Path, audit: &AuditId) -> Result<Self> {
        let path = audits(target).join(format!("{audit}-{}", Uuid::now_v7().simple()));
        std::fs::create_dir_all(&path)?;
        Ok(Self(path))
    }

    /// One more folder in this one, which can go earlier.
    pub(super) fn below(&self, name: &str) -> Result<Self> {
        let path = self.0.join(format!("{name}-{}", Uuid::now_v7().simple()));
        std::fs::create_dir(&path)?;
        Ok(Self(path))
    }

    pub(super) fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for Folder {
    /// In a thread, because a build can be large, and the runtime may be ending. If
    /// the daemon is gone before it has finished, `remove_leftovers` does the rest.
    fn drop(&mut self) {
        let path = std::mem::take(&mut self.0);
        std::thread::spawn(move || {
            for _ in 1..REMOVALS {
                if remove(&path).is_ok() {
                    return;
                }
                std::thread::sleep(BETWEEN_REMOVALS);
            }
            if let Err(e) = remove(&path) {
                warn!(path = %path.display(), error = %e, "the checkouts of an audit could not be removed");
            }
        });
    }
}

fn audits(target: &Path) -> PathBuf {
    target.join(".loopr").join("audits")
}

/// Remove the checkouts of every audit, and say how many audits had some. For the
/// start of the daemon, when no audit runs yet.
pub fn remove_leftovers(target: &Path) -> Result<usize> {
    let entries = match std::fs::read_dir(audits(target)) {
        Err(e) if e.kind() == ErrorKind::NotFound => return Ok(0),
        entries => entries?,
    };
    let mut removed = 0;
    for entry in entries {
        let entry = entry?;
        let ours = entry.file_name().to_string_lossy().starts_with("ad-") && entry.file_type()?.is_dir();
        if ours {
            remove(&entry.path())?;
            removed += 1;
        }
    }
    Ok(removed)
}

/// Remove a folder in which code of others has run: some folders in it can be
/// closed even for their owner, and so is the one that an overlay works in.
fn remove(path: &Path) -> Result<()> {
    open(path)?;
    match std::fs::remove_dir_all(path) {
        Err(e) if e.kind() == ErrorKind::NotFound => Ok(()),
        removed => removed,
    }
}

fn open(folder: &Path) -> Result<()> {
    match std::fs::set_permissions(folder, Permissions::from_mode(0o700)) {
        Err(e) if e.kind() == ErrorKind::NotFound => return Ok(()),
        opened => opened?,
    }
    for entry in std::fs::read_dir(folder)? {
        let entry = entry?;
        // Not through a link: it can lead out of here.
        if entry.file_type()?.is_dir() {
            open(&entry.path())?;
        }
    }
    Ok(())
}
