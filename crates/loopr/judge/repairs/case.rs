//! A Plan whose repair has failed: its records, and copies of its repository that end at
//! the audited commit.

use std::path::{Path, PathBuf};
use std::process::Command;

use domain::{Audit, Plan, Work};
use serde::de::DeserializeOwned;
use serde_json::Value;
use store::Store;
use tempfile::TempDir;
use tools::env::scrubbed;
use worktree::ensure_loopr_excludes;

use crate::repo::{git, init};

pub struct Case {
    pub plan: Plan,
    /// Without a Work for the audit that is open.
    pub works: Vec<Work>,
    /// The first round first. The last one blocks.
    pub audits: Vec<Audit>,
    /// Only read.
    pub source: PathBuf,
}

/// A folder in which a jail runs. An overlay leaves closed folders in it.
pub struct Folder(TempDir);

impl Folder {
    pub fn new() -> Self {
        Self(TempDir::new().unwrap())
    }

    /// Without links: the jail shows one path, and git writes the resolved one.
    pub fn path(&self) -> PathBuf {
        self.0.path().canonicalize().unwrap()
    }
}

impl Drop for Folder {
    fn drop(&mut self) {
        let mut open = scrubbed(Command::new("chmod"));
        let _ = open.args(["-R", "u+rwX"]).arg(self.0.path()).status();
    }
}

/// The last version of every record.
fn rows<T: DeserializeOwned>(target: &Path, collection: &str) -> Result<Vec<T>, String> {
    let path = target.join(".loopr/taskstore").join(format!("{collection}.jsonl"));
    let failed = |e: String| format!("{}: {e}", path.display());
    let text = std::fs::read_to_string(&path).map_err(|e| failed(e.to_string()))?;
    let mut last: Vec<Value> = Vec::new();
    for line in text.lines() {
        let row: Value = serde_json::from_str(line).map_err(|e| failed(e.to_string()))?;
        last.retain(|known| known["id"] != row["id"]);
        last.push(row);
    }
    last.into_iter()
        .map(|row| serde_json::from_value(row).map_err(|e| failed(e.to_string())))
        .collect()
}

impl Case {
    /// The one Plan of a recorded run.
    pub fn recorded(target: &Path) -> Result<Self, String> {
        let mut plans: Vec<Plan> = rows(target, "plans")?;
        let mut audits: Vec<Audit> = rows(target, "audits")?;
        audits.sort_by_key(|audit| audit.round);
        Ok(Self {
            plan: plans.pop().ok_or("the run has no Plan")?,
            works: rows(target, "works")?,
            audits,
            source: target.to_path_buf(),
        })
    }

    pub fn blocked(&self) -> &Audit {
        self.audits.last().expect("an audit")
    }

    /// A new repository in `to` with the audited commit and what is below it, on the branch
    /// of the Plan. The source can have later commits, and nobody may see them.
    pub fn copy(&self, to: &Path) {
        let head = &self.blocked().head_commit;
        copy(&self.source, head, to);
        git(to, &["branch", self.plan.branch.as_deref().expect("a branch"), head]);
        ensure_loopr_excludes(to).unwrap();
    }

    /// The records in a new store of `repo`. The last audit is `blocked`.
    pub async fn store(&self, repo: &Path, blocked: &Audit) -> Store {
        let store = Store::open(repo).await.unwrap();
        store.plans().create(self.plan.clone()).await.unwrap();
        for work in &self.works {
            store.works().create(work.clone()).await.unwrap();
        }
        let earlier = self.audits.iter().filter(|audit| audit.id != blocked.id);
        for audit in earlier.chain([blocked]) {
            store.audits().create(audit.clone()).await.unwrap();
        }
        store
    }
}

/// `commit` of `source` in a new repository, checked out, with nothing newer.
pub fn copy(source: &Path, commit: &str, to: &Path) {
    std::fs::create_dir_all(to).unwrap();
    init(to);
    git(to, &["fetch", "-q", "--no-tags", source.to_str().unwrap(), commit]);
    git(to, &["checkout", "-q", "-B", "main", commit]);
    std::fs::remove_file(to.join(".git/FETCH_HEAD")).unwrap();
}
