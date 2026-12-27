//! The patch of a whole worktree against its base: committed or not, tracked
//! or not, in scope or not. The worktree's own index is not touched.

use std::ffi::OsString;
use std::io;
use std::os::unix::ffi::{OsStrExt, OsStringExt};
use std::path::{Path, PathBuf};

use serde::Serialize;
use tracing::{instrument, warn};

use super::git::{git, index_path, output};
use super::{Now, Snapshot, name};
use crate::evidence::OnDisk;
use crate::scope::TASKSTORE_PREFIX;

/// A file whose old or new content is larger is named, without its content.
const LARGE_FILE_BYTES: u64 = 1024 * 1024;

/// How the part of each file starts.
const HEADER: &str = "diff --git ";

#[derive(Debug, PartialEq, Eq)]
pub(crate) struct Patch {
    pub(crate) text: String,
    pub(crate) large_files: Vec<LargeFile>,
    /// Files whose diff is not UTF-8, which the JSON of the trace cannot hold.
    pub(crate) not_utf8: Vec<String>,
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
        Self::take_of(worktree, base, snapshot, |_| true).await
    }

    /// The same with the `wanted` paths alone.
    pub(crate) async fn take_of(
        worktree: &Path,
        base: &str,
        snapshot: &Snapshot,
        wanted: impl Fn(&str) -> bool,
    ) -> io::Result<Self> {
        let base_sizes = base_sizes(worktree, snapshot).await?;
        let mut large_files = Vec::new();
        let mut left_out: Vec<PathBuf> = Vec::new();
        let mut new_files = Vec::new();
        for ((path, entry), base_size) in snapshot.files.iter().zip(base_sizes) {
            if !wanted(&name(path)) {
                left_out.push(path.clone());
                continue;
            }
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
        let diff = Diff {
            worktree,
            base,
            index: &index,
            left_out: &left_out,
        };
        let taken = diff.take(new_files).await;
        if let Err(e) = tokio::fs::remove_file(&index).await {
            warn!(error = %e, path = %index.display(), "copy of the index not removed");
        }
        let (text, not_utf8) = taken?;
        Ok(Self {
            text,
            large_files,
            not_utf8,
        })
    }

    /// The files whose change is not in `text`, as a sentence. Empty when it has all.
    pub(crate) fn what_is_missing(&self) -> String {
        let large = self.large_files.iter().map(|file| &file.path);
        let missing: Vec<String> = large.chain(&self.not_utf8).map(|path| format!("{path:?}")).collect();
        if missing.is_empty() {
            return String::new();
        }
        format!("Changed too, and too large or no text: {}.", missing.join(", "))
    }
}

/// The patch cut before every header. Any other line that git writes starts
/// with a character that marks what it is.
fn parts(patch: &[u8]) -> Vec<&[u8]> {
    let mut parts = Vec::new();
    let (mut start, mut at) = (0, 0);
    for line in patch.split_inclusive(|b| *b == b'\n') {
        if line.starts_with(HEADER.as_bytes()) && at > start {
            parts.push(&patch[start..at]);
            start = at;
        }
        at += line.len();
    }
    parts.push(&patch[start..]);
    parts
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

/// A copy of the worktree's index, in the same git directory. It keeps the time of the
/// index: git reads a file again when it is not older than the index, and with a newer
/// copy it would miss an edit of the same size from that moment.
pub(super) async fn index_copy(worktree: &Path) -> io::Result<PathBuf> {
    let index = index_path(worktree).await?;
    let copy = index.with_extension("loopr-patch");
    let written = tokio::fs::metadata(&index).await?.modified()?;
    tokio::fs::copy(&index, &copy).await?;
    let file = tokio::fs::File::options().write(true).open(&copy).await?;
    file.into_std().await.set_modified(written)?;
    Ok(copy)
}

/// `git diff` of the worktree against `base`, through a copy of the index.
struct Diff<'a> {
    worktree: &'a Path,
    base: &'a str,
    index: &'a Path,
    left_out: &'a [PathBuf],
}

impl Diff<'_> {
    /// The patch, and the files that are not in it because their part is not
    /// UTF-8. `new_files` are untracked paths, each ended by a NUL.
    async fn take(&self, new_files: Vec<u8>) -> io::Result<(String, Vec<String>)> {
        // `git diff` skips untracked files, so the copy is told about them.
        output(
            git(self.worktree).env("GIT_INDEX_FILE", self.index).args([
                "add",
                "--intent-to-add",
                "--pathspec-from-file=-",
                "--pathspec-file-nul",
            ]),
            new_files,
        )
        .await?;
        let patch = self.run(&["--binary", "--unified=3"]).await?;
        match String::from_utf8(patch) {
            Ok(text) => Ok((text, Vec::new())),
            Err(e) => self.without_not_utf8(e.as_bytes()).await,
        }
    }

    /// Git writes the bytes of a file without a NUL as they are.
    async fn without_not_utf8(&self, patch: &[u8]) -> io::Result<(String, Vec<String>)> {
        let headers = self.headers().await?;
        let mut text = String::new();
        let mut not_utf8: Vec<String> = Vec::new();
        for part in parts(patch) {
            if let Ok(part) = std::str::from_utf8(part) {
                text.push_str(part);
                continue;
            }
            let header = part.split(|b| *b == b'\n').next().unwrap_or_default();
            let Some((_, path)) = headers.iter().find(|(h, _)| h.as_bytes() == header) else {
                return Err(io::Error::other(format!(
                    "a part of the patch is not UTF-8, and its file is unknown: {}",
                    String::from_utf8_lossy(header)
                )));
            };
            // A change of the type, such as file to link, has two parts.
            if !not_utf8.contains(path) {
                not_utf8.push(path.clone());
            }
        }
        Ok((text, not_utf8))
    }

    /// The header and the name of every file in the patch. The header holds the
    /// name as git quotes it, which it also does in a list without `-z`.
    async fn headers(&self) -> io::Result<Vec<(String, String)>> {
        let quoted = self.run(&["--name-only"]).await?;
        let raw = self.run(&["--name-only", "-z"]).await?;
        let quoted = String::from_utf8_lossy(&quoted).into_owned();
        let raw = String::from_utf8_lossy(&raw).into_owned();
        Ok(quoted
            .lines()
            .zip(raw.split_terminator('\0'))
            .map(|(quoted, raw)| {
                let header = match quoted.strip_prefix('"') {
                    Some(rest) => format!("{HEADER}\"a/{rest} \"b/{rest}"),
                    None => format!("{HEADER}a/{quoted} b/{quoted}"),
                };
                (header, raw.to_string())
            })
            .collect())
    }

    async fn run(&self, format: &[&str]) -> io::Result<Vec<u8>> {
        output(
            git(self.worktree)
                .env("GIT_INDEX_FILE", self.index)
                // The exclusions are pathspec magic, each literal by itself.
                .arg("--no-literal-pathspecs")
                .args(["-c", "diff.autoRefreshIndex=true", "-c", "core.quotePath=true"])
                .args(["diff", "--no-color", "--no-ext-diff", "--no-textconv"])
                .args(["--no-renames", "--no-relative", "--submodule=short"])
                .args(["--src-prefix=a/", "--dst-prefix=b/"])
                .args(format)
                .args([self.base, "--", "."])
                .arg(exclude(Path::new(TASKSTORE_PREFIX)))
                .args(self.left_out.iter().map(|p| exclude(p))),
            Vec::new(),
        )
        .await
    }
}
