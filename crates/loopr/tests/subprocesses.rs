//! No subprocess of loopr may start with the daemon's secrets. This looks at
//! the source of every crate, so that a new `Command::new` cannot forget it.

#![allow(clippy::unwrap_used)]

use std::path::{Path, PathBuf};

/// These build a command for `LaneRouter::spawn`, which strips it.
const FOR_THE_ROUTER: &[&str] = &["agents/src/check.rs", "tools/src/builtin/grep.rs", "tools/src/shell.rs"];

/// `bwrap_command` wraps one of them.
const BWRAP: &str = "let mut wrapped = tokio::process::Command::new(\"bwrap\");";

fn sources(dir: &Path, found: &mut Vec<PathBuf>) {
    for entry in std::fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() && !path.ends_with("tests") {
            sources(&path, found);
        } else if path.extension().is_some_and(|e| e == "rs") && !path.ends_with("tests.rs") {
            found.push(path);
        }
    }
}

#[test]
fn every_subprocess_is_started_without_the_secrets() {
    let crates = Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap();
    let mut files = Vec::new();
    for entry in std::fs::read_dir(crates).unwrap() {
        sources(&entry.unwrap().path().join("src"), &mut files);
    }
    let (mut scrubbed, mut forgotten) = (0, Vec::new());
    for file in files {
        let name = file.strip_prefix(crates).unwrap().to_str().unwrap().to_string();
        for (at, line) in std::fs::read_to_string(&file).unwrap().lines().enumerate() {
            let line = line.trim();
            if line.starts_with("//") || !line.contains("Command::new(") {
                continue;
            }
            if line.contains("scrubbed(") {
                scrubbed += 1;
            } else if !FOR_THE_ROUTER.contains(&name.as_str()) && line != BWRAP {
                forgotten.push(format!("{name}:{}: {line}", at + 1));
            }
        }
    }
    assert!(
        scrubbed > 20,
        "only {scrubbed} found: does this still look at the source?"
    );
    assert!(
        forgotten.is_empty(),
        "wrap these in tools::env::scrubbed: {forgotten:#?}"
    );
}
