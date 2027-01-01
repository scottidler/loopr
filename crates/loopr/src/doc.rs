//! `loopr plan create --doc <path>`: the doc is read and checked here, before a daemon
//! starts, and the user sees what will be built. The daemon reads the same text again:
//! it answers to every client.

use std::fmt::Write;
use std::path::{Path, PathBuf};
use std::process::Command;

use context::one_line;
use decomposer::{Refusal, read_doc};
use domain::{Plan, SourceDoc};
use tools::env::scrubbed;

use crate::error::LooprError;
use crate::size::why_too_big;

/// A planning doc that loopr can build.
#[derive(Debug)]
pub struct Doc {
    pub params: ipc::PlanCreateDocParams,
    pub source: SourceDoc,
}

/// Read the doc at `path` for a Plan in `target`. `repo` is the name that the user gave
/// to the target.
pub fn read(path: &Path, target: &Path, repo: Option<&str>) -> Result<Doc, LooprError> {
    let refuse = |reason: String| LooprError::Doc {
        path: path.to_path_buf(),
        reason,
    };
    let text = text_of(path)?;
    let name = match repo {
        Some(name) => RepoName {
            name: name.to_string(),
            origin: "comes from `--repo`",
        },
        None => name_of(target),
    };
    let doc = read_doc(&text, &name.name).map_err(|refused| {
        let mut reason = refused.to_string();
        if refused.0.iter().any(|r| matches!(r, Refusal::OtherRepo { .. })) {
            let _ = write!(
                reason,
                "\nThe name of this repo, {:?}, {}. `--repo <name>` sets another one.",
                name.name, name.origin
            );
        }
        refuse(reason)
    })?;
    let mut plan = Plan::new(text.clone());
    plan.doc = Some(doc.source(&name.name));
    if let Some(why) = why_too_big(&plan) {
        return Err(refuse(format!("the doc is too big: {why}")));
    }
    Ok(Doc {
        source: doc.source(&name.name),
        params: ipc::PlanCreateDocParams {
            doc: text,
            repo: name.name,
        },
    })
}

/// The text of the file at `path`, when it is short enough to be sent.
pub fn text_of(path: &Path) -> Result<String, LooprError> {
    let refuse = |reason: String| LooprError::Doc {
        path: path.to_path_buf(),
        reason,
    };
    let text = std::fs::read_to_string(path).map_err(|e| refuse(format!("the doc cannot be read: {e}")))?;
    match ipc::too_long(&text) {
        Some(why) => Err(refuse(why)),
        None => Ok(text),
    }
}

/// What a person has to know before the Plan starts.
pub fn overview(source: &SourceDoc) -> String {
    let mut out = String::new();
    if !source.steps_before.is_empty() {
        out.push_str("These steps are for you, and come before the first phase. loopr does not wait for them:\n");
        push_list(&mut out, &source.steps_before);
    }
    let count = source.phases.len();
    let _ = writeln!(
        out,
        "{} of {:?} will be built, one after the other:",
        if count == 1 { "1 phase".to_string() } else { format!("{count} phases") },
        one_line(&source.title)
    );
    for phase in &source.phases {
        let _ = write!(out, "- {}", one_line(&phase.heading));
        if let Some(model) = &phase.model {
            let _ = write!(out, " (Model: {}, only shown)", one_line(model));
        }
        out.push('\n');
    }
    if !source.steps_after.is_empty() {
        out.push_str("These steps are for you, after the last phase:\n");
        push_list(&mut out, &source.steps_after);
    }
    out
}

fn push_list(out: &mut String, entries: &[String]) {
    for entry in entries {
        let _ = writeln!(out, "- {}", one_line(entry));
    }
}

/// Where a path of the command line begins: `-C` counts first, as for git.
pub fn resolve(path: &Path, chdir: Option<&Path>, cwd: &Path) -> PathBuf {
    cwd.join(chdir.unwrap_or(Path::new(""))).join(path)
}

struct RepoName {
    name: String,
    /// The end of the sentence "The name of this repo ...".
    origin: &'static str,
}

fn name_of(target: &Path) -> RepoName {
    if let Some(name) = remote_of(target).as_deref().and_then(name_in_url) {
        return RepoName {
            name,
            origin: "comes from its remote `origin`",
        };
    }
    let folder = target.file_name().map(|name| name.to_string_lossy().into_owned());
    RepoName {
        name: folder.unwrap_or_default(),
        origin: "is the name of its folder, because it has no remote `origin` with a name",
    }
}

fn remote_of(target: &Path) -> Option<String> {
    let mut git = scrubbed(Command::new("git"));
    let output = git.arg("-C").arg(target).args(["remote", "get-url", "origin"]).output();
    let output = output.ok().filter(|output| output.status.success())?;
    Some(String::from_utf8_lossy(&output.stdout).trim().to_string())
}

/// "acme/shop" from an address. A path on this machine gives only "shop", because the
/// folder above it is no organization.
fn name_in_url(url: &str) -> Option<String> {
    let (path, is_local) = if let Some((scheme, rest)) = url.split_once("://") {
        (rest.split_once('/')?.1, scheme == "file")
    } else {
        match url.split_once(':') {
            Some((host, path)) if !host.contains('/') => (path, false),
            _ => (url, true),
        }
    };
    let path = path.trim_end_matches('/').trim_end_matches(".git");
    let parts: Vec<&str> = path.split('/').filter(|part| !part.is_empty()).collect();
    let wanted = if is_local { 1 } else { 2 };
    let name = parts[parts.len().saturating_sub(wanted)..].join("/");
    (!name.is_empty()).then_some(name)
}

#[cfg(test)]
mod tests;
