//! Filter `git status --porcelain -z` output by Work scope.
//!
//! Two functions:
//! - `parse_porcelain_status`: porcelain text into a flat list of file paths.
//!   Renames and copies emit BOTH paths so
//!   `partition_by_scope` can evaluate scope membership for each side.
//! - `partition_by_scope`: split a dirty-file list into (in_scope,
//!   out_of_scope) with `LOOPR_ARTIFACTS` always filtered to out_of_scope
//!   regardless of the caller's scope list.
//!
//! Ported from v4's `agents/executor/action/scope.rs` with two changes:
//! `LOOPR_ARTIFACTS` is `[".loopr/"]` (v5 puts every orchestrator
//! artifact under one directory); `parse_porcelain_status` emits both
//! sides of an `R`/`C` entry instead of only the destination.

const LOOPR_ARTIFACTS: &[&str] = &[".loopr/"];

/// The harness's own committed store. It is the one `.loopr/` tree that
/// `.git/info/exclude` does not hide, so it can show up as a dropped path.
pub(crate) const TASKSTORE_PREFIX: &str = ".loopr/taskstore/";

/// The dropped paths a Bundle records for the reviewer: all of them except the
/// harness's own store. Other `.loopr/` paths stay, because a run could use a
/// file that the agent put there.
pub(crate) fn recorded_dropped_paths(out_of_scope: &[String]) -> Vec<String> {
    out_of_scope.iter().filter(|p| !is_harness_store(p)).cloned().collect()
}

pub(crate) fn is_harness_store(path: &str) -> bool {
    path.starts_with(TASKSTORE_PREFIX)
}

/// Scope-match semantics (Phase 14). Return `true` when `path` is inside the
/// Work's declared `scope_files`.
///
/// Rules (fail-closed: an unmatched path is out of scope):
/// - A loopr artifact (under `.loopr/`) is ALWAYS out of scope, regardless of
///   `scope_files`.
/// - An empty `scope_files` is the artifact-only fallback: every non-artifact
///   path is in scope. Production Works always carry a non-empty scope (the
///   decomposer rejects an empty one), so this branch only covers legacy /
///   test-constructed Works.
/// - A `scope_files` entry ending in `/` is a directory prefix: `path` matches
///   when it lives under that directory.
/// - Any other entry is an exact repo-relative path: `path` matches on exact
///   equality.
///
/// Both sides have a leading `./` stripped and are compared case-sensitively
/// (Unix convention). The check is against the INTENDED path text, not
/// filesystem existence.
fn is_in_scope(path: &str, scope_files: &[String]) -> bool {
    let normalized = path.strip_prefix("./").unwrap_or(path);
    if LOOPR_ARTIFACTS.iter().any(|a| normalized.starts_with(a)) {
        return false;
    }
    if scope_files.is_empty() {
        return true;
    }
    scope_files.iter().any(|entry| {
        let tag = entry.strip_prefix("./").unwrap_or(entry);
        match tag.strip_suffix('/') {
            // Directory prefix: `path` must be strictly under `dir/`.
            Some(dir) if !dir.is_empty() => {
                let mut prefix = dir.to_string();
                prefix.push('/');
                normalized.starts_with(&prefix)
            }
            // A bare `/` (or empty after stripping) is not a usable directory
            // scope; fail closed rather than match everything.
            Some(_) => false,
            // Exact repo-relative path.
            None => normalized == tag,
        }
    })
}

/// Partition dirty files into in-scope and out-of-scope relative to
/// `scope_files`, using [`is_in_scope`]'s semantics (exact path or trailing-
/// slash directory prefix; `.loopr/` always out-of-scope).
///
/// Emitted paths are normalized: leading `./` is stripped.
pub fn partition_by_scope(dirty_files: &[String], scope_files: &[String]) -> (Vec<String>, Vec<String>) {
    let mut in_scope = Vec::new();
    let mut out_of_scope = Vec::new();
    for file in dirty_files {
        let normalized = file.strip_prefix("./").unwrap_or(file).to_string();
        if is_in_scope(&normalized, scope_files) {
            in_scope.push(normalized);
        } else {
            out_of_scope.push(normalized);
        }
    }
    (in_scope, out_of_scope)
}

/// Return the subset of `paths` that fall OUTSIDE the Work's declared scope,
/// using the same semantics as [`partition_by_scope`]. Used by
/// `propose_bundle` as a defense-in-depth gate: the branch-vs-base diff is
/// re-checked against `scope_files` so any path that reached a commit outside
/// the scoped dispatcher (e.g. a bash `git` action before the denylist, a
/// merge, a stash pop) rejects the propose instead of silently shipping.
///
/// Emitted paths are normalized: leading `./` is stripped.
pub fn out_of_scope_paths(paths: &[String], scope_files: &[String]) -> Vec<String> {
    paths
        .iter()
        .map(|p| p.strip_prefix("./").unwrap_or(p).to_string())
        .filter(|p| !is_in_scope(p, scope_files))
        .collect()
}

/// Parse `git status --porcelain -z` output into a flat list of file paths.
/// With `-z` git prints every path raw, so a path with a space or a non-ASCII
/// character compares equal to a scope entry and to a carried path.
///
/// Each entry is `XY path`, NUL-terminated. A rename or copy is followed by one
/// more field with the source path; both are emitted, old before new. v4 only
/// emitted the destination, which loses the source side under `git commit
/// --only -- <paths>`: the rename's deletion never lands.
pub fn parse_porcelain_status(output: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut fields = output.split_terminator('\0');
    while let Some(entry) = fields.next() {
        let (Some(status), Some(path)) = (entry.get(..2), entry.get(3..)) else {
            continue;
        };
        if status.contains(['R', 'C'])
            && let Some(source) = fields.next()
        {
            out.push(source.to_string());
        }
        out.push(path.to_string());
    }
    out
}

#[cfg(test)]
mod tests;
