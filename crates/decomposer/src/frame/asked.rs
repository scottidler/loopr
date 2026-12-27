//! What the model was asked about its replies. loopr insists once: a gap that cannot make
//! the build wrong is refused the first time, and recorded when it comes back.

use std::collections::BTreeSet;

#[derive(Debug, Default)]
pub(crate) struct Asked {
    /// Goals, non-goals and decisions in `background`, by their number.
    pub items: BTreeSet<usize>,
    /// Paths without a use, each with the place of its phase in the doc.
    pub paths: BTreeSet<(usize, String)>,
    /// Goals and non-goals that can lack one of their phases, by their number.
    pub shared: BTreeSet<usize>,
}

impl Asked {
    pub fn add(&mut self, more: Self) {
        self.items.extend(more.items);
        self.paths.extend(more.paths);
        self.shared.extend(more.shared);
    }
}
