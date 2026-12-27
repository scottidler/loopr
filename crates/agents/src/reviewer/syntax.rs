//! The changed config files of a Bundle that do not parse, for the Reviewer. The parser and
//! its rules are those of the note that the Implementer gets with a `write`. Here both sides
//! are commits, so it also covers a file that a command wrote.

use std::path::Path;

use tokio::process::Command;
use tools::env::scrubbed;
use tools::syntax::{Before, MAX_BYTES, is_config, note};
use tracing::warn;

use domain::Bundle;

/// How many files the section shows.
const SHOWN: usize = 20;

/// The section of the prompt, empty when all is well. A git that fails leaves it out: the
/// review does not depend on it.
pub(super) async fn broken_configs(target: &Path, bundle: &Bundle) -> String {
    let Some(head) = bundle.head_commit.as_deref() else {
        return String::new();
    };
    let base = bundle.base_commit.clone().unwrap_or_else(|| format!("{head}^"));
    let mut broken = Vec::new();
    for path in bundle.paths.iter().filter(|path| is_config(Path::new(path))) {
        let Before::Text(after) = content(target, head, path).await else {
            continue;
        };
        let before = content(target, &base, path).await;
        if let Some(note) = note(Path::new(path), &before, &after) {
            broken.push(format!("{}: {note}", path.escape_debug()));
        }
    }
    if broken.is_empty() {
        return String::new();
    }
    let more = broken.len().saturating_sub(SHOWN);
    broken.truncate(SHOWN);
    let more = if more > 0 { format!("({more} more)\n") } else { String::new() };
    format!(
        "## Config files that do not parse\n\nThe harness parsed the config files of this Bundle. These are new or \
         did parse before it:\n{}{more}",
        context::dynamic_fence(&broken.join("\n"))
    )
}

/// The file at `path` in `commit`. A link and a submodule are no config.
async fn content(target: &Path, commit: &str, path: &str) -> Before {
    let listed = match git(target, &["ls-tree", "-z", "-l", "--full-tree", commit, "--", path]).await {
        Ok(listed) => String::from_utf8_lossy(&listed).into_owned(),
        Err(why) => {
            warn!(commit, path, %why, "reviewer: the syntax of a config file is not checked");
            return Before::Unknown;
        }
    };
    // "<mode> blob <object> <size>\t<path>"
    let fields: Vec<&str> = listed
        .split('\t')
        .next()
        .unwrap_or_default()
        .split_whitespace()
        .collect();
    match fields[..] {
        [] => Before::Nothing,
        ["100644" | "100755", "blob", object, size] if size.parse().is_ok_and(|size: usize| size <= MAX_BYTES) => {
            git(target, &["cat-file", "blob", object])
                .await
                .map_or(Before::Unknown, Before::Text)
        }
        _ => Before::Unknown,
    }
}

async fn git(target: &Path, args: &[&str]) -> Result<Vec<u8>, String> {
    let out = scrubbed(Command::new("git")).arg("-C").arg(target).args(args).output();
    let out = out.await.map_err(|e| e.to_string())?;
    match out.status.success() {
        true => Ok(out.stdout),
        false => Err(String::from_utf8_lossy(&out.stderr).trim().to_string()),
    }
}

#[cfg(test)]
mod tests;
