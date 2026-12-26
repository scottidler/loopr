//! A Work and a Bundle of a recorded run, and one review of them by
//! `run_reviewer`. The live tests of the reviewer share it.

use std::path::PathBuf;
use std::sync::Arc;

use serde::Deserialize;

use agents::{CheckRunner, ReviewerConfig, ReviewerDeps, run_reviewer};
use context::InlineContextBuilder;
use domain::{
    AcceptanceCriteria, Bundle, BundleId, BundleStatus, Plan, PlanId, RecordedRuns, Review, Role, Verdict, Work, WorkId,
};
use llm::{LlmClient, Usage};
use store::Store;
use telemetry::digest::cost::cost_micros;

/// The `advisor` tier, which reviewed the saved runs.
pub const REVIEWER_MODEL: &str = "claude-opus-4-7";

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SavedWork {
    pub id: WorkId,
    pub title: String,
    pub files: Vec<String>,
    pub brief: String,
    pub acceptance_criteria: AcceptanceCriteria,
}

impl SavedWork {
    pub fn into_work(self, plan: &PlanId) -> Work {
        let mut work = Work::new(plan.clone(), self.title);
        work.id = self.id;
        work.files = self.files;
        work.acceptance_criteria = self.acceptance_criteria;
        work.brief = Some(self.brief);
        work
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SavedBundle {
    pub id: BundleId,
    pub branch_name: String,
    pub paths: Vec<String>,
    pub claims: Vec<String>,
    pub loc_changed: u32,
    pub recorded_runs: RecordedRuns,
    #[serde(default)]
    pub dropped_paths: Vec<String>,
    pub checks: Vec<SavedCheck>,
}

/// `live_reviewer_breaks.rs` runs its own checks, and reads less of it.
#[allow(dead_code)]
#[derive(Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SavedCheck {
    pub command: String,
    pub exit_code: i32,
    pub output: String,
    pub duration_ms: u64,
}

/// At list price, in millionths of a dollar.
pub fn price(usage: &Usage) -> u64 {
    cost_micros(
        REVIEWER_MODEL,
        usage.input_tokens,
        usage.output_tokens,
        usage.cache_creation_input_tokens,
        usage.cache_read_input_tokens,
    )
}

/// One Bundle to review, in a checkout of its commit `head`.
pub struct Submission {
    pub checkout: PathBuf,
    pub base: String,
    pub head: String,
    pub plan: Plan,
    pub work: Work,
    /// The other Works of the Plan.
    pub others: Vec<Work>,
    pub bundle: SavedBundle,
    pub check_commands: Vec<String>,
    pub check_runner: Arc<dyn CheckRunner>,
}

/// What `run_reviewer` returned, and the Review that it saved.
pub async fn run<L: LlmClient + Send + Sync>(
    submission: Submission,
    llm: L,
) -> (Result<Verdict, String>, Option<Review>) {
    let Submission { checkout, work, .. } = submission;
    let store = Store::open(&checkout).await.unwrap();
    store.plans().create(submission.plan).await.unwrap();
    for work in submission.others.into_iter().chain([work.clone()]) {
        store.works().create(work).await.unwrap();
    }

    let saved = submission.bundle;
    let mut bundle = Bundle::new(work.id.clone(), saved.branch_name, saved.claims);
    bundle.id = saved.id;
    bundle.paths = saved.paths;
    bundle.loc_changed = Some(saved.loc_changed);
    bundle.recorded_runs = saved.recorded_runs;
    bundle.dropped_paths = saved.dropped_paths;
    bundle.base_commit = Some(submission.base);
    bundle.head_commit = Some(submission.head);
    bundle.transition(BundleStatus::Triaged, Role::Reactor).unwrap();
    store.bundles().create(bundle.clone()).await.unwrap();
    let bundle = store.bundles().get(&bundle.id).await.unwrap();

    let deps = ReviewerDeps {
        llm,
        store,
        context: InlineContextBuilder::new(),
        config: ReviewerConfig {
            check_commands: submission.check_commands,
            model: REVIEWER_MODEL.to_string(),
            ..ReviewerConfig::default()
        },
        target: checkout.clone(),
        checkout_path: checkout,
        ephemeral_checkout: false,
        check_runner: submission.check_runner,
        last_attempt: false,
        path_deny_patterns: Vec::new(),
    };
    let verdict = run_reviewer(&bundle, &work, &deps).await.map_err(|e| e.to_string());
    let reviews = deps.store.reviews().list_by_bundle(&bundle.id).await.unwrap();
    let review = Review::last_of(&reviews).cloned();
    deps.store.close().await.unwrap();
    (verdict, review)
}
