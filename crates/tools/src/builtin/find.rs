use std::path::PathBuf;
use std::time::Instant;

use ::glob::Pattern;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use tracing::{debug, instrument};

use crate::builtin::listing::{capped, read_folder};
use crate::error::ToolError;
use crate::tool::ToolContext;

pub const DESCRIPTION: &str = "Find files or folders by name, at any depth. The pattern is matched \
against the name alone (`*.rs`, `Cargo.toml`); `*`, `?` and `[abc]` work. Folders end with `/`. \
Ignored files are left out, and so are empty folders. At most 1000 paths.";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, JsonSchema)]
#[schemars(inline)]
pub enum Kind {
    #[serde(rename = "f", alias = "F")]
    File,
    #[serde(rename = "d", alias = "D")]
    Folder,
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Input {
    /// What the name has to match.
    pub pattern: String,
    /// The folder to search, relative to the working directory. Default: `.`
    #[serde(default)]
    pub path: Option<PathBuf>,
    /// `f` for files only, `d` for folders only. Default: both
    #[serde(default, rename = "type")]
    pub kind: Option<Kind>,
}

#[derive(Debug, Serialize)]
pub struct Output {
    /// Relative to the working directory.
    pub paths: Vec<String>,
    /// Matches that are not shown.
    pub omitted: usize,
    pub truncated: bool,
    /// Why something can be missing, in git's words. Not an error, because the
    /// rest of the list is good.
    pub note: Option<String>,
}

#[instrument(
    name = "tool.find",
    level = "debug",
    skip_all,
    fields(
        tool_name = "find",
        lane = "local",
        pattern = %input.pattern,
        path = ?input.path,
        kind = ?input.kind,
        working_dir = %ctx.working_dir.display(),
    ),
    err,
)]
pub async fn execute(input: Input, ctx: &ToolContext) -> Result<Output, ToolError> {
    let started = Instant::now();
    if input.pattern.contains('/') {
        return Err(ToolError::InvalidInput(
            "the pattern is matched against names, which hold no `/`; give the folder as `path`, or use `glob`".into(),
        ));
    }
    let pattern =
        Pattern::new(&input.pattern).map_err(|e| ToolError::InvalidInput(format!("invalid name pattern: {e}")))?;
    let folder = read_folder(input.path.as_deref(), ctx).await?;
    let paths = folder
        .nodes(usize::MAX)
        .into_iter()
        .filter(|(names, is_folder)| {
            let wanted = input.kind.is_none_or(|kind| (kind == Kind::Folder) == *is_folder);
            wanted && names.last().is_some_and(|name| pattern.matches(name))
        })
        .map(|(names, is_folder)| {
            let path = folder.path.join(names.join("/"));
            format!("{}{}", path.display(), if is_folder { "/" } else { "" })
        })
        .collect();
    let (paths, omitted) = capped(paths);
    debug!(
        elapsed_ms = started.elapsed().as_millis() as u64,
        match_count = paths.len(),
        omitted,
        "tool: ok"
    );
    Ok(Output {
        paths,
        omitted,
        truncated: omitted > 0,
        note: folder.note,
    })
}

#[cfg(test)]
mod tests;
