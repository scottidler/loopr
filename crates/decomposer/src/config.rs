//! `DecomposerConfig`: this crate's own knob bag, composed into the
//! top-level loopr `Config` as `decomposer.*`.

use serde::{Deserialize, Serialize};

/// Decomposition knobs. Keys on disk are kebab-case
/// (`decomposer.max-children`).
#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(rename_all = "kebab-case", deny_unknown_fields, default)]
pub struct DecomposerConfig {
    /// Maximum child Works a single decomposition may produce. The
    /// handler spawns an Implementer per unblocked Work with no pool cap,
    /// so an unbounded decomposition (e.g. 50 children) would fan out 50
    /// concurrent agents. A decomposition exceeding this bound is a
    /// validation error that triggers a retry-with-error, twice at most, before bailing
    /// (same path as the other post-parse validation errors). Default 10.
    ///
    /// It does not count for a planning doc: a doc with 12 phases gives 12 Works, and they
    /// run one after the other.
    pub max_children: usize,
    /// Whether the final audit compares the merged branch with the plan. No key of its
    /// own: the caller copies `audit.enabled`. Without the audit, a goal, a non-goal or a
    /// decision that no Work owns would be checked by nobody, so it is always refused.
    #[serde(skip, default = "has_final_audit")]
    pub final_audit: bool,
}

fn has_final_audit() -> bool {
    true
}

impl Default for DecomposerConfig {
    fn default() -> Self {
        Self {
            max_children: 10,
            final_audit: has_final_audit(),
        }
    }
}
