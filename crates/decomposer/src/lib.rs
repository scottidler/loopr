//! Goal into Plan into Spec into Phase into Work DAG. The middle-end of the pipeline.

mod config;
mod copy;
mod decompose;
mod error;
mod items;
mod owners;
mod prompt;
mod resolve;
mod section;
mod tool;
mod tree;

pub use config::DecomposerConfig;
pub use decompose::{Decomposition, decompose};
pub use error::DecomposerError;
pub use items::{Heading, ItemKind, PlanItem, plan_items};
