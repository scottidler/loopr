use std::path::PathBuf;
use std::time::Instant;

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use tracing::{debug, instrument};

use crate::builtin::listing::{capped, read_folder};
use crate::error::ToolError;
use crate::tool::ToolContext;

pub const DESCRIPTION: &str = "Show the files and folders under a folder as a tree: folders with a \
trailing `/`, their content indented below them. Ignored files are left out, and so are empty \
folders. At most 1000 entries.";

/// Levels shown when `depth` is absent.
pub const DEFAULT_DEPTH: u64 = 3;

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Input {
    /// The folder at the top, relative to the working directory. Default: `.`
    #[serde(default)]
    pub path: Option<PathBuf>,
    /// How many levels to show, 1 or more. Default: 3
    #[serde(default)]
    pub depth: Option<u64>,
}

#[derive(Debug, Serialize)]
pub struct Output {
    pub entries: Vec<String>,
    /// Entries that are not shown.
    pub omitted: usize,
    pub truncated: bool,
    /// Why something can be missing, in git's words. Not an error, because the
    /// rest of the list is good.
    pub note: Option<String>,
}

#[instrument(
    name = "tool.tree",
    level = "debug",
    skip_all,
    fields(
        tool_name = "tree",
        lane = "local",
        path = ?input.path,
        depth = input.depth.unwrap_or(DEFAULT_DEPTH),
        working_dir = %ctx.working_dir.display(),
    ),
    err,
)]
pub async fn execute(input: Input, ctx: &ToolContext) -> Result<Output, ToolError> {
    let started = Instant::now();
    let depth = input.depth.unwrap_or(DEFAULT_DEPTH);
    if depth == 0 {
        return Err(ToolError::InvalidInput("depth must be 1 or more".into()));
    }
    let folder = read_folder(input.path.as_deref(), ctx).await?;
    let entries = folder
        .nodes(usize::try_from(depth).unwrap_or(usize::MAX))
        .into_iter()
        .map(|(names, is_folder)| {
            let indent = "  ".repeat(names.len() - 1);
            let name = names.last().copied().unwrap_or_default();
            format!("{indent}{name}{}", if is_folder { "/" } else { "" })
        })
        .collect();
    let (entries, omitted) = capped(entries);
    debug!(
        elapsed_ms = started.elapsed().as_millis() as u64,
        entry_count = entries.len(),
        omitted,
        "tool: ok"
    );
    Ok(Output {
        entries,
        omitted,
        truncated: omitted > 0,
        note: folder.note,
    })
}

#[cfg(test)]
mod tests;
