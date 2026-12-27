//! The limits that end every run of the Director, whatever it does.

use tokio::time::Instant;

use crate::config::DirectorConfig;

/// Counted over all restarts of one `run_director`. A session that fails after a
/// while gets its restarts back, so limits of a session alone would never end.
///
/// A Plan without a failure has always had these limits, so counting on over a
/// restart ends no Plan earlier than that. The stall loses nothing, and the
/// revival of the Plan starts a new count.
pub(super) struct Limits {
    started: Instant,
    passes: u32,
}

impl Limits {
    pub(super) fn new() -> Self {
        Self {
            started: Instant::now(),
            passes: 0,
        }
    }

    /// Count a pass that ended. The limit that is reached with it, in words.
    pub(super) fn after_a_pass(&mut self, config: &DirectorConfig) -> Option<String> {
        self.passes = self.passes.saturating_add(1);
        let elapsed = self.started.elapsed().as_secs();
        if self.passes >= config.max_iterations {
            return Some(format!("max_iterations reached ({} iterations)", self.passes));
        }
        (elapsed >= config.max_wall_clock_secs).then(|| format!("wall-clock budget exceeded ({elapsed}s)"))
    }
}
