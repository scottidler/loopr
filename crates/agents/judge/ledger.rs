//! What the calls of a paid run cost, in a file that outlives the process: one line
//! before each call with the most that it can cost, and one with its cost after it.
//! Another line has the cost cap of the run, and the last one counts.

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
#[serde(untagged)]
enum Line {
    Call(Call),
    Cap(Cap),
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Cap {
    /// In millionths of a dollar.
    cap: u64,
}

/// What a ledger says.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Kept {
    /// In millionths of a dollar, like `cap`.
    pub spent: u64,
    pub cap: Option<u64>,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Call {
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

/// What the whole lines of `text` say, and the number of the next process.
fn read(text: &str) -> Result<(Kept, usize)> {
    let mut calls: HashMap<(usize, usize), u64> = HashMap::new();
    let (mut cap, mut run) = (None, 0);
    for line in text.lines() {
        match serde_json::from_str(line).map_err(|e| Error::new(ErrorKind::InvalidData, e))? {
            Line::Cap(line) => cap = Some(line.cap),
            Line::Call(line) => {
                run = run.max(line.run + 1);
                if let Some(micros) = line.cost.or(line.most) {
                    calls.insert((line.run, line.call), micros);
                }
            }
        }
    }
    let spent = calls.values().sum();
    Ok((Kept { spent, cap }, run))
}

/// A run that was killed while it wrote. A call that has no whole line was not sent yet,
/// and one whose cost has none counts at its highest price.
fn whole_lines(text: &str) -> &str {
    &text[..text.rfind('\n').map_or(0, |at| at + 1)]
}

/// What the ledger in `path` says, also while a run uses it.
#[allow(dead_code)] // not every test that includes this file has a ledger
pub fn kept(path: &Path) -> Result<Kept> {
    read(whole_lines(&std::fs::read_to_string(path)?)).map(|(kept, _)| kept)
}

impl Ledger {
    /// The ledger in `path`, and what it says.
    pub fn open(path: &Path) -> Result<(Self, Kept)> {
        let mut file = OpenOptions::new().read(true).append(true).create(true).open(path)?;
        lock(&file)?;
        let mut text = String::new();
        file.read_to_string(&mut text)?;
        let whole = whole_lines(&text);
        file.set_len(whole.len() as u64)?;
        let (kept, run) = read(whole)?;
        Ok((Self { file, run }, kept))
    }

    pub fn set_cap(&self, cap: u64) -> Result<()> {
        self.write(&Line::Cap(Cap { cap }))
    }

    pub fn reserve(&self, call: usize, most: u64) -> Result<()> {
        self.call(call, Some(most), None)
    }

    pub fn settle(&self, call: usize, cost: u64) -> Result<()> {
        self.call(call, None, Some(cost))
    }

    fn call(&self, call: usize, most: Option<u64>, cost: Option<u64>) -> Result<()> {
        let run = self.run;
        self.write(&Line::Call(Call { run, call, most, cost }))
    }

    fn write(&self, line: &Line) -> Result<()> {
        let mut line = serde_json::to_vec(line)?;
        line.push(b'\n');
        (&self.file).write_all(&line)
    }
}
