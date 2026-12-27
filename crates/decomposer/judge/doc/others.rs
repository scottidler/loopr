//! Other docs than the three with a list. Nobody has written down what is expected of
//! them, so there is no verdict: only whether the product accepts a reply, and what is
//! left open then. The rules were learned from the three docs, and this shows whether
//! they hold elsewhere.
//!
//! `LOOPR_PLAN_DOC_OTHERS` has one line per doc, or a `;` between two. A line is the path
//! of the doc, the files of the target and the name of its repo:
//!
//! ```text
//! ~/shop/docs/plan/cart.md ~/shop@3aaf57c acme/shop
//! /tmp/till.md /tmp/files-of-the-shop.txt acme/shop
//! ```
//!
//! The files are those of a commit, or a list with one path per line. No path can have a
//! space in it.

use std::hash::{DefaultHasher, Hash, Hasher};
use std::path::{Path, PathBuf};
use std::process::Command;

use decomposer::read_doc;
use tools::env::scrubbed;

use super::known::Case;
use super::open_points;
use super::report::dollars;
use super::tries::{Ended, Try};

/// The docs of `named`. Each one that cannot be tried is refused before a call.
pub fn cases(named: &str) -> Result<Vec<Case>, String> {
    let lines = named.split(['\n', ';']).map(str::trim).filter(|line| !line.is_empty());
    lines.map(case_of).collect()
}

fn case_of(line: &str) -> Result<Case, String> {
    let [path, files, repo] = line.split_whitespace().collect::<Vec<_>>()[..] else {
        return Err(format!("{line:?} is not a doc, the files of the target and a repo"));
    };
    let doc = read(&in_home(path))?;
    read_doc(&doc, repo).map_err(|refused| format!("{path}: {refused}"))?;
    let files = match files.rsplit_once('@') {
        Some((folder, commit)) => files_of(&in_home(folder), commit)?,
        None => read(&in_home(files))?,
    };
    let mut hasher = DefaultHasher::new();
    (&doc, &files, repo).hash(&mut hasher);
    let stem = Path::new(path).file_stem().unwrap_or_default().to_string_lossy();
    // A doc that has changed is another one, and its old try stays what it was.
    let name = format!("{stem}-{:08x}", hasher.finish() as u32);
    Ok(Case::without_a_list(name, repo.to_string(), doc, files))
}

fn in_home(path: &str) -> PathBuf {
    match (path.strip_prefix("~/"), std::env::home_dir()) {
        (Some(rest), Some(home)) => home.join(rest),
        _ => PathBuf::from(path),
    }
}

fn read(file: &Path) -> Result<String, String> {
    std::fs::read_to_string(file).map_err(|e| format!("{}: {e}", file.display()))
}

fn files_of(folder: &Path, commit: &str) -> Result<String, String> {
    let out = scrubbed(Command::new("git"))
        .arg("-C")
        .arg(folder)
        .args(["ls-tree", "-r", "--name-only", "-z", commit])
        .output()
        .map_err(|e| format!("git ls-tree: {e}"))?;
    if !out.status.success() {
        let why = String::from_utf8_lossy(&out.stderr);
        return Err(format!("{}@{commit}: {}", folder.display(), why.trim()));
    }
    let names = String::from_utf8_lossy(&out.stdout);
    Ok(names.split_terminator('\0').collect::<Vec<_>>().join("\n"))
}

/// Whether it was accepted, after how many calls and for how much, and what is open.
pub fn report(case: &Case, tried: &Try) -> String {
    let (end, points) = match &tried.ended {
        Ended::Made(made) => ("accepted", open_points(case.doc, made).lists()),
        Ended::Rejected(why) => ("refused", vec![("why", vec![why.clone()])]),
        Ended::Cut(why) | Ended::NoReply(why) => ("no result", vec![("why", vec![why.clone()])]),
    };
    let cost = dollars(tried.calls.iter().map(|call| call.cost).sum());
    let mut lines = vec![format!(
        "=== {}: {end}, {} calls, ${cost:.4}",
        case.name,
        tried.calls.len()
    )];
    for (name, entries) in points {
        lines.push(format!("--- {name}: {}", entries.len()));
        lines.extend(entries.iter().map(|entry| format!("  {entry}")));
    }
    lines.join("\n")
}
