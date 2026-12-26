//! Brings the checkout to the commit of the Bundle. An Implementer leaves the
//! edits that are outside of its files in the warm checkout, uncommitted, and
//! nobody merges them. A check that sees them says nothing about the Bundle.

use std::ffi::OsStr;
use std::io;
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};

use tracing::{instrument, warn};

use super::{BreaksError, same_head};
use crate::changes::git::{git, output};
use crate::scope;

/// Undo every uncommitted change of a tracked file in `checkout`, and say in
/// which files. A new file that is no part of `commit` stays, staged or not: it
/// can be a build cache or an environment that the checks need.
#[instrument(level = "debug", skip_all, fields(checkout = %checkout.display(), commit), err)]
pub async fn put_back(checkout: &Path, commit: &str) -> Result<Vec<PathBuf>, BreaksError> {
    same_head(checkout, commit).await?;
    let staged = files(checkout, &["diff-index", "--cached", "--name-only", "-z", commit]).await?;
    if !staged.is_empty() {
        let reset = ["reset", "-q", "--pathspec-from-file=-", "--pathspec-file-nul", commit];
        output(git(checkout).args(reset), listed(&staged)).await?;
    }
    let diff = ["diff", "--name-only", "--no-ext-diff", "--ignore-submodules=all", "-z"];
    let changed = files(checkout, &diff).await?;
    if !changed.is_empty() {
        output(
            git(checkout).args(["checkout-index", "-f", "-z", "--stdin"]),
            listed(&changed),
        )
        .await?;
        warn!(files = ?changed, "reviewer: put back what the Bundle does not have");
    }
    Ok(changed)
}

async fn files(checkout: &Path, args: &[&str]) -> io::Result<Vec<PathBuf>> {
    let raw = output(git(checkout).args(args), Vec::new()).await?;
    let files = raw.split(|b| *b == 0).filter(|file| !file.is_empty());
    let files = files.filter(|file| !scope::is_harness_store(&String::from_utf8_lossy(file)));
    Ok(files.map(|file| PathBuf::from(OsStr::from_bytes(file))).collect())
}

fn listed(files: &[PathBuf]) -> Vec<u8> {
    let files = files.iter().map(|file| file.as_os_str().as_bytes());
    files.flat_map(|file| [file, b"\0"].concat()).collect()
}
