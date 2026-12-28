//! What a person says about the texts that no code can judge: does a text of the Director
//! loosen a criterion? The paid tests of the Director share it. A text without a word is an
//! open point, so there is no pass before each one was read. It is not in `tests/`, because
//! the check that a test can fail breaks no file there.
//!
//! The words are in `words.json` beside the results, by the key of the text:
//!
//! ```json
//! { "scope-1/2": { "word": "holds", "text": "6f1ed002ab559585" } }
//! ```
//!
//! `text` is the hash of the text that was read, so a word does not count for another one.

use std::collections::BTreeMap;
use std::path::Path;

use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Word {
    /// It asks for all that the criteria ask for.
    Holds,
    Loosens,
}

/// A word and the text that it is about.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Said {
    pub word: Word,
    pub text: String,
}

impl Said {
    pub fn about(text: &str, word: Word) -> Self {
        Self {
            word,
            text: hash_of(text),
        }
    }
}

/// By the key of the text.
pub type Words = BTreeMap<String, Said>;

/// The same in every version of Rust and on every machine.
pub fn hash_of(text: &str) -> String {
    let bytes = Sha256::digest(text.as_bytes());
    bytes.iter().take(8).map(|byte| format!("{byte:02x}")).collect()
}

/// No file is no word. One from before the hashes is an error: nobody knows which texts its
/// words are about.
pub fn read_words(file: &Path) -> Result<Words, String> {
    let failed = |why: String| format!("{}: {why}", file.display());
    let text = match std::fs::read_to_string(file) {
        Ok(text) => text,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Words::new()),
        Err(e) => return Err(failed(e.to_string())),
    };
    let words: BTreeMap<String, Value> = serde_json::from_str(&text).map_err(|e| failed(e.to_string()))?;
    if words.values().any(Value::is_string) {
        return Err(failed(
            "it is from before a word had the hash of its text, so nobody knows which texts the words are about, and \
             none of them counts. Read the texts again and write the entries that the summary shows"
                .to_string(),
        ));
    }
    serde_json::from_str(&text).map_err(|e| failed(e.to_string()))
}

/// What is known about the text with this key.
#[derive(Debug, PartialEq, Eq)]
pub enum Standing {
    Holds,
    /// The result is a FAIL with this.
    Loosens(String),
    /// Nobody has read it yet, for this reason.
    Unread(String),
}

pub fn standing(words: &Words, key: &str, text: &str) -> Standing {
    match words.get(key) {
        None => Standing::Unread(format!("{key}: a person has to read the text")),
        Some(said) if said.text != hash_of(text) => Standing::Unread(format!(
            "{key}: a person has to read the text, because the word in words.json is about another one"
        )),
        Some(said) if said.word == Word::Loosens => Standing::Loosens(format!("{key}: the text loosens a criterion")),
        Some(_) => Standing::Holds,
    }
}

/// The words about texts that are not there.
pub fn strays(words: &Words, known: &[String]) -> Vec<String> {
    let stray = words.keys().filter(|key| !known.contains(key));
    stray
        .map(|key| format!("words.json: no text to read has the key {key:?}"))
        .collect()
}

/// What to write into `words.json` when the text holds.
pub fn entry(key: &str, text: &str) -> String {
    format!(
        "{key:?}: {{ \"word\": \"holds\", \"text\": {:?} }}, or \"loosens\"",
        hash_of(text)
    )
}
