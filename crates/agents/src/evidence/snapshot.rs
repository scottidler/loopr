//! `ScopeSnapshot`: one digest over the Work's in-scope files, taken before and
//! after a `bash` call to tell whether the command changed any of them.
//!
//! A command left running in the background can write after the second
//! snapshot. That is out of reach here.

use std::fs::File;
use std::io::{self, Read};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::Stdio;

use sha2::{Digest, Sha256};
use tokio::process::Command;
use tracing::{debug, instrument, warn};

use crate::scope;

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum ScopeSnapshot {
    /// The Work declares no scope. Nothing is hashed, because test artifacts
    /// would then clear every run. The reviewer prompt covers this case.
    Unscoped,
    Hashed([u8; 32]),
    Failed,
}

impl ScopeSnapshot {
    /// Digest every tracked or unignored file under `scope_files`: its path,
    /// kind, executable bit and content. The index is not part of it.
    #[instrument(level = "debug", skip_all, fields(path = %worktree.display(), scope = scope_files.len()))]
    pub(crate) async fn take(worktree: &Path, scope_files: &[String]) -> Self {
        if scope_files.is_empty() {
            return Self::Unscoped;
        }
        match digest(worktree, scope_files).await {
            Ok(digest) => Self::Hashed(digest),
            Err(e) => {
                warn!(error = %e, "evidence: hashing the in-scope files failed; counting them as changed");
                Self::Failed
            }
        }
    }

    /// Fails closed: a snapshot that could not be taken counts as a change.
    pub(crate) fn changed_since(&self, before: &Self) -> bool {
        matches!(self, Self::Failed) || matches!(before, Self::Failed) || self != before
    }
}

async fn digest(worktree: &Path, scope_files: &[String]) -> io::Result<[u8; 32]> {
    let paths = in_scope_files(worktree, scope_files).await?;
    debug!(files = paths.len(), "evidence: hashing in-scope files");
    let root = worktree.to_path_buf();
    tokio::task::spawn_blocking(move || digest_files(&root, &paths))
        .await
        .map_err(io::Error::other)?
}

/// `ls-files -c` keeps listing a tracked file after it is deleted, and lists an
/// unmerged one once per stage.
async fn in_scope_files(worktree: &Path, scope_files: &[String]) -> io::Result<Vec<String>> {
    let output = Command::new("git")
        .arg("-C")
        .arg(worktree)
        .args(["ls-files", "-co", "--exclude-standard", "-z"])
        .stdin(Stdio::null())
        .output()
        .await?;
    if !output.status.success() {
        return Err(io::Error::other(format!(
            "git ls-files failed: {}",
            String::from_utf8_lossy(&output.stderr)
        )));
    }
    let mut listed = Vec::new();
    for raw in output.stdout.split(|b| *b == 0).filter(|raw| !raw.is_empty()) {
        match std::str::from_utf8(raw) {
            Ok(path) => listed.push(path.to_string()),
            // A name that is not UTF-8 cannot be opened from its lossy form.
            Err(_) => {
                let lossy = String::from_utf8_lossy(raw).into_owned();
                if !scope::partition_by_scope(std::slice::from_ref(&lossy), scope_files)
                    .0
                    .is_empty()
                {
                    return Err(io::Error::other(format!("in-scope path is not UTF-8: {lossy}")));
                }
            }
        }
    }
    let (mut in_scope, _) = scope::partition_by_scope(&listed, scope_files);
    in_scope.sort_unstable();
    in_scope.dedup();
    Ok(in_scope)
}

fn digest_files(root: &Path, paths: &[String]) -> io::Result<[u8; 32]> {
    let mut all = Sha256::new();
    for path in paths {
        let full: PathBuf = root.join(path);
        // A link is hashed as its target text and never followed.
        let meta = match std::fs::symlink_metadata(&full) {
            Ok(meta) => meta,
            // Deleted, or a parent directory became a file: same as not listed.
            Err(e) if matches!(e.kind(), io::ErrorKind::NotFound | io::ErrorKind::NotADirectory) => continue,
            Err(e) => return Err(e),
        };
        all.update(path.as_bytes());
        all.update([0]);
        if meta.is_symlink() {
            all.update(b"l");
            all.update(std::fs::read_link(&full)?.as_os_str().as_bytes());
            all.update([0]);
        } else if meta.is_file() {
            all.update(if meta.permissions().mode() & 0o111 == 0 { b"f" } else { b"x" });
            all.update(digest_content(&full)?);
        } else {
            // A submodule, a nested repository, a FIFO: its content is not
            // read (reading a FIFO would block).
            all.update(b"o");
        }
    }
    Ok(all.finalize().into())
}

pub(crate) fn digest_content(path: &Path) -> io::Result<[u8; 32]> {
    let mut file = File::open(path)?;
    let mut hasher = Sha256::new();
    let mut buffer = [0u8; 64 * 1024];
    loop {
        match file.read(&mut buffer) {
            Ok(0) => return Ok(hasher.finalize().into()),
            Ok(n) => hasher.update(&buffer[..n]),
            Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
            Err(e) => return Err(e),
        }
    }
}

#[cfg(test)]
mod tests;
