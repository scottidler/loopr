//! The patch of a whole worktree against its base: committed or not, tracked
//! or not, in scope or not. The worktree's own index is not touched.

use std::ffi::OsString;
use std::io;
use std::os::unix::ffi::{OsStrExt, OsStringExt};
use std::path::{Path, PathBuf};

use serde::Serialize;
use tracing::{instrument, warn};

use super::git::{git, output};
use super::{Now, Snapshot, name};
use crate::evidence::OnDisk;
use crate::scope::TASKSTORE_PREFIX;

/// A file whose old or new content is larger is named, without its content.
const LARGE_FILE_BYTES: u64 = 1024 * 1024;

#[derive(Debug, PartialEq, Eq)]
pub(crate) struct Patch {
    pub(crate) text: String,
    pub(crate) large_files: Vec<LargeFile>,
}

#[derive(Debug, PartialEq, Eq, Serialize)]
pub(crate) struct LargeFile {
    path: String,
    /// The size now, or the size in the base when the file is gone.
    bytes: u64,
}

impl Patch {
    /// `snapshot` must be the present state of `worktree` against `base`.
    #[instrument(level = "debug", skip_all, fields(path = %worktree.display(), base_sha = base), err)]
    pub(crate) async fn take(worktree: &Path, base: &str, snapshot: &Snapshot) -> io::Result<Self> {
        let base_sizes = base_sizes(worktree, snapshot).await?;
        let mut large_files = Vec::new();
        let mut left_out: Vec<PathBuf> = Vec::new();
        let mut new_files = Vec::new();
        for ((path, entry), base_size) in snapshot.files.iter().zip(base_sizes) {
            let size = match &entry.now {
                Now::There(OnDisk::File { bytes, .. }) => Some(*bytes),
                _ => None,
            };
            if size.unwrap_or(0).max(base_size) > LARGE_FILE_BYTES {
                large_files.push(LargeFile {
                    path: name(path),
                    bytes: size.unwrap_or(base_size),
                });
                left_out.push(path.clone());
            } else if entry.untracked && matches!(entry.now, Now::There(OnDisk::File { .. } | OnDisk::Link(_))) {
                new_files.extend_from_slice(path.as_os_str().as_bytes());
                new_files.push(0);
            }
        }
        let index = index_copy(worktree).await?;
        let text = diff(worktree, base, &index, new_files, &left_out).await;
        if let Err(e) = tokio::fs::remove_file(&index).await {
            warn!(error = %e, path = %index.display(), "copy of the index not removed");
        }
        let text = text?;
        Ok(Self {
            text: String::from_utf8_lossy(&text).into_owned(),
            large_files,
        })
    }
}

fn exclude(path: &Path) -> OsString {
    let mut spec = b":(top,exclude,literal)".to_vec();
    spec.extend_from_slice(path.as_os_str().as_bytes());
    OsString::from_vec(spec)
}

/// The size of each file of the snapshot in the base, 0 when it is not there.
async fn base_sizes(worktree: &Path, snapshot: &Snapshot) -> io::Result<Vec<u64>> {
    let ids: String = snapshot
        .files
        .values()
        .filter_map(|e| e.base.as_ref())
        .map(|b| format!("{}\n", b.id))
        .collect();
    let sizes = output(
        git(worktree).args(["cat-file", "--batch-check=%(objectsize)"]),
        ids.into_bytes(),
    )
    .await?;
    let sizes = String::from_utf8_lossy(&sizes).into_owned();
    let mut sizes = sizes.lines();
    Ok(snapshot
        .files
        .values()
        .map(|e| {
            let size = e.base.as_ref().and_then(|_| sizes.next());
            // A submodule's commit is not in this repository.
            size.and_then(|s| s.parse().ok()).unwrap_or(0)
        })
        .collect())
}

/// A copy of the worktree's index, in the same git directory.
async fn index_copy(worktree: &Path) -> io::Result<PathBuf> {
    let path = output(
        git(worktree).args(["rev-parse", "--path-format=absolute", "--git-path", "index"]),
        Vec::new(),
    )
    .await?;
    let index = PathBuf::from(OsString::from_vec(path.trim_ascii_end().to_vec()));
    let copy = index.with_extension("loopr-patch");
    tokio::fs::copy(&index, &copy).await?;
    Ok(copy)
}

/// `new_files` are untracked paths, each ended by a NUL.
async fn diff(
    worktree: &Path,
    base: &str,
    index: &Path,
    new_files: Vec<u8>,
    left_out: &[PathBuf],
) -> io::Result<Vec<u8>> {
    // `git diff` skips untracked files, so the copy is told about them.
    output(
        git(worktree).env("GIT_INDEX_FILE", index).args([
            "add",
            "--intent-to-add",
            "--pathspec-from-file=-",
            "--pathspec-file-nul",
        ]),
        new_files,
    )
    .await?;
    output(
        git(worktree)
            .env("GIT_INDEX_FILE", index)
            // The exclusions are pathspec magic, each literal by itself.
            .arg("--no-literal-pathspecs")
            .args([
                "-c",
                "diff.autoRefreshIndex=true",
                "diff",
                "--no-color",
                "--no-ext-diff",
            ])
            .args([
                "--no-textconv",
                "--no-renames",
                "--no-relative",
                "--binary",
                "--unified=3",
            ])
            .args([
                "--submodule=short",
                "--src-prefix=a/",
                "--dst-prefix=b/",
                base,
                "--",
                ".",
            ])
            .arg(exclude(Path::new(TASKSTORE_PREFIX)))
            .args(left_out.iter().map(|p| exclude(p))),
        Vec::new(),
    )
    .await
}
