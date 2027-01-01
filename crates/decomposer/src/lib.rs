//! Goal into Plan into Spec into Phase into Work DAG. The middle-end of the pipeline.

pub mod amendment;
mod binding;
mod config;
mod copy;
mod decompose;
mod doc;
mod error;
mod frame;
mod goals;
mod intent;
mod items;
mod label;
mod owners;
mod prompt;
mod resolve;
mod section;
mod tool;
mod tree;

pub use binding::{amended_sentences, binding_sentences, doc_sentences, numbered_plan, sentences_named};
pub use config::DecomposerConfig;
pub use decompose::{Decomposition, decompose};
pub use doc::{DocPhase, OperatorStep, Place, PlanDoc, Refusal, Refused, read_doc};
pub use error::DecomposerError;
pub use intent::intent_of;
pub use items::{Heading, ItemKind, PlanItem, plan_items};
