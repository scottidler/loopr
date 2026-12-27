//! What a saved try was made with. Tries of two versions of the product are no
//! measurement of either.

use std::path::{Path, PathBuf};

use agents::auditor::{AuditConfig, codex_settings};
use sha2::{Digest, Sha256};

use super::known::Branch;

/// The crates that have a part in an audit, and their prompts. Not the harness: the
/// pass conditions may change after a try.
const PRODUCT: [&str; 11] = [
    "agents/src",
    "context/prompts",
    "context/src",
    "decomposer/src",
    "derive/src",
    "domain/src",
    "llm/src",
    "store/src",
    "telemetry/src",
    "tools/src",
    "worktree/src",
];

/// Of the code and the prompts, the settings of the reviewers, and the branch with its
/// repairs.
pub fn fingerprint(branch: &Branch, config: &AuditConfig) -> Result<String, String> {
    let crates = Path::new(concat!(env!("CARGO_MANIFEST_DIR"), "/.."));
    let settings = codex_settings(&config.codex_config())?;
    of(
        &PRODUCT.map(|part| crates.join(part)),
        &format!("{branch:?}\n{config:?}\n{settings}"),
    )
}

/// Of the files in `folders`, but for the unit tests, and of `rest`.
pub fn of(folders: &[PathBuf], rest: &str) -> Result<String, String> {
    let mut hash = Sha256::new();
    for folder in folders {
        let mut files = Vec::new();
        collect(folder, &mut files).map_err(|e| format!("{}: {e}", folder.display()))?;
        files.sort();
        for file in files {
            let content = std::fs::read(&file).map_err(|e| format!("{}: {e}", file.display()))?;
            let name = file.strip_prefix(folder).unwrap_or(&file).to_string_lossy();
            // With its length, so that no two sets of files are the same bytes.
            hash.update(format!("{name}\n{}\n", content.len()));
            hash.update(content);
        }
    }
    hash.update(rest);
    let bytes = hash.finalize();
    Ok(bytes.iter().take(8).map(|byte| format!("{byte:02x}")).collect())
}

fn collect(folder: &Path, files: &mut Vec<PathBuf>) -> std::io::Result<()> {
    for entry in std::fs::read_dir(folder)? {
        let entry = entry?;
        let name = entry.file_name();
        if name == "tests" || name == "tests.rs" {
            continue;
        }
        if entry.file_type()?.is_dir() {
            collect(&entry.path(), files)?;
        } else {
            files.push(entry.path());
        }
    }
    Ok(())
}
