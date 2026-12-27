//! The code of the first Work of the fourth `whitespace` run, before and after
//! it, and runs of its checks on that code with a break in it.

use std::future::Future;
use std::path::Path;
use std::pin::Pin;

use agents::{CheckOutcome, CheckRunner};
use serde::Deserialize;

macro_rules! files {
    ($folder:literal: $($path:literal),*) => {
        [$((
            $path,
            include_str!(concat!("../fixtures/reviewer-plan-text/", $folder, "/", $path, ".txt")),
        )),*]
    };
}

/// Commit `c5aa1da`.
pub const BASE: [(&str, &str); 6] =
    files!("base": "Cargo.lock", "Cargo.toml", "src/cli.rs", "src/config.rs", "src/lib.rs", "src/walker.rs");
/// Commit `da11bdb`.
pub const CODE: [(&str, &str); 6] =
    files!("recorded": "Cargo.lock", "Cargo.toml", "src/cli.rs", "src/config.rs", "src/lib.rs", "src/walker.rs");

/// A break that a model named, and what `cargo test` said to it.
#[derive(Deserialize)]
#[serde(rename_all = "kebab-case")]
pub struct Recorded {
    pub test: String,
    pub file: String,
    pub old: String,
    pub new: String,
    /// `None` when the break was refused.
    pub exit_code: Option<i32>,
    pub output: Option<String>,
}

pub fn recorded(fixture: &str) -> Vec<Recorded> {
    serde_json::from_str(fixture).unwrap()
}

/// Answers with the recorded run of the break that is in the checkout.
pub struct Replay {
    pub breaks: Vec<Recorded>,
    /// Exit code and output of each check without a break. Empty when none runs
    /// that way.
    pub unbroken: Vec<(i32, String)>,
}

impl Replay {
    fn is_in(brk: Option<&Recorded>, checkout: &Path) -> bool {
        CODE.iter().all(|(path, code)| {
            let expected = match brk {
                Some(brk) if brk.file == *path => code.replacen(&brk.old, &brk.new, 1),
                _ => code.to_string(),
            };
            std::fs::read_to_string(checkout.join(path)).unwrap() == expected
        })
    }
}

impl CheckRunner for Replay {
    fn run<'a>(
        &'a self,
        checkout: &'a Path,
        commands: &'a [String],
    ) -> Pin<Box<dyn Future<Output = Vec<CheckOutcome>> + Send + 'a>> {
        let mut said = self.unbroken.clone();
        if said.is_empty() || !Self::is_in(None, checkout) {
            let brk = self.breaks.iter().find(|brk| Self::is_in(Some(brk), checkout));
            let brk = brk.expect("a recorded break is applied");
            // The tests are the first check. `clippy`, the second, never noticed a break.
            said.resize(commands.len(), (0, String::new()));
            said[0] = (brk.exit_code.unwrap(), brk.output.clone().unwrap());
        }
        let outcomes = commands
            .iter()
            .zip(said)
            .map(|(command, (exit_code, output))| CheckOutcome {
                command: command.clone(),
                exit_code,
                combined_output: output,
                persisted_output_path: None,
                duration_ms: 1,
                environment_error: None,
                overruled: None,
            });
        let outcomes = outcomes.collect();
        Box::pin(async move { outcomes })
    }
}
