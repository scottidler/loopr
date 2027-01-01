//! One pass of the Director over one Blocked Work, by `run_director` with its
//! own prompt and parser, against the paid API or a script. The live tests of
//! the Director share it.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use agents::{DirectorConfig, DirectorDeps, DirectorError, Shutdown, WorkSpawner, run_director};
use context::InlineContextBuilder;
use domain::{
    Bundle, BundleId, ChangedFile, ChangedFiles, FileState, GivenUp, Guidance, Plan, PlanId, Review, Work, WorkId,
    WorkStatus,
};
use llm::LlmClient;
use store::Store;

use crate::order::{Decision, decision};
use crate::paid::{Budget, Call, Calls, Paid};

/// The model of the recorded measurements, not the default of the day.
pub const DIRECTOR_MODEL: &str = "claude-opus-4-7";

/// A Work that is Blocked, and the records that the Director reads for it.
#[derive(Clone)]
pub struct Blocked {
    pub plan: Plan,
    pub work: Work,
    /// The other Works of the Plan.
    pub others: Vec<Work>,
    pub bundles: Vec<Bundle>,
    pub reviews: Vec<Review>,
}

pub struct Pass {
    pub calls: Vec<Call>,
    pub decision: Decision,
}

/// The order is read from the reply, so nobody carries it out.
struct NoSpawner;

impl WorkSpawner for NoSpawner {
    fn accept_bundle(&self, _: BundleId) {}
    fn retry_work(&self, _: &PlanId, _: WorkId, _: u32, _: Guidance) {}
    fn override_work(&self, _: WorkId, _: WorkStatus, _: String) {}
    fn assign_work(&self, _: WorkId) {}
    async fn give_up_repair(&self, _: Work, _: GivenUp) -> Result<bool, String> {
        Ok(false)
    }
}

/// `records` is an empty folder for the store. The traces of the failed attempts
/// are found by `target`.
pub async fn ask<L>(blocked: &Blocked, records: &Path, target: PathBuf, client: L, budget: Arc<Budget>) -> Pass
where
    L: LlmClient + Send + Sync + 'static,
{
    let store = Arc::new(Store::open(records).await.unwrap());
    store.plans().create(blocked.plan.clone()).await.unwrap();
    for work in blocked.others.iter().chain([&blocked.work]) {
        store.works().create(work.clone()).await.unwrap();
    }
    for bundle in &blocked.bundles {
        store.bundles().create(bundle.clone()).await.unwrap();
    }
    for review in &blocked.reviews {
        store.reviews().create(review.clone()).await.unwrap();
    }

    let calls = Calls::default();
    let deps = DirectorDeps {
        llm: Paid {
            inner: client,
            budget,
            calls: Arc::clone(&calls),
            free_call: "director",
        },
        store,
        context: InlineContextBuilder::new(),
        spawner: NoSpawner,
        config: DirectorConfig {
            max_iterations: 1,
            max_restarts: 0,
            model: DIRECTOR_MODEL.to_string(),
            ..DirectorConfig::default()
        },
        target,
        shutdown: Shutdown::default(),
        operator_notify: Default::default(),
        director_statuses: Default::default(),
    };
    let plan_id = blocked.plan.id.clone();
    // In a task of its own, so that a panic loses neither the replies nor their cost.
    let ended = tokio::spawn(async move { run_director(&plan_id, &deps).await }).await;
    let broke_off = match ended {
        // The end of the only pass, whatever was decided in it.
        Ok(Err(DirectorError::NeedHelp(_))) => None,
        Ok(Err(e)) => Some(e.to_string()),
        Ok(Ok(())) => Some("the Director was not asked".to_string()),
        Err(panic) => Some(format!("the Director panicked: {panic}")),
    };
    let calls = std::mem::take(&mut *calls.lock().unwrap());
    let replies: Vec<Result<String, String>> = calls.iter().map(|call| call.reply.clone()).collect();
    Pass {
        decision: decision(&blocked.work, &replies, broke_off),
        calls,
    }
}

/// Files that an attempt edited, with their added and removed lines.
pub fn edited(files: &[(impl AsRef<str>, u32, u32)]) -> ChangedFiles {
    let files = files.iter().map(|(path, added, removed)| {
        let path = path.as_ref();
        ChangedFile {
            path: path.to_string(),
            added: Some(*added),
            removed: Some(*removed),
            state: FileState::Content(format!("{path}, {added}, {removed}")),
            own_edit: true,
        }
    });
    ChangedFiles::Known {
        files: files.collect(),
        more: 0,
    }
}
