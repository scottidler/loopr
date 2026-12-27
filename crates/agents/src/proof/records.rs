//! The records of loopr in a target that commits them. `.loopr/taskstore` has the
//! reviews of earlier Works, and nobody who audits the branch may see those.

use std::path::Path;

use super::command;

/// `$1` is the commit to check out. Its history stays as it is, but no file below
/// `.loopr` is in the objects any more, and git shows a short note in its place. In the
/// checkout there is no `.loopr`, and git does not call it deleted.
const WITHOUT_RECORDS: &str = r#"
set -euo pipefail
git sparse-checkout set --no-cone '/*' '!/.loopr/'
git checkout -q --detach "$1"
objects=$(git rev-parse --git-path objects)
kept=$(printf '/*\n!/.loopr/\n' | git hash-object -w --stdin)
git rev-parse HEAD | git pack-objects -q --revs --stdout --filter="sparse:oid=$kept" > "$objects/kept"
mv "$objects/kept" .git/kept
rm -rf "$objects"
mkdir "$objects"
git index-pack --stdin < .git/kept > /dev/null
rm .git/kept
note=$(echo 'a record of loopr, which an audit does not see' | git hash-object -w --stdin)
git rev-list --objects --missing=print HEAD | sed -n "s|^?\(.*\)|create refs/replace/\1 $note|p" | git update-ref --stdin
"#;

/// Check out `commit` in `repo`, which has its history.
pub(super) async fn check_out(repo: &Path, commit: &str) -> Result<(), String> {
    let any = ["log", "-1", "--full-history", "--format=%H", commit, "--", ".loopr"];
    if command(repo, "git", &any).await?.is_empty() {
        command(repo, "git", &["checkout", "-q", "--detach", commit]).await?;
    } else {
        command(repo, "bash", &["-c", WITHOUT_RECORDS, "bash", commit]).await?;
    }
    Ok(())
}
