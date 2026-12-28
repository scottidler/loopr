//! The trial of the Director after a failed repair: Phase 10 of
//! `docs/plan/2026-12-27-current-models-and-repairs.md`, which has the rules. Part A asks
//! it for the cause, Part B builds repairs with its answers and without them.
//!
//! What a try has left behind goes into a folder as it ends. A restart goes on from there,
//! and no try that has a result is paid for twice. It is not in `tests/`, because the
//! check that a test can fail breaks no file there.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use serde::Serialize;
use serde::de::DeserializeOwned;

use crate::paid::Budget;

use self::attempt::Attempt;
use self::case::Case;
use self::cause::Answer;
use self::grade::Grader;

#[path = "repairs/attempt.rs"]
pub mod attempt;
#[path = "repairs/case.rs"]
pub mod case;
#[path = "repairs/cause.rs"]
pub mod cause;
#[path = "repairs/grade.rs"]
pub mod grade;

/// Of each part, and of each group in Part B.
pub const TRIES: usize = 5;

/// Part B needs so many causes that count.
pub const CAUSES_THAT_COUNT: usize = 4;

/// Whose replies a client gives.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Asked {
    Director(usize),
    /// The Implementer that reads the answer of this try.
    With(usize),
    Without(usize),
}

pub struct Trial {
    pub case: Case,
    /// Where the results are saved.
    pub results: PathBuf,
    /// Of this part. The ledger is in `results`, and both parts have the same.
    pub budget: Arc<Budget>,
    pub grader: Grader,
    /// A pair of repairs begins only when so much is left.
    pub pair_dollars: f64,
}

impl Trial {
    pub fn ledger(results: &Path) -> PathBuf {
        std::fs::create_dir_all(results).unwrap();
        results.join("ledger.jsonl")
    }

    fn left_dollars(&self) -> f64 {
        self.budget.cap_dollars() - self.budget.spent_dollars()
    }

    fn write(&self, name: &str, text: impl AsRef<[u8]>) {
        std::fs::write(self.results.join(name), text).unwrap();
    }

    /// Whole or not at all: a file that is there says that the try has its result.
    fn save(&self, name: &str, value: &impl Serialize) {
        let half = self.results.join(format!("{name}.half"));
        std::fs::write(&half, serde_json::to_vec_pretty(value).unwrap()).unwrap();
        std::fs::rename(half, self.results.join(name)).unwrap();
    }

    fn saved<T: DeserializeOwned>(&self, name: &str) -> Option<T> {
        let text = std::fs::read(self.results.join(name)).ok()?;
        Some(serde_json::from_slice(&text).unwrap_or_else(|e| panic!("{name}: {e}")))
    }

    pub fn answer(&self, number: usize) -> Option<Answer> {
        self.saved(&format!("cause-{number}.json"))
    }

    pub fn attempt(&self, asked: Asked) -> Option<Attempt> {
        self.saved(&format!("{}.json", attempt::name(asked)))
    }
}

pub fn dollars(micros: u64) -> f64 {
    micros as f64 / 1e6
}
