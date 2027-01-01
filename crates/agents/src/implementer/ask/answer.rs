//! What the Director says about the files of one request. A reply counts as a whole or not
//! at all, and everything that is wrong with it is said at once.

use context::{AskedFile, one_line};
use domain::{DocSentence, FileAnswer, FileSentence, Work};
use serde::Deserialize;
use serde::de::DeserializeOwned;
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

/// The answer about one file. A field that is not there or cannot be read is `None`, and
/// `wrong` says so: the others are checked all the same.
struct Entry {
    path: String,
    answer: Option<FileAnswer>,
    text: Option<String>,
    /// `Some(None)` when it names nothing.
    serves: Option<Option<Serves>>,
    sentences: Option<Vec<About>>,
    against: Option<String>,
    wrong: Vec<String>,
}

impl Entry {
    const FIELDS: [&str; 6] = ["path", "answer", "text", "serves", "sentences", "against"];

    fn read(mut value: Value) -> Self {
        let mut wrong = Vec::new();
        for name in value.as_object().into_iter().flat_map(|fields| fields.keys()) {
            if !Self::FIELDS.contains(&name.as_str()) {
                wrong.push(format!("it cannot be read: unknown field `{}`", one_line(name)));
            }
        }
        // It may be left out.
        let serves = value.get_mut("serves").map(Value::take).unwrap_or_default();
        Self {
            path: value["path"].as_str().unwrap_or("an entry without a path").to_string(),
            answer: field(&mut value, "answer", &mut wrong),
            text: field(&mut value, "text", &mut wrong),
            serves: read_as(serves, "serves", &mut wrong),
            sentences: field(&mut value, "sentences", &mut wrong),
            against: field(&mut value, "against", &mut wrong),
            wrong,
        }
    }
}

fn field<T: DeserializeOwned>(entry: &mut Value, name: &str, wrong: &mut Vec<String>) -> Option<T> {
    match entry.get_mut(name) {
        Some(value) => read_as(value.take(), name, wrong),
        None => {
            wrong.push(format!("it cannot be read: missing field `{name}`"));
            None
        }
    }
}

fn read_as<T: DeserializeOwned>(value: Value, name: &str, wrong: &mut Vec<String>) -> Option<T> {
    let read = serde_json::from_value(value);
    read.map_err(|e| wrong.push(format!("it cannot be read: `{name}`: {e}")))
        .ok()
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
        for entry in written.files.into_iter().map(Entry::read) {
            if self.files.iter().any(|file| file.path == entry.path) {
                entries.push(entry);
            } else {
                wrong.push(format!("- `{}`: nobody asked for it", one_line(&entry.path)));
            }
        }
        let mut answers = Vec::new();
        for file in self.files {
            let mut about = entries.iter().filter(|entry| entry.path == file.path);
            let checked = match (about.next(), about.next()) {
                (Some(entry), None) => self.check(file, entry),
                (None, _) => Err(vec!["there is no answer".to_string()]),
                _ => Err(vec!["there is more than one answer".to_string()]),
            };
            match checked {
                Ok(answer) => answers.push(answer),
                Err(faults) => {
                    let line = |why| format!("- `{}`: {why}", one_line(file.path));
                    wrong.extend(faults.into_iter().map(line));
                }
            }
        }
        if wrong.is_empty() { Ok(answers) } else { Err(wrong.join("\n")) }
    }

    /// The error has everything that is wrong with the entry, because the next reply is one
    /// of few.
    fn check(&self, file: &AskedFile<'_>, entry: &Entry) -> Result<Answer, Vec<String>> {
        let mut wrong = entry.wrong.clone();
        let text = entry.text.as_deref().map(str::trim);
        if text == Some("") {
            wrong.push("`text` is empty".to_string());
        }
        let mut sentences = Vec::new();
        if let Some(about) = &entry.sentences {
            sentences = about_the_sentences(file, about, &mut wrong);
        }
        let against = entry.against.as_deref().unwrap_or_default().trim();
        if !against.is_empty() && !self.is_in_the_doc(against) {
            wrong.push(format!(
                "`against` has to be words of the planning doc, at least four in a row and copied word for word. The \
                 Brief is no part of the doc. This is not in the doc: {against:?}"
            ));
        }
        let mut serves = None;
        if entry.answer == Some(FileAnswer::Allow) {
            for sentence in sentences.iter().filter(|sentence| sentence.forbids) {
                wrong.push(format!(
                    "sentence [{}] forbids the change, so the answer is `refuse` or `ask`",
                    sentence.number
                ));
            }
            if !against.is_empty() {
                wrong.push("`against` speaks against the change, so the answer is `refuse` or `ask`".to_string());
            }
            match entry.serves.map(|serves| self.served(serves)) {
                Some(Ok(served)) => serves = Some(served),
                Some(Err(why)) => wrong.push(why),
                None => {}
            }
        }
        let (Some(answer), Some(text), true) = (entry.answer, text, wrong.is_empty()) else {
            return Err(wrong);
        };
        Ok(Answer {
            answer,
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
            // Only a quote is looked up here, and no finding is read.
            intent: Vec::new(),
            intent_items: Default::default(),
            from_doc: true,
            given_up: Vec::new(),
            dismissed: Vec::new(),
        };
        is_quote(quote, &plan)
    }
}

/// An answer to each goal, non-goal and decision that names `file`. One about another
/// sentence of the list counts too.
fn about_the_sentences(file: &AskedFile<'_>, about: &[About], wrong: &mut Vec<String>) -> Vec<FileSentence> {
    let mut answered = Vec::<FileSentence>::new();
    for About { number, forbids, why } in about {
        let Some(sentence) = file.sentences.iter().find(|s| s.number == *number) else {
            wrong.push(format!(
                "sentence [{number}] is not in the list of this file. When it speaks against the change, quote it in \
                 `against`. Else leave it out"
            ));
            continue;
        };
        if answered.iter().any(|known| known.number == *number) {
            wrong.push(format!("sentence [{number}] is answered twice"));
        }
        if why.trim().is_empty() {
            wrong.push(format!("`why` of sentence [{number}] is empty"));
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
        wrong.push(format!("`sentences` has no answer to {}", open.join(", ")));
    }
    answered
}

#[cfg(test)]
mod tests;
