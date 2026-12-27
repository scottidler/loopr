//! Runs the tries through the product and saves them. In the folder of the results:
//!
//! - `ledger.jsonl`: what all runs have spent
//! - `state.json`: the product, the prompts, the model and the docs that the tries are of
//! - `<doc>-<try>/<start>/call-<n>.json`: a call of the model, written when it ended
//! - `<doc>-<try>/<start>/try.json`: how the try ended. A start without it was broken off

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::{Arc, Mutex};
use std::time::Instant;

use decomposer::{DecomposerConfig, decompose, read_doc};
use domain::Plan;
use llm::{FatalReason, LlmClient, LlmError, Message, ToolCall, ToolSchema, Usage};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use tempfile::TempDir;
use tools::env::scrubbed;

use crate::paid::{Budget, Paid};

use super::Made;
use super::known::Case;
use super::verdict::Judged;

const LEDGER: &str = "ledger.jsonl";
const STATE: &str = "state.json";
const ENDED: &str = "try.json";

/// One call of the model.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Call {
    /// What it had to submit. Empty in a call from before there were two kinds.
    #[serde(default)]
    pub tool: String,
    pub system: String,
    pub user: String,
    /// The input of the tool, or why there is none.
    pub reply: Result<Value, String>,
    pub model: Option<String>,
    pub input_tokens: u64,
    pub output_tokens: u64,
    pub cache_write_tokens: u64,
    pub cache_read_tokens: u64,
    /// In millionths of a dollar.
    pub cost: u64,
    pub seconds: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Ended {
    Made(Made),
    /// The product refused the last reply too.
    Rejected(String),
    /// The cost cap refused a call.
    Cut(String),
    /// A call failed that the API did not bill, and the try ended without Works.
    NoReply(String),
}

#[derive(Debug, Clone)]
pub struct Try {
    pub case: String,
    pub number: u32,
    /// How often it was begun.
    pub starts: u32,
    pub calls: Vec<Call>,
    pub ended: Ended,
    pub seconds: f64,
}

/// `try.json`. The calls are in files of their own.
#[derive(Serialize, Deserialize)]
struct End {
    ended: Ended,
    seconds: f64,
}

/// What a try depends on, by name. Two tries can be counted together only when all of it
/// is the same.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct State {
    pub product: BTreeMap<String, String>,
    /// What is expected and how it is judged. The tries do not depend on it, but it has to
    /// be older than they are: another list makes another experiment.
    pub expected: BTreeMap<String, String>,
}

/// The sources that make the Works out of a doc and a reply, relative to this crate.
const PRODUCT: &[&str] = &[
    "src",
    "../context/src",
    "../context/prompts/decompose/doc",
    "../domain/src",
    "../llm/src",
    "tests/fixtures/doc",
];
const EXPECTED: &[&str] = &["judge/doc.rs", "judge/doc/known.rs", "judge/doc/verdict.rs"];
/// The prompts of a planning doc and what they can include. A user can have others than
/// the product, and those are the ones that count.
const PROMPTS: &[&str] = &["decompose/doc", "partials"];

impl State {
    /// `overrides` is the folder with the prompts of the user, `~/.config/loopr/prompts`.
    pub fn now(model: &str, longest_reply: u32, overrides: &Path) -> Result<Self, String> {
        let crate_dir = Path::new(env!("CARGO_MANIFEST_DIR"));
        let mut files: Vec<String> = EXPECTED.iter().map(ToString::to_string).collect();
        for part in PRODUCT {
            files_below(crate_dir, part, &mut files)?;
        }
        for part in PROMPTS {
            let part = overrides.join(part);
            if part.exists() {
                files_below(crate_dir, &part.to_string_lossy(), &mut files)?;
            }
        }
        let out = scrubbed(Command::new("git"))
            .current_dir(crate_dir)
            .args(["hash-object", "--no-filters", "--"])
            .args(&files)
            .output()
            .map_err(|e| format!("git hash-object: {e}"))?;
        if !out.status.success() {
            return Err(format!("git hash-object: {}", String::from_utf8_lossy(&out.stderr)));
        }
        let hashes = String::from_utf8_lossy(&out.stdout);
        let mut product: BTreeMap<String, String> = files.into_iter().zip(hashes.lines().map(str::to_string)).collect();
        let expected = EXPECTED
            .iter()
            .map(|file| (file.to_string(), product.remove(*file).unwrap_or_default()));
        let expected = expected.collect();
        product.insert("the model".to_string(), model.to_string());
        product.insert("llm.max-tokens".to_string(), longest_reply.to_string());
        Ok(Self { product, expected })
    }

    fn differences(&self, other: &Self) -> Vec<String> {
        let of = |a: &BTreeMap<String, String>, b: &BTreeMap<String, String>| -> Vec<String> {
            let names = a.keys().chain(b.keys());
            names.filter(|name| a.get(*name) != b.get(*name)).cloned().collect()
        };
        let mut names = [of(&self.product, &other.product), of(&self.expected, &other.expected)].concat();
        names.sort();
        names.dedup();
        names
    }
}

/// Tests are no part of the product.
fn files_below(crate_dir: &Path, part: &str, files: &mut Vec<String>) -> Result<(), String> {
    let failed = |e: std::io::Error| format!("{part}: {e}");
    let mut names = Vec::new();
    for entry in std::fs::read_dir(crate_dir.join(part)).map_err(failed)? {
        let entry = entry.map_err(failed)?;
        let name = entry.file_name().to_string_lossy().into_owned();
        names.push((format!("{part}/{name}"), name, entry.path().is_dir()));
    }
    names.sort();
    for (path, name, is_dir) in names {
        match (name.as_str(), is_dir) {
            ("tests" | "tests.rs", _) => {}
            (_, true) => files_below(crate_dir, &path, files)?,
            _ => files.push(path),
        }
    }
    Ok(())
}

pub struct Run {
    pub cases: &'static [Case],
    /// How often each doc is tried.
    pub tries: u32,
    pub results: PathBuf,
    pub state: State,
}

impl Run {
    /// The money of all runs with this folder.
    pub fn budget(&self, budget: Budget) -> Result<Arc<Budget>, String> {
        std::fs::create_dir_all(&self.results).map_err(|e| format!("{}: {e}", self.results.display()))?;
        budget.kept_in(&self.results.join(LEDGER)).map(Arc::new)
    }

    /// Refuses the tries of another state, and tries of which nobody knows the state.
    /// `Ok(false)` when there are none yet.
    pub fn check_state(&self) -> Result<bool, String> {
        let Some(saved) = read::<State>(&self.results.join(STATE))? else {
            let was_begun = |case: &Case| (1..=self.tries).any(|number| self.folder_of(case.name, number).exists());
            if self.cases.iter().any(was_begun) {
                return Err(format!(
                    "{STATE} is missing in {}, so nobody knows what its tries are of. They count for nothing",
                    self.results.display()
                ));
            }
            return Ok(false);
        };
        let differences = saved.differences(&self.state);
        if !differences.is_empty() {
            return Err(format!(
                "the tries in {} are of another state, and cannot be counted together with new ones. Different: {}. \
                 A new folder in LOOPR_PLAN_DOC_RESULTS begins from nothing, with money of its own",
                self.results.display(),
                differences.join(", ")
            ));
        }
        Ok(true)
    }

    fn folder_of(&self, case: &str, number: u32) -> PathBuf {
        self.results.join(format!("{case}-{number}"))
    }

    /// How often a try was begun. A folder is made before the first call.
    fn starts(&self, case: &str, number: u32) -> u32 {
        let folder = self.folder_of(case, number);
        let is_there = |start: &u32| folder.join(start.to_string()).is_dir();
        (1..).take_while(is_there).count() as u32
    }

    /// Every try that has ended, as its last ended start left it.
    pub fn saved(&self) -> Result<Vec<Try>, String> {
        let mut tries = Vec::new();
        for case in self.cases {
            for number in 1..=self.tries {
                let starts = self.starts(case.name, number);
                for start in (1..=starts).rev() {
                    let folder = self.folder_of(case.name, number).join(start.to_string());
                    let Some(End { ended, seconds }) = read(&folder.join(ENDED))? else {
                        continue;
                    };
                    tries.push(Try {
                        case: case.name.to_string(),
                        number,
                        starts,
                        calls: calls_in(&folder)?,
                        ended,
                        seconds,
                    });
                    break;
                }
            }
        }
        Ok(tries)
    }

    /// Every saved call, also those of a start that was broken off.
    pub fn all_calls(&self) -> Result<Vec<Call>, String> {
        let mut calls = Vec::new();
        for case in self.cases {
            for number in 1..=self.tries {
                for start in 1..=self.starts(case.name, number) {
                    let folder = self.folder_of(case.name, number).join(start.to_string());
                    calls.extend(calls_in(&folder)?);
                }
            }
        }
        Ok(calls)
    }

    /// Runs every try that has no result yet, one after the other, the first try of each
    /// doc first. `tell` gets each one when it has ended. Stops when the cap refuses a
    /// call: a pass needs them all.
    pub async fn go<L: LlmClient + Send + Sync>(
        &self,
        client: L,
        budget: &Arc<Budget>,
        mut tell: impl FnMut(&Case, &Try),
    ) -> Result<(), String> {
        if !self.check_state()? {
            std::fs::create_dir_all(&self.results).map_err(|e| format!("{}: {e}", self.results.display()))?;
            write(&self.results.join(STATE), &self.state)?;
        }
        let paid = Paid {
            inner: client,
            budget: Arc::clone(budget),
            calls: Arc::default(),
            free_call: "",
        };
        let saved = self.saved()?;
        for number in 1..=self.tries {
            for case in self.cases {
                let mut known = saved.iter().filter(|t| t.case == case.name && t.number == number);
                if known.any(|t| !matches!(Judged::of(case, &t.ended), Judged::Inconclusive(_))) {
                    continue;
                }
                let tried = self.start(case, number, &paid).await?;
                tell(case, &tried);
                if matches!(tried.ended, Ended::Cut(_)) {
                    return Ok(());
                }
            }
        }
        Ok(())
    }

    async fn start<L: LlmClient + Send + Sync>(&self, case: &Case, number: u32, paid: &Paid<L>) -> Result<Try, String> {
        let starts = self.starts(case.name, number) + 1;
        let folder = self.folder_of(case.name, number).join(starts.to_string());
        std::fs::create_dir_all(&folder).map_err(|e| format!("{}: {e}", folder.display()))?;
        let target = target_of(case)?;
        let doc = read_doc(case.doc, case.repo).map_err(|refused| refused.to_string())?;
        let mut plan = Plan::new(case.doc.to_string());
        plan.doc = Some(doc.source(case.repo));

        let recorder = Recorder {
            paid,
            folder: &folder,
            seen: Mutex::default(),
        };
        let begun = Instant::now();
        let result = decompose(&plan, target.path(), &recorder, &DecomposerConfig::default()).await;
        let seen = recorder.seen.into_inner().unwrap();
        if let Some(why) = seen.not_saved {
            return Err(why);
        }
        let ended = match (seen.cut, result) {
            (Some(why), _) => Ended::Cut(why),
            // The product goes on without the owners. A try that lacks them because a call
            // broke off says nothing about the model.
            (None, Ok(made)) if seen.broken_off && made.unproven_owners.is_some() => {
                Ended::NoReply(made.unproven_owners.unwrap_or_default())
            }
            (None, Ok(made)) => Ended::Made(Made {
                works: made.works,
                background: made.background,
                unproven_owners: made.unproven_owners,
            }),
            // A call that broke off took one of the three attempts from the model.
            (None, Err(error)) if seen.broken_off => Ended::NoReply(error.to_string()),
            (None, Err(error)) => Ended::Rejected(error.to_string()),
        };
        let seconds = begun.elapsed().as_secs_f64();
        let end = End { ended, seconds };
        write(&folder.join(ENDED), &end)?;
        Ok(Try {
            case: case.name.to_string(),
            number,
            starts,
            calls: calls_in(&folder)?,
            ended: end.ended,
            seconds,
        })
    }
}

/// A repository with the files of the target. The model sees only their names.
pub fn target_of(case: &Case) -> Result<TempDir, String> {
    let failed = |e: std::io::Error| e.to_string();
    let dir = TempDir::new().map_err(failed)?;
    for file in case.files() {
        let path = dir.path().join(file);
        std::fs::create_dir_all(path.parent().unwrap_or(dir.path())).map_err(failed)?;
        std::fs::write(path, "").map_err(failed)?;
    }
    // `-f`: a `.gitignore` of this machine could hide one of them.
    for args in [&["init", "-q", "-b", "main"][..], &["add", "-f", "-A"]] {
        let out = scrubbed(Command::new("git"))
            .arg("-C")
            .arg(dir.path())
            .args(args)
            .output()
            .map_err(failed)?;
        if !out.status.success() {
            return Err(format!("git {args:?}: {}", String::from_utf8_lossy(&out.stderr)));
        }
    }
    Ok(dir)
}

/// What the calls of one try have shown.
#[derive(Default)]
struct Seen {
    calls: usize,
    cut: Option<String>,
    /// The API did not bill a call that failed.
    broken_off: bool,
    not_saved: Option<String>,
}

struct Recorder<'a, L> {
    paid: &'a Paid<L>,
    folder: &'a Path,
    seen: Mutex<Seen>,
}

fn refusal(why: &str) -> LlmError {
    LlmError::Fatal {
        reason: FatalReason::ConfigInvalid(why.to_string()),
    }
}

impl<L: LlmClient + Send + Sync> LlmClient for Recorder<'_, L> {
    async fn complete_with_tool(
        &self,
        system: &str,
        user: &str,
        tool: ToolSchema,
        model: Option<&str>,
    ) -> Result<(ToolCall, Usage), LlmError> {
        {
            // The next request of the product can be shorter and fit again. The try is
            // lost all the same, so it would only cost money.
            let seen = self.seen.lock().unwrap();
            if let Some(why) = seen.cut.as_ref().or(seen.not_saved.as_ref()) {
                return Err(refusal(why));
            }
        }
        let submits = tool.name.clone();
        let begun = Instant::now();
        let result = self.paid.complete_with_tool(system, user, tool, model).await;
        let seconds = begun.elapsed().as_secs_f64();
        let mut seen = self.seen.lock().unwrap();
        // The budget keeps no call that it refused.
        let Some(kept) = self.paid.calls.lock().unwrap().pop() else {
            seen.cut = result.as_ref().err().map(ToString::to_string);
            return result;
        };
        seen.calls += 1;
        seen.broken_off |= result.as_ref().is_err_and(|error| error.billed_usage().is_none());
        let call = Call {
            tool: submits,
            system: system.to_string(),
            user: user.to_string(),
            reply: match &result {
                Ok((call, _)) => Ok(call.input.clone()),
                Err(_) => Err(kept.reply.err().unwrap_or_default()),
            },
            model: kept.usage.model,
            input_tokens: kept.usage.input_tokens,
            output_tokens: kept.usage.output_tokens,
            cache_write_tokens: kept.usage.cache_creation_input_tokens,
            cache_read_tokens: kept.usage.cache_read_input_tokens,
            cost: kept.cost,
            seconds,
        };
        if let Err(why) = write(&self.folder.join(format!("call-{}.json", seen.calls)), &call) {
            seen.not_saved = Some(why);
        }
        result
    }

    async fn complete_free(
        &self,
        _system: &str,
        _messages: &[Message],
        _model: Option<&str>,
    ) -> Result<(String, Usage), LlmError> {
        Err(refusal("the decomposer makes no such call"))
    }

    fn model(&self) -> &str {
        self.paid.model()
    }
}

fn calls_in(folder: &Path) -> Result<Vec<Call>, String> {
    let mut calls = Vec::new();
    while let Some(call) = read(&folder.join(format!("call-{}.json", calls.len() + 1)))? {
        calls.push(call);
    }
    Ok(calls)
}

fn read<T: DeserializeOwned>(file: &Path) -> Result<Option<T>, String> {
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
fn write<T: Serialize>(file: &Path, value: &T) -> Result<(), String> {
    let named = |e: String| format!("{}: {e}", file.display());
    let bytes = serde_json::to_vec_pretty(value).map_err(|e| named(e.to_string()))?;
    let unfinished = file.with_extension("unfinished");
    let written = std::fs::write(&unfinished, bytes).and_then(|()| std::fs::rename(&unfinished, file));
    written.map_err(|e| named(e.to_string()))
}
