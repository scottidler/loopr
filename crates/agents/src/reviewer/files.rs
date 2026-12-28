//! The files of a Bundle without a change, for the Reviewer. They come out of git and never
//! from a checkout: the target can have any branch checked out, a checkout can have edits
//! that nobody merges, and a link in it can lead anywhere.

use std::path::Path;

use tracing::instrument;

use domain::Bundle;

use super::{ReviewerError, cap_str};
use crate::changes::git::{git, output};

/// The commit that the Work of `bundle` started from. The branch of the attempt still is
/// there: `done` is refused when it has a commit of its own.
pub(super) async fn commit_of(target: &Path, bundle: &Bundle) -> Result<String, ReviewerError> {
    let branch = format!("refs/heads/{}^{{commit}}", bundle.branch_name);
    let commit = output(git(target).args(["rev-parse", "--verify", &branch]), Vec::new()).await;
    let commit = commit.map_err(|e| ReviewerError::Git(format!("the commit that the Work started from: {e}")))?;
    Ok(String::from_utf8_lossy(&commit).trim().to_string())
}

/// What `commit` has at each of `paths`, in at most `cap` bytes together. Each file gets its
/// share of them, and at least 2048. What is no file is said in words, so that one path does
/// not fail the review.
#[instrument(level = "debug", skip_all, fields(target = %target.display(), commit, path_count = paths.len(), cap), err)]
pub async fn read_file_contents(
    target: &Path,
    commit: &str,
    paths: &[String],
    cap: usize,
) -> Result<Vec<(String, String)>, ReviewerError> {
    let share = (cap / paths.len().max(1)).max(2048);
    let mut left = cap;
    let mut files = Vec::with_capacity(paths.len());
    for path in paths {
        let shown = if left == 0 {
            "(aggregate cap exhausted before reaching this file)".to_string()
        } else {
            let content = content(target, commit, path).await;
            let content = content.unwrap_or_else(|e| format!("(read error: {e})"));
            let shown = cap_str(&content, share.min(left));
            left = left.saturating_sub(shown.len());
            shown
        };
        files.push((path.clone(), shown));
    }
    Ok(files)
}

async fn content(target: &Path, commit: &str, path: &str) -> std::io::Result<String> {
    let path = path.strip_prefix("./").unwrap_or(path).trim_end_matches('/');
    let mut listing = git(target);
    listing.args(["ls-tree", "-z", "--full-tree", commit, "--", path]);
    let entry = output(&mut listing, Vec::new()).await?;
    let entry = String::from_utf8_lossy(&entry);
    // "<mode> <type> <object>\t<path>"
    let fields: Vec<&str> = entry
        .split('\t')
        .next()
        .unwrap_or_default()
        .split_whitespace()
        .collect();
    let text = async |object: &str| {
        let blob = output(git(target).args(["cat-file", "blob", object]), Vec::new()).await?;
        Ok(String::from_utf8_lossy(&blob).into_owned())
    };
    match fields[..] {
        [] => Ok("(file not found)".to_string()),
        ["120000", _, object] => Ok(format!("(a symbolic link to {:?})", text(object).await?)),
        [_, "blob", object] => text(object).await,
        [_, "tree", _] => Ok("(a folder)".to_string()),
        _ => Ok("(no file)".to_string()),
    }
}
