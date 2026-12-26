//! The `break` line of the trace: one per run of the checks on broken code. It
//! is no `check` line, because a failed check is the wanted result here.

use std::time::Duration;

use llm::CallContext;
use serde_json::json;

use super::{Break, Outcome, Trial};
use crate::check::trace_data;

const BREAK_KIND: &str = "break";

pub(super) fn record(brk: &Break, trial: &Trial, took: Duration) {
    let (outcome, reason) = match &trial.outcome {
        Outcome::Caught => ("caught", None),
        Outcome::Weak => ("weak", None),
        Outcome::Unclear(why) => ("unclear", Some(why.to_string())),
    };
    CallContext::current().record(
        BREAK_KIND,
        json!({
            "test": brk.test,
            "file": brk.file,
            "old": brk.old,
            "new": brk.new,
            "outcome": outcome,
            "reason": reason,
            "duration_ms": u64::try_from(took.as_millis()).unwrap_or(u64::MAX),
            "checks": trial.checks.iter().map(trace_data).collect::<Vec<_>>(),
        }),
    );
}
