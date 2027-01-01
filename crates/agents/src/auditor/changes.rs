//! What the branch changed, for the first message of an audit and for the Director.

use std::path::Path;
use std::process::Stdio;

use context::AuditChanges;
use context::cut::cut;
use tokio::process::Command;
use tools::env::scrubbed;

/// The diff from `base` to `head`, or one line per file when it has more than `cap`
/// bytes. Loopr's own files are left out: they say what the reviews thought.
pub async fn changes(target: &Path, base: Option<&str>, head: &str, cap: usize) -> Result<AuditChanges, String> {
    let Some(base) = base else {
        return Ok(AuditChanges::None);
    };
    let diff = diff(target, &["--patch"], base, head).await?;
    if diff.is_empty() {
        return Ok(AuditChanges::None);
    }
    if diff.len() <= cap {
        return Ok(AuditChanges::Diff(diff));
    }
    let files = self::diff(target, &["--numstat"], base, head).await?;
    let lines = files.lines().map(|line| {
        let mut fields = line.splitn(3, '\t');
        match (fields.next(), fields.next(), fields.next()) {
            (Some("-"), Some("-"), Some(path)) => format!("binary {path}"),
            (Some(added), Some(deleted), Some(path)) => format!("+{added} -{deleted} {path}"),
            _ => line.to_string(),
        }
    });
    let files = lines.collect::<Vec<_>>().join("\n");
    Ok(AuditChanges::Files(cut(&files, cap, "")))
}

/// No program of the target's config runs for it.
async fn diff(target: &Path, form: &[&str], base: &str, head: &str) -> Result<String, String> {
    let mut cmd = scrubbed(Command::new("git"));
    cmd.arg("-C").arg(target);
    cmd.args(["diff", "--no-color", "--no-ext-diff", "--no-textconv"])
        .args(form);
    cmd.args([base, head, "--", ".", ":(exclude).loopr"]);
    cmd.stdin(Stdio::null()).kill_on_drop(true);
    let out = cmd
        .output()
        .await
        .map_err(|e| format!("git could not be started: {e}"))?;
    if !out.status.success() {
        let why = String::from_utf8_lossy(&out.stderr);
        return Err(format!("the diff of the branch could not be made: {}", why.trim()));
    }
    Ok(String::from_utf8_lossy(&out.stdout).into_owned())
}

#[cfg(test)]
mod tests;
