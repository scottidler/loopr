//! `Worktree`: RAII handle to a per-attempt git worktree.
//!
//! Construction provisions the worktree + branch; explicit `.cleanup()`
//! removes the worktree but keeps the branch (the integrator still needs it
//! to merge). `Drop` is a **crash safety net**, not the routine cleanup
//! mechanism — the Reactor in `loopr` drives cleanup via explicit
//! `.cleanup()` inside `tokio::task::spawn_blocking` so a ~30ms `git worktree
//! remove --force` never runs on a tokio worker.
//!
//! The `consumed` flag prevents double-cleanup when a handle that's been
//! explicitly `.cleanup()`'d then hits Drop at scope exit.

use std::path::{Path, PathBuf};

use tracing::{error, info, instrument};

use domain::WorkId;

use crate::carry::{self, CarryOutcome};
use crate::error::WorktreeError;
use crate::ops::{self, CreateOutcome};

/// Upper bound on the internal seq-retry loop. In practice a Work tops out
/// well under 10 attempts; 1000 is defensive against a stuck loop consuming
/// the full machine-side retry budget.
const MAX_SEQ: u32 = 1000;

pub struct Worktree {
    path: PathBuf,
    branch: String,
    work_id: WorkId,
    seq: u32,
    repo_path: PathBuf,
    sha: String,
    carried: Vec<String>,
    consumed: bool,
}

impl Worktree {
    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn branch(&self) -> &str {
        &self.branch
    }

    pub fn work_id(&self) -> &WorkId {
        &self.work_id
    }

    pub fn seq(&self) -> u32 {
        self.seq
    }

    /// The commit SHA the worktree was branched from. Preserved for
    /// downstream diff operations (e.g., Implementer's
    /// `loc_changed = git diff --numstat <sha>..HEAD`).
    pub fn sha(&self) -> &str {
        &self.sha
    }

    /// The target repository path that this worktree was branched from.
    /// Used by callers that need to write target-local artifacts
    /// (e.g., transcript files at `<target>/.loopr/records/...`) while
    /// running inside the sibling worktree.
    pub fn repo_path(&self) -> &Path {
        &self.repo_path
    }

    /// Explicit cleanup. Removes the worktree (`git worktree remove --force`)
    /// and **keeps the branch** (integrator merges it after a Tick publishes).
    /// After this returns, the handle is marked consumed and `Drop` is a no-op.
    #[instrument(
        name = "worktree.cleanup",
        level = "info",
        skip_all,
        fields(work_id = %self.work_id, branch = %self.branch, worktree_path = %self.path.display(), seq = self.seq),
        err,
    )]
    pub fn cleanup(mut self) -> Result<(), WorktreeError> {
        ops::remove_worktree(&self.repo_path, &self.path)?;
        self.consumed = true;
        Ok(())
    }

    /// Relinquish this handle WITHOUT removing the worktree: marks it consumed
    /// so `Drop` is a no-op and the on-disk worktree + branch survive.
    ///
    /// Phase 10 of `docs/design/2026-07-11-verified-swarm.md`: the implementer
    /// worktree is kept warm past review so the Reviewer's executed checks run
    /// against incremental build caches instead of a cold recreate. Cleanup
    /// then happens at a Bundle terminal state (startup reconcile / Phase 19
    /// reaping), never at implementer exit.
    pub fn retain(mut self) {
        self.consumed = true;
    }

    /// Provision a fresh worktree + branch for `work_id`. The seq suffix is
    /// allocated internally by looping from 1 and retrying on git's
    /// "already exists" class of errors (locale-stable via `LC_ALL=C` in
    /// `ops::git_cmd`).
    ///
    /// Callers pass an already-resolved `sha` (not a ref) — the
    /// Reactor in `loopr` resolves it in repo context, NEVER inside a
    /// worktree, because `HEAD` inside a worktree resolves to the worktree's
    /// own branch tip rather than the intended base (D10; v4
    /// commit `120c29b`).
    ///
    /// `git worktree prune` runs ONCE at entry (D9). It is NOT called inside
    /// the retry loop: pruning mid-loop would create new race conditions.
    #[instrument(
        name = "worktree.create",
        level = "info",
        skip_all,
        fields(
            work_id = %work_id,
            repo_path = %repo_path.display(),
            worktree_root = %worktree_root.display(),
            base_sha = sha,
            seq = tracing::field::Empty,
            branch = tracing::field::Empty,
        ),
        err,
    )]
    pub fn create(repo_path: &Path, worktree_root: &Path, work_id: WorkId, sha: &str) -> Result<Self, WorktreeError> {
        std::fs::create_dir_all(worktree_root)?;

        // D9: clear crashed-session registrations left behind under
        // $GIT_DIR/worktrees/. Non-fatal; logs-only on failure.
        ops::prune(repo_path)?;

        let span = tracing::Span::current();
        for seq in 1..=MAX_SEQ {
            match ops::try_create_at_seq(repo_path, worktree_root, &work_id, seq, sha)? {
                CreateOutcome::Created { path, branch } => {
                    verify_branch(&path, &branch)?;
                    span.record("seq", seq);
                    span.record("branch", branch.as_str());
                    info!(
                        seq,
                        branch = %branch,
                        worktree_path = %path.display(),
                        base_sha = sha,
                        "worktree: allocated"
                    );
                    return Ok(Self {
                        path,
                        branch,
                        work_id,
                        seq,
                        repo_path: repo_path.to_path_buf(),
                        sha: sha.to_string(),
                        carried: Vec::new(),
                        consumed: false,
                    });
                }
                CreateOutcome::SeqTaken => continue,
            }
        }

        Err(WorktreeError::SeqAllocExhausted {
            attempts: MAX_SEQ,
            dir: worktree_root.to_path_buf(),
        })
    }

    /// Bring a rejected attempt's work (`rejected_base..rejected_head`) into
    /// this worktree as uncommitted changes on top of `sha()`. HEAD does not
    /// move. Call it right after `create`, before anything edits the tree:
    /// every outcome except `Carried` resets the tree to the base.
    ///
    /// `Err(WorktreeError::NotClean)` means the tree could not be put back on
    /// the base and must not be used. Any other `Err` means the work could not
    /// be restored and the tree is clean, so the attempt can start from the
    /// base.
    #[instrument(
        name = "worktree.carry",
        level = "info",
        skip_all,
        fields(
            work_id = %self.work_id,
            branch = %self.branch,
            seq = self.seq,
            base_sha = %self.sha,
            rejected_base = rejected_base,
            rejected_head = rejected_head,
            outcome = tracing::field::Empty,
            paths = tracing::field::Empty,
        ),
    )]
    pub fn carry(&mut self, rejected_base: &str, rejected_head: &str) -> Result<CarryOutcome, WorktreeError> {
        self.carried.clear();
        let outcome = carry::apply(&self.path, &self.sha, rejected_base, rejected_head).inspect_err(|e| {
            if matches!(e, WorktreeError::NotClean { .. }) {
                error!(error = %e, "worktree: not clean after carry");
            }
        })?;
        if let CarryOutcome::Carried { paths } = &outcome {
            self.carried.clone_from(paths);
        }

        let span = tracing::Span::current();
        span.record("outcome", outcome.name());
        span.record("paths", outcome.paths().len());
        info!(
            seq = self.seq,
            branch = %self.branch,
            outcome = outcome.name(),
            paths = outcome.paths().len(),
            "worktree: carry"
        );
        Ok(outcome)
    }

    /// Repo-relative paths that `carry` left as uncommitted changes. Empty
    /// when nothing was carried.
    pub fn carried_paths(&self) -> &[String] {
        &self.carried
    }

    /// Test-only constructor. Lets tests fabricate a handle with arbitrary
    /// `consumed` state without running the real git invocation.
    #[cfg(test)]
    pub(crate) fn from_parts(
        path: PathBuf,
        branch: String,
        work_id: WorkId,
        seq: u32,
        repo_path: PathBuf,
        consumed: bool,
    ) -> Self {
        Self {
            path,
            branch,
            work_id,
            seq,
            repo_path,
            sha: String::new(),
            carried: Vec::new(),
            consumed,
        }
    }
}

/// Post-create defensive check: inside the freshly-created worktree, the
/// current branch must match what we asked for. Ported from v4
/// manager.rs:122-132 — a failed branch creation could still produce a
/// worktree on the wrong branch if git's internal state is corrupted.
fn verify_branch(path: &Path, expected: &str) -> Result<(), WorktreeError> {
    let actual = ops::show_current_branch(path)?;
    if actual != expected {
        return Err(WorktreeError::GitCommand(format!(
            "worktree branch mismatch: expected {expected:?}, found {actual:?} at {}",
            path.display()
        )));
    }
    Ok(())
}

impl Drop for Worktree {
    fn drop(&mut self) {
        if self.consumed {
            return;
        }
        // Best-effort synchronous cleanup. Logs on failure; does not panic.
        // Reactor is expected to use explicit `.cleanup()` inside
        // `spawn_blocking` for routine sweeps; this path is the crash /
        // panic-unwind safety net.
        if let Err(e) = ops::remove_worktree(&self.repo_path, &self.path) {
            tracing::warn!(
                path = %self.path.display(),
                error = %e,
                "Worktree Drop cleanup failed (non-fatal; reconcile will sweep on next startup)"
            );
        }
    }
}

#[cfg(test)]
mod tests;
