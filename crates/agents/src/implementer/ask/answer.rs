//! What the Director says about the files of one request. A reply counts as a whole or not
//! at all, and everything that is wrong with it is said at once.

use context::{AskedFile, one_line};
use domain::{DocSentence, FileAnswer, FileSentence, Work};
use serde::Deserialize;
use serde_json::Value;

use super::super::phase::PhaseContext;
use crate::auditor::{AuditedPlan, is_quote};
use crate::parse::strip_markdown_fences;

/// What the reply is held against.
pub(super) struct Asked<'a> {
    pub(super) phase: &'a PhaseContext,
    pub(super) work: &'a Work,
    pub(super) tasks: &'a [&'a DocSentence],
    pub(super) files: &'a [AskedFile<'a>],
}

/// An answer that may be saved.
#[derive(Debug, PartialEq, Eq)]
pub(super) struct Answer {
    pub(super) answer: FileAnswer,
    pub(super) text: String,
    pub(super) serves: Option<String>,
    pub(super) sentences: Vec<FileSentence>,
    pub(super) against: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Written {
    files: Vec<Value>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Entry {
    path: String,
    answer: FileAnswer,
    text: String,
    #[serde(default)]
    serves: Option<Serves>,
    sentences: Vec<About>,
    against: String,
}

#[derive(Debug, Clone, Copy, Deserialize)]
#[serde(rename_all = "lowercase")]
enum Serves {
    Task(usize),
    Criterion(u32),
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct About {
    number: usize,
    forbids: YesNo,
    why: String,
}

#[derive(Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
enum YesNo {
    Yes,
    No,
}

impl Asked<'_> {
    /// One answer per file, in the order of the request. The error says what is wrong, one
    /// line each.
    pub(super) fn read(&self, reply: &str) -> Result<Vec<Answer>, String> {
        let written: Written = serde_json::from_str(strip_markdown_fences(reply))
            .map_err(|e| format!("- it is not the one JSON object that was asked for: {e}"))?;
        let mut wrong = Vec::new();
        let mut entries: Vec<Entry> = Vec::new();
        for value in written.files {
            let path = value["path"].as_str().unwrap_or("an entry without a path").to_string();
            match serde_json::from_value::<Entry>(value) {
                Ok(entry) if !self.files.iter().any(|file| file.path == entry.path) => {
                    wrong.push(format!("- `{}`: nobody asked for it", one_line(&path)));
                }
                Ok(entry) => entries.push(entry),
                Err(e) => wrong.push(format!("- `{}`: it cannot be read: {e}", one_line(&path))),
            }
        }
        let mut answers = Vec::new();
        for file in self.files {
            let mut about = entries.iter().filter(|entry| entry.path == file.path);
            let checked = match (about.next(), about.next()) {
                (Some(entry), None) => self.check(file, entry),
                (None, _) => Err("there is no answer that can be read".to_string()),
                _ => Err("there is more than one answer".to_string()),
            };
            match checked {
                Ok(answer) => answers.push(answer),
                Err(why) => wrong.push(format!("- `{}`: {why}", one_line(file.path))),
            }
        }
        if wrong.is_empty() { Ok(answers) } else { Err(wrong.join("\n")) }
    }

    fn check(&self, file: &AskedFile<'_>, entry: &Entry) -> Result<Answer, String> {
        let text = entry.text.trim();
        if text.is_empty() {
            return Err("`text` is empty".to_string());
        }
        let sentences = about_the_sentences(file, &entry.sentences)?;
        let against = entry.against.trim();
        if !against.is_empty() && !self.is_in_the_doc(against) {
            return Err(format!(
                "`against` has to be words of the doc, at least four in a row and copied word for word. This is not \
                 in the doc: {against:?}"
            ));
        }
        let mut serves = None;
        if entry.answer == FileAnswer::Allow {
            if let Some(sentence) = sentences.iter().find(|sentence| sentence.forbids) {
                return Err(format!(
                    "sentence [{}] forbids the change, so the answer is `refuse` or `ask`",
                    sentence.number
                ));
            }
            if !against.is_empty() {
                return Err("`against` speaks against the change, so the answer is `refuse` or `ask`".to_string());
            }
            serves = Some(self.served(entry.serves)?);
        }
        Ok(Answer {
            answer: entry.answer,
            text: text.to_string(),
            serves,
            sentences,
            against: (!against.is_empty()).then(|| against.to_string()),
        })
    }

    /// The task or the criterion in words. This phase has to have it.
    fn served(&self, serves: Option<Serves>) -> Result<String, String> {
        match serves {
            None => Err("an `allow` needs `serves`, the task or the criterion of this phase".to_string()),
            Some(Serves::Task(number)) => match self.tasks.iter().find(|task| task.number == number) {
                Some(task) => Ok(format!("task [{number}] {}", task.text)),
                None => Err(format!("this phase has no task {number}")),
            },
            Some(Serves::Criterion(number)) => {
                let mut criteria = self.work.acceptance_criteria.iter();
                match criteria.find(|criterion| criterion.id == number) {
                    Some(criterion) => Ok(format!("criterion {number}: {}", criterion.text)),
                    None => Err(format!("this phase has no criterion {number}")),
                }
            }
        }
    }

    fn is_in_the_doc(&self, quote: &str) -> bool {
        let plan = AuditedPlan {
            text: self.phase.doc.clone(),
            numbered: self.phase.numbered.clone(),
            items: self.phase.sentences.iter().map(|s| s.text.clone()).collect(),
            given_up: Vec::new(),
            dismissed: Vec::new(),
        };
        is_quote(quote, &plan)
    }
}

/// An answer to each goal, non-goal and decision that names `file`. One about another
/// sentence of the list counts too.
fn about_the_sentences(file: &AskedFile<'_>, about: &[About]) -> Result<Vec<FileSentence>, String> {
    let mut answered: Vec<FileSentence> = Vec::new();
    for About { number, forbids, why } in about {
        let Some(sentence) = file.sentences.iter().find(|s| s.number == *number) else {
            return Err(format!(
                "sentence [{number}] is not in the list of this file. Quote it in `against`"
            ));
        };
        if answered.iter().any(|known| known.number == *number) {
            return Err(format!("sentence [{number}] is answered twice"));
        }
        if why.trim().is_empty() {
            return Err(format!("`why` of sentence [{number}] is empty"));
        }
        answered.push(FileSentence {
            number: *number,
            text: sentence.text.clone(),
            forbids: *forbids == YesNo::Yes,
            why: why.trim().to_string(),
        });
    }
    let is_open = |s: &&&DocSentence| s.is_rule && !answered.iter().any(|known| known.number == s.number);
    let open: Vec<String> = file
        .sentences
        .iter()
        .filter(is_open)
        .map(|s| format!("[{}]", s.number))
        .collect();
    if !open.is_empty() {
        return Err(format!("`sentences` has no answer to {}", open.join(", ")));
    }
    Ok(answered)
}

#[cfg(test)]
mod tests;
