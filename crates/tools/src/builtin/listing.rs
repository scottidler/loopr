//! What `list`, `tree` and `find` share: the files of a folder as git sees
//! them, so ignored files and `.git` never show up.

use std::collections::BTreeMap;
use std::io::ErrorKind;
use std::path::{Component, Path, PathBuf};

use tracing::{debug, warn};
use uuid::Uuid;

use crate::builtin::path::{PathError, resolve};
use crate::env::scrubbed;
use crate::error::ToolError;
use crate::lane::Lane;
use crate::spawn::{CUT_MARKER, PersistConfig, SpawnResult};
use crate::tool::ToolContext;

/// The most entries of one result.
pub const MAX_ENTRIES: usize = 1000;

/// How much of git's words a note repeats, in characters.
const NOTE_CHARS: usize = 500;

#[derive(Debug)]
pub(crate) struct Folder {
    /// Relative to the working directory, empty for the working directory
    /// itself. A folder outside of it (no sandbox) keeps its absolute path.
    pub(crate) path: PathBuf,
    /// The paths below the folder that are on disk, relative to it. `true`
    /// marks a submodule or a nested repository, which git lists as one entry.
    entries: BTreeMap<String, bool>,
    /// What git said although it did not fail, such as the name of a folder
    /// that it could not open. Files can then be missing.
    pub(crate) note: Option<String>,
}

impl Folder {
    /// The files and folders down to `depth` levels, each as its names from
    /// the folder on. `true` marks a folder. The order is that of a tree: a
    /// folder comes right before what is in it.
    pub(crate) fn nodes(&self, depth: usize) -> BTreeMap<Vec<&str>, bool> {
        let mut nodes = BTreeMap::new();
        for (entry, is_folder) in &self.entries {
            let names: Vec<&str> = entry.split('/').collect();
            for level in 1..=names.len().min(depth) {
                let folder = level < names.len() || *is_folder;
                *nodes.entry(names[..level].to_vec()).or_insert(false) |= folder;
            }
        }
        nodes
    }
}

/// The first `MAX_ENTRIES` of `entries`, and how many are left out.
pub(crate) fn capped(mut entries: Vec<String>) -> (Vec<String>, usize) {
    let omitted = entries.len().saturating_sub(MAX_ENTRIES);
    entries.truncate(MAX_ENTRIES);
    (entries, omitted)
}

/// Read `path` (default: the working directory) with git in the Local lane.
pub(crate) async fn read_folder(path: Option<&Path>, ctx: &ToolContext) -> Result<Folder, ToolError> {
    let asked = path.unwrap_or(Path::new("."));
    let folder = resolve(asked, ctx).map_err(|e| match e {
        PathError::Escape(s) => ToolError::SandboxViolation(s),
        PathError::Denied(s) => ToolError::PathDenied(s),
    })?;
    if !folder.is_dir() {
        return Err(ToolError::InvalidInput(format!("not a folder: {}", asked.display())));
    }
    let root = ctx
        .working_dir
        .canonicalize()
        .unwrap_or_else(|_| ctx.working_dir.clone());
    let relative = folder.strip_prefix(&root).map(Path::to_path_buf);

    let listing = git_ls_files(&folder, ctx).await?;
    let mut entries = BTreeMap::new();
    for listed in listing.files.split_terminator('\0') {
        let name = listed.trim_end_matches('/');
        let in_tree = match &relative {
            Ok(relative) => relative.join(name),
            Err(_) => PathBuf::from(name),
        };
        if in_tree.components().any(|c| c == Component::Normal(".loopr".as_ref())) {
            continue;
        }
        match std::fs::symlink_metadata(folder.join(name)) {
            Ok(meta) => entries.insert(name.to_string(), meta.is_dir()),
            // A name that is not UTF-8 does not survive the trip as text, so
            // it cannot be looked up. It is listed, not dropped as gone.
            Err(_) if name.contains(char::REPLACEMENT_CHARACTER) => entries.insert(name.to_string(), false),
            // It is there, and only its kind is unknown.
            Err(e) if !matches!(e.kind(), ErrorKind::NotFound | ErrorKind::NotADirectory) => {
                entries.insert(name.to_string(), false)
            }
            Err(_) => continue,
        };
    }
    debug!(folder = %folder.display(), entry_count = entries.len(), "listing: folder read");
    Ok(Folder {
        path: relative.unwrap_or(folder),
        entries,
        note: listing.note,
    })
}

struct Listing {
    /// NUL-separated.
    files: String,
    note: Option<String>,
}

/// `git ls-files` in `folder`: its whole output, and what it said on stderr.
async fn git_ls_files(folder: &Path, ctx: &ToolContext) -> Result<Listing, ToolError> {
    // `-C` and not `current_dir`: the lane's sandbox takes the current
    // directory as the one it may write to, and puts a mount point in it.
    let mut cmd = scrubbed(tokio::process::Command::new("git"));
    cmd.arg("-C")
        .arg(folder)
        .args(["ls-files", "-co", "--exclude-standard", "-z"]);
    cmd.current_dir(&ctx.working_dir);
    cmd.stdout(std::process::Stdio::piped());
    cmd.stderr(std::process::Stdio::piped());

    let persist = PersistConfig {
        base: ctx.persist_base.as_deref(),
        invocation_id: Some(ctx.invocation_id.unwrap_or_else(Uuid::now_v7)),
    };
    let result = ctx
        .router
        .spawn(cmd, Lane::Local, &ctx.working_dir, None, persist)
        .await?;
    if result.timed_out || result.exit_code != 0 {
        return Err(ToolError::ExecutionFailed(format!(
            "git ls-files failed (exit code {}): {}",
            result.exit_code,
            result.stderr.trim()
        )));
    }
    let note = note_of(&result.stderr);
    if let Some(note) = &note {
        warn!(folder = %folder.display(), note = %note, "listing: git left something out or warned");
    }
    let files = if result.truncated { saved_output(result).await? } else { result.stdout };
    Ok(Listing { files, note })
}

fn note_of(stderr: &str) -> Option<String> {
    let said = stderr.trim();
    if said.is_empty() {
        return None;
    }
    let mut note: String = said.chars().take(NOTE_CHARS).collect();
    if note.len() < said.len() {
        note.push_str("...");
    }
    Some(format!("this can be incomplete, git said: {note}"))
}

/// The whole stdout of a run whose output the lane cut. The saved file holds
/// stderr too, in the order of arrival, so the lines of stderr come out again.
async fn saved_output(result: SpawnResult) -> Result<String, ToolError> {
    let lost = |why: &str| ToolError::ExecutionFailed(format!("the list of files is incomplete: {why}"));
    let Some(file) = result.persisted_output_path else {
        return Err(lost("the lane could not save it"));
    };
    if result.stderr.contains(CUT_MARKER) {
        return Err(lost("git wrote too much to stderr"));
    }
    let mut output = tokio::fs::read_to_string(&file).await?;
    for line in result.stderr.split_inclusive('\n') {
        output = output.replacen(line, "", 1);
    }
    Ok(output)
}

#[cfg(test)]
pub(crate) mod fixture;

#[cfg(test)]
mod tests;
