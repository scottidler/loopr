//! What a prompt may contain. Almost every text in one is foreign: a title from
//! the decomposer, an issue from a review, a path of the target.
//!
//! [`PromptLoader::render`](crate::PromptLoader::render) puts every text on one
//! line, so that no value can open a section of the prompt. A text of several
//! lines has to be a [`Block`], and that says how its lines are kept apart from
//! the prompt. So a new field is safe without a word about it, and also in a copy
//! of a template that a target has.

use serde::Serialize;
use serde_json::Value;

use crate::{dynamic_fence, indented, one_line};

/// Only [`Block`] makes an object with this key. A foreign text is always a JSON
/// string, so it cannot pass for one.
const KEY: &str = "__block";

/// Text of several lines that a prompt can hold as it is.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Block {
    #[serde(rename = "__block")]
    text: String,
}

impl Block {
    /// Foreign text in a code fence that it cannot close.
    pub fn fenced(text: &str) -> Self {
        Self::trusted(dynamic_fence(text))
    }

    /// Foreign text with every line indented.
    pub fn indented(text: &str) -> Self {
        Self::trusted(indented(text))
    }

    /// Foreign text behind a list marker or a label: every line but the first is
    /// indented.
    pub fn hanging(text: &str) -> Self {
        Self::trusted(indented(text.trim()).trim_start().to_string())
    }

    /// Text of loopr itself, in which every foreign part is kept apart already, or
    /// text that is meant to have sections, such as the operator's plan.
    pub fn trusted(text: impl Into<String>) -> Self {
        Self { text: text.into() }
    }

    pub fn as_str(&self) -> &str {
        &self.text
    }
}

/// The context of a template with every text on one line, except the blocks.
pub(crate) fn on_one_line(context: Value) -> Value {
    match context {
        Value::String(text) => Value::String(one_line(&text)),
        Value::Array(items) => Value::Array(items.into_iter().map(on_one_line).collect()),
        Value::Object(mut fields) => match fields.remove(KEY) {
            Some(text) => text,
            None => fields
                .into_iter()
                .map(|(name, value)| (name, on_one_line(value)))
                .collect(),
        },
        other => other,
    }
}

#[cfg(test)]
mod tests;
