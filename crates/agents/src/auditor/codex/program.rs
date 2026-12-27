//! Where the program of Codex is, and what the jail gets of it and of its settings.

use std::path::{Path, PathBuf};

use serde_json::Value;
use toml::{Table, Value as Setting};

/// Off: everything that reaches beyond the checkouts, and what Codex starts by
/// itself.
const OFF: [&str; 14] = [
    "apps",
    "plugins",
    "remote_plugin",
    "browser_use",
    "browser_use_external",
    "in_app_browser",
    "computer_use",
    "image_generation",
    "memories",
    "hooks",
    "tool_suggest",
    "skill_mcp_dependency_install",
    "daemon_auto_start",
    "daemon_updates",
];

/// What the audit keeps of the user's `config.toml`.
const KEPT: [&str; 3] = ["model", "model_reasoning_effort", "personality"];

/// What the jail mounts, and where. The program is `<PROGRAM>/bin/codex` in the jail.
#[derive(Debug, PartialEq, Eq)]
pub(super) struct Program {
    pub(super) host: PathBuf,
    pub(super) inside: &'static str,
}

pub(super) const PROGRAM: &str = "/work/codex/bin/codex";

/// `program` is a path, or a name in `search`, the value of `PATH`.
pub(super) fn find(program: &Path, search: &std::ffi::OsStr) -> Result<Program, String> {
    let missing = || format!("codex is not installed: there is no program `{}`", program.display());
    let found = if program.components().count() > 1 {
        program.canonicalize().ok()
    } else {
        let folders = std::env::split_paths(search);
        folders
            .filter_map(|folder| folder.join(program).canonicalize().ok())
            .find(|file| file.is_file())
    };
    let found = found.filter(|file| file.is_file()).ok_or_else(missing)?;
    if found.extension().is_some_and(|e| e == "js") {
        // The package of npm: a small script that starts the real program.
        let native = native_of(&found).ok_or_else(|| {
            format!(
                "the program of codex was not found in the package of {}",
                found.display()
            )
        })?;
        return Ok(Program {
            host: native,
            inside: "/work/codex",
        });
    }
    Ok(Program {
        host: found,
        inside: PROGRAM,
    })
}

/// The folder with `bin/codex` and the files that it needs.
fn native_of(script: &Path) -> Option<PathBuf> {
    let package = script.parent()?.parent()?;
    let scopes = [package.join("node_modules/@openai"), package.parent()?.to_path_buf()];
    let below = |folder: &Path| -> Vec<PathBuf> {
        let entries = std::fs::read_dir(folder).into_iter().flatten().flatten();
        entries.map(|entry| entry.path()).collect()
    };
    let packages = scopes.iter().flat_map(|scope| below(scope));
    packages
        .flat_map(|package| below(&package.join("vendor")))
        .find(|folder| folder.join("bin/codex").is_file())
}

/// The `config.toml` of the jail: the model of the user, and nothing that reaches out.
pub(super) fn settings(home: &Path) -> Result<String, String> {
    let path = home.join("config.toml");
    let text = match std::fs::read_to_string(&path) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => String::new(),
        read => read.map_err(|e| format!("the settings of codex, {}: {e}", path.display()))?,
    };
    let user: Table = text
        .parse()
        .map_err(|_| format!("the settings of codex, {}, cannot be read", path.display()))?;
    let mut settings = Table::new();
    for key in KEPT {
        if let Some(value) = user.get(key).filter(|v| v.is_str()) {
            settings.insert(key.to_string(), value.clone());
        }
    }
    settings.insert("web_search".to_string(), Setting::from("disabled"));
    let off = OFF.map(|feature| (feature.to_string(), Setting::from(false)));
    settings.insert("features".to_string(), Setting::Table(off.into_iter().collect()));
    toml::to_string(&settings).map_err(|e| e.to_string())
}

/// The form of the last message, as the API wants it: every field is required.
pub(super) fn report_schema(entry: Value, list: &str) -> String {
    serde_json::json!({
        "type": "object",
        "required": [list],
        "additionalProperties": false,
        "properties": { list: { "type": "array", "items": entry } },
    })
    .to_string()
}

#[cfg(test)]
mod tests;
