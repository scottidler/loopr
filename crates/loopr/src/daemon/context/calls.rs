//! The `CallContext` of each role: the ids that its cost lines and trace lines
//! carry, and the process's trace. Every agent future is scoped with one of
//! these, so a role cannot run without its trace.

use std::sync::Arc;

use domain::{Bundle, PlanId, Work};
use llm::{CallContext, LlmClient};
use worktree::Worktree;

use super::DaemonContext;

impl<L: LlmClient + Send + Sync + 'static> DaemonContext<L> {
    pub(crate) fn decomposer_call(&self, plan_id: &PlanId) -> CallContext {
        self.call("decomposer", plan_id)
    }

    pub(crate) fn director_call(&self, plan_id: &PlanId) -> CallContext {
        self.call("director", plan_id)
    }

    /// The implementer before it has a worktree, which gives the attempt its
    /// number.
    pub(super) fn unnumbered_implementer_call(&self, work: &Work) -> CallContext {
        CallContext {
            work_id: Some(work.id.to_string()),
            ..self.call("implementer", &work.parent_id)
        }
    }

    pub(super) fn implementer_call(&self, work: &Work, worktree: &Worktree) -> CallContext {
        CallContext {
            attempt: Some(worktree.seq()),
            ..self.unnumbered_implementer_call(work)
        }
    }

    pub(super) fn reviewer_call(&self, work: &Work, bundle: &Bundle) -> CallContext {
        self.bundle_call("reviewer", work, bundle)
    }

    pub(super) fn integrator_call(&self, work: &Work, bundle: &Bundle) -> CallContext {
        self.bundle_call("integrator", work, bundle)
    }

    fn bundle_call(&self, role: &str, work: &Work, bundle: &Bundle) -> CallContext {
        CallContext {
            work_id: Some(work.id.to_string()),
            bundle_id: Some(bundle.id.to_string()),
            attempt: worktree::parse_branch(&bundle.branch_name).map(|(_, seq)| seq),
            ..self.call(role, &work.parent_id)
        }
    }

    fn call(&self, role: &str, plan_id: &PlanId) -> CallContext {
        CallContext {
            plan_id: Some(plan_id.to_string()),
            role: Some(role.to_string()),
            trace: Some(Arc::clone(&self.trace)),
            ..CallContext::default()
        }
    }
}

/// A trace for a test target, at a path that git ignores there.
#[cfg(test)]
pub(crate) fn trace_for_test(target: &std::path::Path) -> Arc<telemetry::Trace> {
    Arc::new(telemetry::Trace::new(target.join(".loopr").join("daemon.trace.jsonl")))
}
