use std::path::PathBuf;
use std::time::Instant;

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use tracing::{debug, instrument};

use crate::builtin::listing::{capped, read_folder};
use crate::error::ToolError;
use crate::tool::ToolContext;

pub const DESCRIPTION: &str = "List the files and folders in one folder, folders with a trailing \
`/`. Ignored files are left out, and so are empty folders. At most 1000 entries.";

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Input {
    /// The folder to list, relative to the working directory. Default: `.`
    #[serde(default)]
    pub path: Option<PathBuf>,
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
    name = "tool.list",
    level = "debug",
    skip_all,
    fields(
        tool_name = "list",
        lane = "local",
        path = ?input.path,
        working_dir = %ctx.working_dir.display(),
    ),
    err,
)]
pub async fn execute(input: Input, ctx: &ToolContext) -> Result<Output, ToolError> {
    let started = Instant::now();
    let folder = read_folder(input.path.as_deref(), ctx).await?;
    let entries = folder
        .nodes(1)
        .into_iter()
        .map(|(names, is_folder)| format!("{}{}", names.join("/"), if is_folder { "/" } else { "" }))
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
