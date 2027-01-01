//! Idempotent injection of loopr's exclude patterns into git's `info/exclude`.
//!
//! The amended pattern list (vision.md Target Repo Layout; Phase 8 of
//! `docs/design/2026-06-09-code-review-remediation.md`):
//!   .loopr/taskstore/
//!   .loopr/worktrees/
//!   .loopr/socket
//!   .loopr/daemon.*       (covers daemon.pid / .version / .process-id / .startup-error)
//!   .loopr/config.yml
//!   .loopr/active-session
//!   .loopr/records/
//!   .loopr/costs.jsonl
//!   .loopr/prompts/
//!   .loopr/validating
//!   .loopr/leftovers/
//!   .loopr/audits/
//!   .taskstore/.gitignore
//!   .taskstore/.version
//!
//! `.loopr/taskstore/` holds the records. Git may not have them: a rollback or
//! a switch of branches would then change them
//! (`docs/plan/2027-01-01-records-out-of-git.md`).
//!
//! Injection is **per-pattern append**, not marker-gated all-or-nothing: a
//! `# loopr-managed` marker line is written for readability, but membership
//! is decided line-by-line so a list that GROWS in a later release reaches
//! already-init'd targets (the old marker-gate skipped them, leaving
//! e.g. `.loopr/records/` committable forever).
//! Whatever the user already has stays; only genuinely-missing patterns are
//! appended. A read error other than `NotFound` propagates rather than
//! clobbering the user's exclude file.

use std::collections::HashSet;
use std::ffi::OsString;
use std::io::ErrorKind;
use std::os::unix::ffi::OsStringExt;
use std::path::{Path, PathBuf};

use tracing::instrument;

use crate::error::WorktreeError;
use crate::ops;
use crate::records::RECORDS_DIR;

const LOOPR_EXCLUDE_MARKER: &str = "# loopr-managed";
const LOOPR_EXCLUDES: &[&str] = &[
    // The records, `store::TASKSTORE_SUBPATH`.
    ".loopr/taskstore/",
    ".loopr/worktrees/",
    ".loopr/socket",
    // Glob covers every daemon sentinel: daemon.pid, daemon.version,
    // daemon.process-id, daemon.startup-error.
    ".loopr/daemon.*",
    ".loopr/config.yml",
    // The per-target active-session pointer is run-local state.
    ".loopr/active-session",
    // `.loopr/records/` holds derived markdown summaries, rewritten by the
    // daemon as records change; never commit.
    ".loopr/records/",
    // `.loopr/costs.jsonl` is the per-run append-only LLM cost ledger
    // (Phase 6 cost audit). Run-local telemetry; never commit.
    ".loopr/costs.jsonl",
    // Prompts are seeded by `loopr init` from the baked tree; per vision
    // they are not committed by default (operators edit in place locally).
    ".loopr/prompts/",
    // `integrator::leftovers`: the note of a running validation, and what one
    // that was cut off had left in the target.
    ".loopr/validating",
    ".loopr/leftovers/",
    // `agents::proof`: the checkouts of a running audit.
    ".loopr/audits/",
    // The hooks that `loopr init` once installed ran `taskstore sync`, which
    // made a store in every new worktree. Exact paths: a target can keep a store of its own
    // there, and the store's `.gitignore` already hides the database.
    ".taskstore/.gitignore",
    ".taskstore/.version",
];

/// Returns how many patterns were added.
#[instrument(name = "worktree.ensure_loopr_excludes", level = "debug", skip_all, fields(repo_path = %repo_path.display()), err)]
pub fn ensure_loopr_excludes(repo_path: &Path) -> Result<usize, WorktreeError> {
    let exclude_path = exclude_path(repo_path)?;
    // A missing exclude file is the fresh-init case (empty). ANY other read
    // error (permissions, I/O) must propagate: silently `unwrap_or_default`
    // here would clobber a present-but-unreadable file with loopr's patterns
    // alone, destroying the user's content.
    let existing = match std::fs::read_to_string(&exclude_path) {
        Ok(s) => s,
        Err(e) if e.kind() == ErrorKind::NotFound => String::new(),
        Err(e) => return Err(e.into()),
    };

    let present: HashSet<&str> = existing.lines().map(str::trim).collect();
    let marker_present = present.contains(LOOPR_EXCLUDE_MARKER);
    let missing: Vec<&'static str> = LOOPR_EXCLUDES
        .iter()
        .copied()
        .filter(|p| !present.contains(*p))
        .collect();
    drop(present);

    if missing.is_empty() {
        return Ok(0);
    }
    let added = missing.len();

    if let Some(parent) = exclude_path.parent() {
        std::fs::create_dir_all(parent)?;
    }

    let mut content = existing;
    if !content.is_empty() && !content.ends_with('\n') {
        content.push('\n');
    }
    if !marker_present {
        content.push_str(LOOPR_EXCLUDE_MARKER);
        content.push('\n');
    }
    for pattern in missing {
        content.push_str(pattern);
        content.push('\n');
    }
    std::fs::write(&exclude_path, content)?;
    Ok(added)
}

/// The exclude file that git reads for `repo_path`. Git is asked, because a
/// linked worktree uses the one of the main repo.
fn exclude_path(repo_path: &Path) -> Result<PathBuf, WorktreeError> {
    let mut out = ops::stdout_of(repo_path, &["rev-parse", "--git-path", "info/exclude"])?;
    if out.last() == Some(&b'\n') {
        out.pop();
    }
    Ok(repo_path.join(OsString::from_vec(out)))
}

/// Whether git ignores the records. `false` when something wins over the
/// pattern of `ensure_loopr_excludes`, such as a negation in the target's
/// `.gitignore`. Git also says `false` for records that it tracks, so ask
/// `records_in_git` first.
#[instrument(name = "worktree.records_ignored", level = "debug", skip_all, fields(repo_path = %repo_path.display()), err)]
pub fn records_ignored(repo_path: &Path) -> Result<bool, WorktreeError> {
    let file = format!("{RECORDS_DIR}/works.jsonl");
    let args = ["check-ignore", "--quiet", "--", &file];
    let output = ops::git_cmd(repo_path).args(args).output()?;
    match output.status.code() {
        Some(0) => Ok(true),
        Some(1) => Ok(false),
        _ => Err(ops::failed(&args, &output)),
    }
}

#[cfg(test)]
mod tests;
