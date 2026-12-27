//! What the calls of a paid test cost, in a file that outlives the process: one line
//! before each call with the most that it can cost, and one with its cost after it.

use std::collections::HashMap;
use std::fs::{File, OpenOptions};
use std::io::{Error, ErrorKind, Read, Result, Write};
use std::path::Path;
use std::time::Duration;

use serde::{Deserialize, Serialize};

/// Locked while it is open: two runs at the same time would each spend what is left.
pub struct Ledger {
    file: File,
    /// Numbers of calls begin anew in each process.
    run: usize,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Line {
    run: usize,
    call: usize,
    /// In millionths of a dollar, like `cost`.
    most: Option<u64>,
    cost: Option<u64>,
}

/// A process that was just started has the open files of this one for a moment, and
/// with them the lock of a ledger that is closed here.
const LOCK_TRIES: u32 = 50;
const BETWEEN_TRIES: Duration = Duration::from_millis(20);

fn lock(file: &File) -> Result<()> {
    for _ in 1..LOCK_TRIES {
        if file.try_lock().is_ok() {
            return Ok(());
        }
        std::thread::sleep(BETWEEN_TRIES);
    }
    file.try_lock().map_err(|_| Error::other("another run uses it"))
}

impl Ledger {
    /// The ledger in `path`, and what it says that was spent.
    pub fn open(path: &Path) -> Result<(Self, u64)> {
        let mut file = OpenOptions::new().read(true).append(true).create(true).open(path)?;
        lock(&file)?;
        let mut text = String::new();
        file.read_to_string(&mut text)?;
        // A run that was killed while it wrote. A call that has no whole line was not
        // sent yet, and one whose cost has none counts at its highest price.
        let whole = text.rfind('\n').map_or(0, |at| at + 1);
        file.set_len(whole as u64)?;
        let mut calls: HashMap<(usize, usize), u64> = HashMap::new();
        let mut run = 0;
        for line in text[..whole].lines() {
            let line: Line = serde_json::from_str(line).map_err(|e| Error::new(ErrorKind::InvalidData, e))?;
            run = run.max(line.run + 1);
            if let Some(micros) = line.cost.or(line.most) {
                calls.insert((line.run, line.call), micros);
            }
        }
        Ok((Self { file, run }, calls.values().sum()))
    }

    pub fn reserve(&self, call: usize, most: u64) -> Result<()> {
        self.write(call, Some(most), None)
    }

    pub fn settle(&self, call: usize, cost: u64) -> Result<()> {
        self.write(call, None, Some(cost))
    }

    fn write(&self, call: usize, most: Option<u64>, cost: Option<u64>) -> Result<()> {
        let run = self.run;
        let mut line = serde_json::to_vec(&Line { run, call, most, cost })?;
        line.push(b'\n');
        (&self.file).write_all(&line)
    }
}
