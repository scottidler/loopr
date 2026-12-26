//! Per-call context propagation.
//!
//! `MeteredLlmClient` is process-wide (one wrapper around the shared
//! `AnthropicClient`), so it cannot know which Plan / Work / role a given
//! `complete_*` call belongs to from its own state. The daemon's spawn
//! task bodies establish that identity once per task; this task-local
//! carries it down to the metered client so `costs.jsonl` can attribute
//! each call to the right Plan/Work/role without threading a context
//! parameter through the `LlmClient` trait (which would ripple to every
//! call site and every test fake).
//!
//! The propagation is task-local, not span-based: tracing span fields
//! are write-only at runtime (no public read-back), whereas a tokio
//! task-local is readable from inside the awaited call. Callers wrap the
//! agent future in [`CallContext::scope`]; callers that don't (CLI
//! one-shots, tests) see [`CallContext::current`] return the default
//! (all-`None`), and the cost line still records run/model/tokens.
//!
//! The context also carries the process's trace, so that whatever runs inside
//! the scope writes its lines with the right ids. See [`CallContext::record`].

use std::future::Future;
use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering};

use serde_json::Value;
use telemetry::{Trace, TraceIds};

/// Identity of the work a single LLM call is attributed to. All ids
/// are optional: the decomposer has no `work_id`, the Director has
/// neither `work_id` nor a per-Work role beyond `director`, and a CLI
/// one-shot has none of them.
#[derive(Clone, Debug, Default)]
pub struct CallContext {
    pub plan_id: Option<String>,
    pub work_id: Option<String>,
    pub role: Option<String>,
    /// The Bundle under review. Set for the reviewer only.
    pub bundle_id: Option<String>,
    /// Which attempt at the Work this is: the number in the branch name.
    pub attempt: Option<u32>,
    /// The turn of the agent loop, 0 before the first. Shared by all clones,
    /// so a clone kept outside the scope sees the turn the agent is in.
    pub iteration: Arc<AtomicU32>,
    /// Where [`CallContext::record`] writes.
    pub trace: Option<Arc<Trace>>,
}

tokio::task_local! {
    static CALL_CONTEXT: CallContext;
}

impl CallContext {
    /// Run `fut` with this context installed as the task-local for the
    /// duration of the future. Nested scopes shadow outer ones.
    pub async fn scope<F: Future>(ctx: CallContext, fut: F) -> F::Output {
        CALL_CONTEXT.scope(ctx, fut).await
    }

    /// The context installed by the nearest enclosing [`scope`], or the
    /// default (all-`None`) when no scope is active.
    ///
    /// [`scope`]: CallContext::scope
    pub fn current() -> CallContext {
        CALL_CONTEXT.try_with(|c| c.clone()).unwrap_or_default()
    }

    /// Called by the agent loops at the start of each turn: every line that is
    /// recorded from here on carries this number.
    pub fn begin_iteration(iteration: u32) {
        Self::current().iteration.store(iteration, Ordering::Relaxed);
    }

    /// Write one line to the trace, stamped with the ids of this context.
    /// Without a trace the line is dropped with a `warn!`, so that a call site
    /// outside of any context does not go unnoticed.
    pub fn record(&self, kind: &str, data: Value) {
        let Some(trace) = &self.trace else {
            tracing::warn!(
                kind,
                role = self.role.as_deref(),
                "no trace in the call context; line dropped"
            );
            return;
        };
        let ids = TraceIds {
            plan: self.plan_id.as_deref(),
            work: self.work_id.as_deref(),
            attempt: self.attempt,
            bundle: self.bundle_id.as_deref(),
            role: self.role.as_deref(),
            iteration: self.iteration.load(Ordering::Relaxed),
        };
        trace.record(kind, ids, &data);
    }
}

#[cfg(test)]
mod tests;
