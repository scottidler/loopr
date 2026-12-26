//! Who may work in the checkout of an attempt: one review at a time.
//!
//! The Director's sweep and the start of the daemon can both order a review of a
//! Bundle that has one already. In the same checkout, the second would take the
//! break of the first for a leftover, and undo it under the running checks.

use std::collections::HashSet;
use std::sync::{Arc, Mutex, PoisonError};

/// By the branch of the attempt, which names its checkout.
pub(super) type Owners = Arc<Mutex<HashSet<String>>>;

/// Until it is dropped, which a cancelled task does too.
pub(super) struct Owner {
    owners: Owners,
    branch: String,
}

/// `None` when another review has it. That one brings the Bundle to an end, or
/// the sweep of the Director orders a new one.
pub(super) fn claim(owners: &Owners, branch: &str) -> Option<Owner> {
    let is_free = lock(owners).insert(branch.to_string());
    is_free.then(|| Owner {
        owners: Arc::clone(owners),
        branch: branch.to_string(),
    })
}

impl Drop for Owner {
    fn drop(&mut self) {
        lock(&self.owners).remove(&self.branch);
    }
}

/// Each use is one insert or remove, so a panic leaves nothing half done.
fn lock(owners: &Owners) -> std::sync::MutexGuard<'_, HashSet<String>> {
    owners.lock().unwrap_or_else(PoisonError::into_inner)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_checkout_has_one_owner_at_a_time() {
        let owners = Owners::default();
        let first = claim(&owners, "loopr/wk-1-1").unwrap();
        assert!(claim(&owners, "loopr/wk-1-1").is_none());
        assert!(claim(&owners, "loopr/wk-1-2").is_some());
        assert!(
            claim(&owners, "loopr/wk-1-1").is_none(),
            "a refused claim frees nothing"
        );
        drop(first);
        assert!(claim(&owners, "loopr/wk-1-1").is_some());
    }
}
