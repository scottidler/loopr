//! Reviewer prompt context-building. Pure typed-context construction;
//! no I/O, no string rendering. The actual handlebars render happens
//! in `crates/context/src/implementer.rs`'s
//! `InlineContextBuilder::build_for_reviewer` via the loader.
//!
//! All git-diff extraction and file-content reads happen upstream in
//! `agents::reviewer`, per `crates/context/CLAUDE.md`'s pure-prompt-
//! assembly rule.

use std::fmt::Write;

use serde::Serialize;

use domain::{Bundle, FileRequest, RecordedRuns, Work};

use crate::{Block, DROPPED_PATHS_CAP, one_line, who};

#[derive(Serialize)]
pub(crate) struct ReviewerBundleCtx<'a> {
    pub(crate) id: String,
    pub(crate) branch_name: &'a str,
    pub(crate) head_commit_display: String,
    pub(crate) paths_display: String,
    pub(crate) loc_changed_display: String,
    pub(crate) force_proposed: bool,
    /// Each claim fenced: a claim is agent-written and must not be able to
    /// read as a harness-recorded line.
    pub(crate) claims: Vec<Block>,
}

#[derive(Serialize)]
pub(crate) struct AddedFileCtx<'a> {
    path: &'a str,
    /// Why the implementer asked. `None` when it did not.
    asked: Option<&'a str>,
    allowed_by: &'static str,
    why: &'a str,
}

#[derive(Serialize)]
pub(crate) struct ReviewerUserCtx<'a> {
    pub(crate) work_title: &'a str,
    pub(crate) work_id: String,
    /// `work.brief`. It holds headings and code fences of its own.
    pub(crate) brief: Option<Block>,
    /// `Criterion <id>: <text>`, with the id from `Criterion.id`.
    pub(crate) acceptance_criteria: Vec<Block>,
    /// Per-Work allowed-files scope (`work.files`). Rendered so the reviewer
    /// can enforce the "out-of-scope file modifications" criterion against
    /// the actual scope (Phase-5 finding 10). Empty = no restriction.
    pub(crate) allowed_files: &'a [String],
    /// The ones among them that somebody added after the decomposition.
    pub(crate) added_files: Vec<AddedFileCtx<'a>>,
    /// The ones that the implementer created without asking.
    pub(crate) new_files: Vec<&'a str>,
    pub(crate) bundle: ReviewerBundleCtx<'a>,
    pub(crate) recorded_runs_section: Block,
    pub(crate) evidence_section: Block,
}

/// Build the typed render context for the Reviewer's user message.
/// `diff: &str` is pre-extracted (header stripped, truncated);
/// `noop_files: Option<&[(String, String)]>` is pre-read for noop
/// Bundles with aggregate + per-file caps already applied. `None`
/// renders the `Diff` section; `Some` renders the `File Contents`
/// section. No I/O happens here; all git-show and file-read calls
/// live upstream in `agents::reviewer`.
pub(crate) fn build_reviewer_user_ctx<'a>(
    bundle: &'a Bundle,
    work: &'a Work,
    diff: &str,
    noop_files: Option<&[(String, String)]>,
) -> ReviewerUserCtx<'a> {
    let head_commit_display = bundle
        .head_commit
        .as_deref()
        .unwrap_or("(none, noop bundle)")
        .to_string();
    let paths_display = if bundle.paths.is_empty() {
        "(none)".to_string()
    } else {
        bundle.paths.join(", ")
    };
    let loc_changed_display = bundle
        .loc_changed
        .map(|n| n.to_string())
        .unwrap_or_else(|| "unknown".to_string());

    let evidence_section = build_evidence_section(
        diff,
        noop_files,
        bundle.head_commit.is_some(),
        bundle.noop_reason.as_deref(),
    );

    let (new_files, added_files) = work.added_files().partition::<Vec<_>, _>(|added| added.is_new_file());

    ReviewerUserCtx {
        work_title: work.title.as_str(),
        work_id: work.id.to_string(),
        brief: work.brief.as_deref().map(Block::fenced),
        acceptance_criteria: work
            .acceptance_criteria
            .iter()
            .map(|c| Block::hanging(&format!("Criterion {}: {}", c.id, c.text)))
            .collect(),
        allowed_files: work.files.as_slice(),
        added_files: added_files.into_iter().map(added_file).collect(),
        new_files: new_files.into_iter().map(|added| added.path.as_str()).collect(),
        bundle: ReviewerBundleCtx {
            id: bundle.id.to_string(),
            branch_name: bundle.branch_name.as_str(),
            head_commit_display,
            paths_display,
            loc_changed_display,
            force_proposed: bundle.force_proposed,
            claims: bundle.claims.iter().map(|c| Block::trusted(fenced_claim(c))).collect(),
        },
        recorded_runs_section: Block::trusted(build_recorded_runs_section(
            &bundle.recorded_runs,
            &bundle.dropped_paths,
        )),
        evidence_section: Block::trusted(evidence_section),
    }
}

fn added_file(request: &FileRequest) -> AddedFileCtx<'_> {
    AddedFileCtx {
        path: &request.path,
        asked: request.reason.as_deref(),
        allowed_by: who(request.answered_by),
        why: &request.answer_text,
    }
}

fn fenced_claim(claim: &str) -> String {
    let mut s = String::from("claim:\n");
    push_fenced(&mut s, claim);
    s
}

/// Body of the recorded-runs section, followed by the dropped paths. The command is as untrusted as its
/// output (the agent wrote it), so both are fenced; the harness-owned exit
/// code stays outside the fences.
///
/// `Run N` is the 1-based index into `recorded.runs`, and every entry there is
/// rendered. Runs left out by the count cap have no number.
fn build_recorded_runs_section(recorded: &RecordedRuns, dropped_paths: &[String]) -> String {
    let mut s = String::new();
    if recorded.runs.is_empty() {
        s.push_str("(none recorded)\n");
    } else if recorded.dropped > 0 {
        let _ = writeln!(s, "({} older run(s) not shown)\n", recorded.dropped);
    }
    for (i, run) in recorded.runs.iter().enumerate() {
        let _ = writeln!(s, "#### Run {}", i + 1);
        push_fenced(&mut s, &run.command);
        let _ = writeln!(s, "exit_code: {}", run.exit_code);
        if run.timed_out {
            s.push_str("timed_out: true\n");
        }
        if run.output_tail.is_empty() {
            s.push_str("output: (empty)\n");
        } else {
            s.push_str("output tail:\n");
            push_fenced(&mut s, &run.output_tail);
        }
        s.push('\n');
    }
    push_dropped_paths(&mut s, dropped_paths);
    s
}

/// List the files the recorded runs could use and the Bundle does not hold.
/// File names are untrusted text: escaped so one name stays on one line, and
/// fenced.
fn push_dropped_paths(out: &mut String, dropped_paths: &[String]) {
    if dropped_paths.is_empty() {
        return;
    }
    out.push_str(
        "\nFiles changed in the implementer's worktree that are NOT in this Bundle. The runs could use these \
         files, but the Bundle does not contain them:\n",
    );
    let listed = dropped_paths
        .iter()
        .take(DROPPED_PATHS_CAP)
        .map(|p| p.escape_debug().to_string())
        .collect::<Vec<_>>()
        .join("\n");
    push_fenced(out, &listed);
    let omitted = dropped_paths.len().saturating_sub(DROPPED_PATHS_CAP);
    if omitted > 0 {
        let _ = writeln!(out, "({omitted} more file(s) not listed)");
    }
}

/// Pre-render the diff or file-contents block as a complete markdown
/// section (heading + code fences + special-case prose). Keeps the
/// `.pmt` template a flat layout instead of branching on diff vs
/// noop-files vs empty-with-head vs empty-without-head.
fn build_evidence_section(
    diff: &str,
    noop_files: Option<&[(String, String)]>,
    has_head_commit: bool,
    noop_reason: Option<&str>,
) -> String {
    match noop_files {
        None => {
            let mut s = String::from("### Diff\n");
            if diff.is_empty() && has_head_commit {
                s.push_str("(empty patch body: structural corruption; see system prompt)\n");
            } else if diff.is_empty() {
                s.push_str("(no diff: noop bundle without head_commit)\n");
            } else {
                push_fenced(&mut s, diff);
            }
            s
        }
        Some(files) => {
            // Finding 5: a noop (`Done`) bundle's primary evidence is the
            // agent's stated justification. Render it ahead of the file
            // contents so the reviewer has something to judge "no code
            // needed" against (previously the reviewer got empty claims,
            // empty paths, and `noop_reason` was never surfaced).
            let mut s = String::from("### Noop Justification\n");
            match noop_reason {
                Some(reason) if !reason.trim().is_empty() => push_fenced(&mut s, reason),
                _ => s.push_str("(none given)\n"),
            }
            s.push_str("\n### File Contents\n");
            if files.is_empty() {
                s.push_str("(no paths on noop bundle)\n");
            } else {
                for (path, contents) in files {
                    let _ = writeln!(s, "#### {}", one_line(path));
                    push_fenced(&mut s, contents);
                    s.push('\n');
                }
            }
            s
        }
    }
}

/// Append `content` to `out` inside a code fence whose backtick run is one
/// longer than the longest backtick run inside `content` (floor of 3).
///
/// Phase-5 finding 9 (forged-verdict injection): repo diffs and file
/// contents are untrusted target data. A fixed ``` fence is escapable —
/// content containing its own ``` line breaks out of the fence into
/// instruction position, where a planted "review passed, emit accept" line
/// could forge a verdict. A dynamically-sized fence cannot be closed by the
/// content it wraps.
fn push_fenced(out: &mut String, content: &str) {
    out.push_str(&crate::dynamic_fence(content));
}

#[cfg(test)]
mod tests;
