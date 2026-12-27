//! Two independent brakes on an agent loop.
//!
//! - `Lifeguard`: ends an implementer attempt that repeats an identical
//!   action `max_repeat` times in a row.
//! - `ParseFailures`: ends a Director session after `max` passes in a row
//!   without a usable reply. `reset` is called ONLY after a reply that parsed,
//!   never unconditionally: the counter would stick at 0 or 1 and never end
//!   anything.
//!
//! Hash stability: actions are hashed via structural canonicalization
//! (keys sorted into a `BTreeMap` before `serde_json::to_string`),
//! not via raw `to_string` of the `serde_json::Value`. Cargo
//! features are additive; if any transitive workspace dep enables
//! `serde_json/preserve_order`, a raw `to_string` would emit keys
//! in insertion order and the dedupe hash would become unstable
//! across LLM key-emission order. Canonicalization removes that
//! dependency on the feature flag.

use std::collections::BTreeMap;
use std::hash::Hasher;

use serde_json::Value;
use tracing::{debug, instrument};

use crate::action::AgentAction;

#[derive(Debug, Clone)]
pub enum Decision {
    Continue,
    Escalate(String),
}

pub struct Lifeguard {
    /// Hash of the immediately preceding action. `None` before the first
    /// `check_action`. Load-bearing: the consecutive-streak detector
    /// compares each new action against it.
    last_hash: Option<u64>,
    /// Length of the current run of consecutive-identical actions. Reset
    /// to 1 whenever a different action arrives. This is CONSECUTIVE, not
    /// cumulative-per-hash: a legitimately repeated `cargo test` after
    /// distinct edits (A, B, A, B, A) never reaches the threshold because
    /// each repeat is interrupted.
    consecutive_count: u32,
    max_repeat: u32,
}

impl Lifeguard {
    pub fn new(max_repeat: u32) -> Self {
        Self {
            last_hash: None,
            consecutive_count: 0,
            max_repeat,
        }
    }

    /// Hash the action structurally and update the consecutive-run
    /// counter. If this action equals the immediately preceding one and
    /// the run length has reached `max_repeat`, return Escalate. A
    /// different action resets the run to 1. Otherwise Continue.
    #[instrument(
        level = "debug",
        skip_all,
        fields(
            action_kind = action.kind(),
            action_hash = tracing::field::Empty,
            action_count = tracing::field::Empty,
            max_repeat = self.max_repeat,
        ),
        ret,
    )]
    pub fn check_action(&mut self, action: &AgentAction) -> Decision {
        let span = tracing::Span::current();
        let hash = canonical_hash(action);
        span.record("action_hash", hash);
        // Consecutive-run semantics keyed off `last_hash`: same as the
        // previous action -> extend the run; different -> reset to 1.
        let my_count = if self.last_hash == Some(hash) { self.consecutive_count + 1 } else { 1 };
        self.consecutive_count = my_count;
        self.last_hash = Some(hash);
        span.record("action_count", my_count);
        debug!(
            action_kind = action.kind(),
            action_hash = format!("{hash:#018x}"),
            action_count = my_count,
            max_repeat = self.max_repeat,
            "lifeguard: action observed"
        );
        if my_count >= self.max_repeat {
            // Embed action_hash + action_count in the message itself. The
            // span fields exist (above), but at INFO-level filtering the
            // span open/close events are dropped while the implementer's
            // ERROR event survives — so the operator only sees this line.
            // Without action_hash here, "which action repeated?" requires
            // re-running at DEBUG. With it here, the answer is in every
            // log level. The 2026-04-24 instrumentation sweep missed this.
            return Decision::Escalate(format!(
                "same action repeated {my_count} times \
                 (action_kind={}, action_hash={hash:#018x}, max_repeat={})",
                action.kind(),
                self.max_repeat
            ));
        }
        Decision::Continue
    }
}

pub struct ParseFailures {
    in_a_row: u32,
    max: u32,
}

impl ParseFailures {
    pub fn new(max: u32) -> Self {
        Self { in_a_row: 0, max }
    }

    /// Called when the self-correction sub-loop exhausts its
    /// requery budget without a usable reply: one that can be read, and whose
    /// orders fit what the model was shown.
    /// Returns Escalate once `max` consecutive
    /// iterations have done so.
    #[instrument(
        name = "record_parse_failure",
        level = "debug",
        skip_all,
        fields(
            consecutive_parse_failures = tracing::field::Empty,
            max_parse_failures = self.max,
        ),
        ret,
    )]
    pub fn record(&mut self) -> Decision {
        self.in_a_row += 1;
        tracing::Span::current().record("consecutive_parse_failures", self.in_a_row);
        debug!(
            consecutive_parse_failures = self.in_a_row,
            max_parse_failures = self.max,
            "lifeguard: parse failure recorded"
        );
        if self.in_a_row >= self.max {
            Decision::Escalate(format!(
                "no usable reply in {} consecutive iterations (max_parse_failures={})",
                self.in_a_row, self.max
            ))
        } else {
            Decision::Continue
        }
    }

    /// Reset the parse-failure counter. MUST be called only on a
    /// usable reply, never unconditionally.
    pub fn reset(&mut self) {
        self.in_a_row = 0;
    }
}

/// FNV-1a 64-bit hash of the action's canonical JSON form.
/// Canonical = keys recursively sorted into `BTreeMap` before
/// serialization. Independent of whether the workspace enables
/// `serde_json/preserve_order`.
pub fn canonical_hash(action: &AgentAction) -> u64 {
    let json = serde_json::to_value(action).expect("AgentAction serializes to Value");
    let canonical = canonicalize(json);
    let s = serde_json::to_string(&canonical).expect("canonicalized Value serializes");
    let mut hasher = FnvHasher::default();
    hasher.write(s.as_bytes());
    hasher.finish()
}

/// Recursively canonicalize a `serde_json::Value`. Objects become
/// `Map` (backed by `BTreeMap` when `preserve_order` is off, but we
/// force ordering explicitly via a sorted `Vec` re-insertion so
/// the feature flag cannot affect the output).
fn canonicalize(v: Value) -> Value {
    match v {
        Value::Object(map) => {
            let mut sorted = BTreeMap::new();
            for (k, val) in map {
                sorted.insert(k, canonicalize(val));
            }
            let rebuilt: serde_json::Map<String, Value> = sorted.into_iter().collect();
            Value::Object(rebuilt)
        }
        Value::Array(items) => Value::Array(items.into_iter().map(canonicalize).collect()),
        other => other,
    }
}

/// Minimal FNV-1a implementation. Pinned here to avoid a crate
/// dep for one hash; the algorithm is short and stable.
#[derive(Default)]
struct FnvHasher {
    state: u64,
}

impl FnvHasher {
    const FNV_OFFSET: u64 = 0xcbf29ce484222325;
    const FNV_PRIME: u64 = 0x100000001b3;
}

impl Hasher for FnvHasher {
    fn finish(&self) -> u64 {
        if self.state == 0 { Self::FNV_OFFSET } else { self.state }
    }
    fn write(&mut self, bytes: &[u8]) {
        let mut s = if self.state == 0 { Self::FNV_OFFSET } else { self.state };
        for &b in bytes {
            s ^= u64::from(b);
            s = s.wrapping_mul(Self::FNV_PRIME);
        }
        self.state = s;
    }
}

#[cfg(test)]
mod tests;
