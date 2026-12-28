//! The tries of one half on the disk, outside of the repository:
//!
//! - `ledger.jsonl`: what all runs with this folder have spent
//! - `state.json`: the product, the models and the expectations that the tries are of
//! - `<name>-<number>/<start>/`: `call-<n>.json` for each call of a model, `trace.jsonl`,
//!   and `try.json`, how the try ended. A start without it was broken off.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use serde::Serialize;
use serde::de::DeserializeOwned;
use sha2::{Digest, Sha256};

use crate::paid::Budget;

const LEDGER: &str = "ledger.jsonl";
const STATE: &str = "state.json";
const ENDED: &str = "try.json";

/// A hash or a value by the name of what it is of. Tries count together only when all of
/// it is the same.
pub type State = BTreeMap<String, String>;

/// What has a part in a request for files, relative to this crate. The fixtures and the
/// judge are in it too: another list of right answers makes another experiment.
const PARTS: [&str; 16] = [
    "src",
    "../context/prompts/agents",
    "../context/prompts/partials",
    "../context/src",
    "../decomposer/src",
    "../decomposer/tests/fixtures/doc",
    "../domain/src",
    "../llm/src",
    "../store/src",
    "../tools/src",
    "../worktree/src",
    "judge/read.rs",
    "judge/requests",
    "judge/jail.rs",
    "judge/workshop.rs",
    "tests/fixtures/file-requests",
];

/// `settings` are the models and their limits.
pub fn state_now(settings: &[(&str, String)]) -> Result<State, String> {
    let crate_dir = Path::new(env!("CARGO_MANIFEST_DIR"));
    let mut state: State = settings
        .iter()
        .map(|(name, value)| (name.to_string(), value.clone()))
        .collect();
    for part in PARTS {
        let hash = hash_of(&crate_dir.join(part)).map_err(|e| format!("{part}: {e}"))?;
        state.insert(part.to_string(), hash);
    }
    Ok(state)
}

/// Of a file, or of the files below a folder without its unit tests.
fn hash_of(path: &Path) -> std::io::Result<String> {
    let mut files = Vec::new();
    match path.is_dir() {
        true => files_below(path, &mut files)?,
        false => files.push(path.to_path_buf()),
    }
    files.sort();
    let mut hash = Sha256::new();
    for file in files {
        let content = std::fs::read(&file)?;
        let name = file.strip_prefix(path).unwrap_or(&file).to_string_lossy();
        // With its length, so that no two sets of files are the same bytes.
        hash.update(format!("{name}\n{}\n", content.len()));
        hash.update(content);
    }
    let bytes = hash.finalize();
    Ok(bytes.iter().take(8).map(|byte| format!("{byte:02x}")).collect())
}

fn files_below(folder: &Path, files: &mut Vec<PathBuf>) -> std::io::Result<()> {
    for entry in std::fs::read_dir(folder)? {
        let entry = entry?;
        let name = entry.file_name();
        if name == "tests" || name == "tests.rs" {
            continue;
        }
        match entry.file_type()?.is_dir() {
            true => files_below(&entry.path(), files)?,
            false => files.push(entry.path()),
        }
    }
    Ok(())
}

pub struct Folder {
    pub root: PathBuf,
    pub state: State,
}

impl Folder {
    /// The money of all runs with this folder.
    pub fn budget(&self, budget: Budget) -> Result<Arc<Budget>, String> {
        std::fs::create_dir_all(&self.root).map_err(|e| format!("{}: {e}", self.root.display()))?;
        budget.kept_in(&self.root.join(LEDGER)).map(Arc::new)
    }

    /// Refuses the tries of another state, and tries of which nobody knows the state.
    /// `Ok(false)` when there are none yet.
    pub fn check_state(&self) -> Result<bool, String> {
        let root = self.root.display();
        let Some(saved) = read::<State>(&self.root.join(STATE))? else {
            let entries = std::fs::read_dir(&self.root).into_iter().flatten().flatten();
            return match entries.map(|entry| entry.path()).any(|path| path.is_dir()) {
                true => Err(format!(
                    "{STATE} is missing in {root}, so nobody knows what its tries are of. They count for nothing"
                )),
                false => Ok(false),
            };
        };
        let names = saved.keys().chain(self.state.keys());
        let mut different: Vec<&str> = names
            .filter(|name| saved.get(*name) != self.state.get(*name))
            .map(String::as_str)
            .collect();
        different.sort_unstable();
        different.dedup();
        match different.is_empty() {
            true => Ok(true),
            false => Err(format!(
                "the tries in {root} are of another state, and cannot be counted together with new ones. Different: \
                 {}. A new folder in LOOPR_FILE_REQUESTS_RESULTS begins from nothing, with money of its own",
                different.join(", ")
            )),
        }
    }

    /// Before the first paid call.
    pub fn begin(&self) -> Result<(), String> {
        if !self.check_state()? {
            std::fs::create_dir_all(&self.root).map_err(|e| format!("{}: {e}", self.root.display()))?;
            write(&self.root.join(STATE), &self.state)?;
        }
        Ok(())
    }

    fn folder_of(&self, name: &str, number: u32) -> PathBuf {
        self.root.join(format!("{name}-{number}"))
    }

    /// How often a try was begun.
    pub fn starts(&self, name: &str, number: u32) -> u32 {
        let folder = self.folder_of(name, number);
        (1..)
            .take_while(|start| folder.join(start.to_string()).is_dir())
            .count() as u32
    }

    /// An empty folder for the next start of a try. It exists before the first call.
    pub fn next_start(&self, name: &str, number: u32) -> Result<PathBuf, String> {
        let start = self.starts(name, number) + 1;
        let folder = self.folder_of(name, number).join(start.to_string());
        std::fs::create_dir_all(&folder).map_err(|e| format!("{}: {e}", folder.display()))?;
        Ok(folder)
    }

    pub fn end<T: Serialize>(&self, folder: &Path, ended: &T) -> Result<(), String> {
        write(&folder.join(ENDED), ended)
    }

    /// How the last start of a try ended that did end.
    pub fn ended<T: DeserializeOwned>(&self, name: &str, number: u32) -> Result<Option<T>, String> {
        for start in (1..=self.starts(name, number)).rev() {
            let file = self.folder_of(name, number).join(start.to_string()).join(ENDED);
            if let Some(ended) = read(&file)? {
                return Ok(Some(ended));
            }
        }
        Ok(None)
    }
}

pub fn read<T: DeserializeOwned>(file: &Path) -> Result<Option<T>, String> {
    let named = |e: String| format!("{}: {e}", file.display());
    match std::fs::read(file) {
        Ok(bytes) => serde_json::from_slice(&bytes)
            .map(Some)
            .map_err(|e| named(e.to_string())),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(named(e.to_string())),
    }
}

/// Whole or not at all: a run can be killed at any time.
pub fn write<T: Serialize>(file: &Path, value: &T) -> Result<(), String> {
    let named = |e: String| format!("{}: {e}", file.display());
    let bytes = serde_json::to_vec_pretty(value).map_err(|e| named(e.to_string()))?;
    let unfinished = file.with_extension("unfinished");
    let written = std::fs::write(&unfinished, bytes).and_then(|()| std::fs::rename(&unfinished, file));
    written.map_err(|e| named(e.to_string()))
}

/// How a try of one half ended.
pub trait Ended: Serialize + DeserializeOwned {
    fn not_run(&self) -> Option<&super::NotRun>;
}

impl Folder {
    /// The saved tries that ended, by their name and number.
    pub fn all<T: Ended>(&self, jobs: &[(&'static str, u32)]) -> Result<BTreeMap<(&'static str, u32), T>, String> {
        let mut tries = BTreeMap::new();
        for (name, number) in jobs {
            if let Some(tried) = self.ended(name, *number)? {
                tries.insert((*name, *number), tried);
            }
        }
        Ok(tries)
    }

    /// Runs every try that has no result yet, one after the other, and saves it. `run` gets
    /// the folder of the try. A try that says nothing ends the run: the next one begins
    /// with it, and pays for no saved try again.
    pub async fn go<T: Ended>(
        &self,
        jobs: &[(&'static str, u32)],
        run: impl AsyncFn(&'static str, u32, &Path) -> T,
        mut tell: impl FnMut(&str, u32, &T),
    ) -> Result<(), String> {
        self.begin()?;
        let saved = self.all::<T>(jobs)?;
        for (name, number) in jobs {
            if saved
                .get(&(*name, *number))
                .is_some_and(|tried| tried.not_run().is_none())
            {
                continue;
            }
            let folder = self.next_start(name, *number)?;
            let tried = run(name, *number, &folder).await;
            self.end(&folder, &tried)?;
            tell(name, *number, &tried);
            if tried.not_run().is_some() {
                break;
            }
        }
        Ok(())
    }
}
