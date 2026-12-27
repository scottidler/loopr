//! What one pass showed the model. An id comes back as text, so an order can name
//! a record of another Plan, or an attempt that failed while the model answered.

use std::collections::{HashMap, HashSet};

use context::DirectorState;
use domain::{BundleId, WorkId, WorkStatus};

use super::work_status_str;

pub(super) struct Seen {
    /// With the attempt that a Blocked one is on.
    works: HashMap<String, Option<u32>>,
    bundles: HashSet<String>,
}

impl Seen {
    pub(super) fn new(state: &DirectorState) -> Self {
        let blocked = work_status_str(WorkStatus::Blocked);
        let works = state.works.iter();
        Self {
            works: works
                .map(|w| (w.id.clone(), (w.status == blocked).then_some(w.attempt_count)))
                .collect(),
            bundles: state.bundles.iter().map(|b| b.id.clone()).collect(),
        }
    }

    pub(super) fn has_bundle(&self, id: &BundleId) -> bool {
        self.bundles.contains(id.as_ref())
    }

    pub(super) fn has_work(&self, id: &WorkId) -> bool {
        self.works.contains_key(id.as_ref())
    }

    /// Whether the Work was shown as Blocked on this attempt.
    pub(super) fn has_failed(&self, id: &WorkId, attempt: u32) -> bool {
        self.works.get(id.as_ref()) == Some(&Some(attempt))
    }
}
