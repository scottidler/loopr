//! The tool call that says who owns the goals, and what code makes of it.

use std::collections::{BTreeMap, BTreeSet};

use serde::Deserialize;
use serde_json::{Value, json};

use llm::ToolSchema;

use crate::frame::Frame;
use crate::owners::{as_ranges, join, not_blank, one_line, read_range};
use crate::tool::{item_numbers, read_with_list};

#[derive(Debug, Deserialize)]
pub(super) struct OwnersReply {
    goals: Vec<GoalEntry>,
}

#[derive(Debug, Deserialize)]
struct GoalEntry {
    goal: String,
    #[serde(default)]
    owners: Vec<OwnerEntry>,
    #[serde(default)]
    reason: Option<String>,
}

#[derive(Debug, Deserialize)]
struct OwnerEntry {
    phase: String,
    /// Numbers and ranges, such as "21-24".
    #[serde(default)]
    items: Vec<String>,
    #[serde(default)]
    part: Option<String>,
}

/// Who owns a goal.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Answer {
    /// By the place of the phase in the doc. Never empty.
    Owned(BTreeMap<usize, Owner>),
    /// Nobody, for this reason.
    Nobody(String),
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(super) struct Owner {
    /// The items of the phase that do something for the goal. Never empty.
    pub items: BTreeSet<usize>,
    /// `None` when no other phase owns the goal.
    pub part: Option<String>,
}

pub(super) fn read_owners_reply(input: &Value) -> Result<OwnersReply, String> {
    read_with_list(input, "goals")
}

/// The answers of a reply that can be used, and what is wrong with the others.
#[derive(Debug, Default)]
pub(super) struct Read {
    pub answers: BTreeMap<usize, Answer>,
    pub faults: Vec<String>,
}

impl OwnersReply {
    /// `asked` are the goals of the prompt. What the reply says about other goals of the doc
    /// counts for nothing, because they have their answer.
    pub fn read(self, frame: &Frame, asked: &BTreeSet<usize>) -> Read {
        let mut read = Read::default();
        let mut entries: BTreeMap<usize, Vec<GoalEntry>> = BTreeMap::new();
        let mut unknown = Vec::new();
        for entry in self.goals {
            let number = entry.goal.trim().trim_matches(['[', ']']).parse();
            match number.ok().filter(|number| frame.goals().contains(number)) {
                Some(number) => entries.entry(number).or_default().push(entry),
                None => unknown.push(format!("{:?}", entry.goal)),
            }
        }
        let mut missing = BTreeSet::new();
        let mut doubled = BTreeSet::new();
        for number in asked {
            match entries.remove(number).unwrap_or_default().pop_only() {
                Ok(Some(entry)) => match answer_of(entry, frame) {
                    Ok(answer) => {
                        read.answers.insert(*number, answer);
                    }
                    Err(why) => read.faults.push(format!("The entry of {number}: {why}.")),
                },
                Ok(None) => {
                    missing.insert(*number);
                }
                Err(()) => {
                    doubled.insert(*number);
                }
            }
        }
        let lists = [
            ("Goals without an entry in `goals`", as_ranges(&missing)),
            ("Goals with more than one entry", as_ranges(&doubled)),
            ("Entries that are no goal of the list", unknown.join(", ")),
        ];
        let lists = lists.into_iter().filter(|(_, goals)| !goals.is_empty());
        read.faults
            .splice(0..0, lists.map(|(what, goals)| format!("{what}: {goals}.")));
        read
    }
}

trait PopOnly<T> {
    /// The one element, none, or an error for several.
    fn pop_only(self) -> Result<Option<T>, ()>;
}

impl<T> PopOnly<T> for Vec<T> {
    fn pop_only(mut self) -> Result<Option<T>, ()> {
        let only = self.pop();
        if self.is_empty() { Ok(only) } else { Err(()) }
    }
}

/// An owner has to name an item of its own phase, or it is none. Whether the item has
/// anything to do with the goal is not checked here.
fn answer_of(entry: GoalEntry, frame: &Frame) -> Result<Answer, String> {
    let phases = &frame.doc().phases;
    let mut owners: BTreeMap<usize, Owner> = BTreeMap::new();
    let mut without_an_item = Vec::new();
    for named in entry.owners {
        let Some(at) = frame.place(&named.phase) else {
            return Err(format!(
                "{:?} is no phase of the doc. Copy the heading as it stands",
                one_line(&named.phase)
            ));
        };
        let ranges = named.items.iter().filter_map(|entry| read_range(entry));
        // Before it is gone through: the end of a range can be any number.
        let numbers = ranges.filter(|range| *range.end() <= frame.items().len()).flatten();
        let is_own = |number: &usize| phases[at].tasks.contains(number) || phases[at].criteria.contains(number);
        let items: BTreeSet<usize> = numbers.filter(is_own).collect();
        if items.is_empty() {
            without_an_item.push(format!("{:?}", phases[at].heading));
            continue;
        }
        let owner = owners.entry(at).or_default();
        owner.items.extend(items);
        let part = named.part.as_deref().and_then(not_blank).map(str::to_string);
        owner.part = owner.part.take().into_iter().chain(part).reduce(join);
    }
    if !without_an_item.is_empty() {
        tracing::debug!(goal = %entry.goal, phases = ?without_an_item, "decomposer: no owner, because it names no item of its own");
    }
    if owners.is_empty() {
        let reason = entry.reason.as_deref().and_then(not_blank);
        return match (reason, without_an_item.is_empty()) {
            (Some(reason), _) => Ok(Answer::Nobody(one_line(reason))),
            (None, true) => Err("it has neither an owner nor a `reason`".to_string()),
            (None, false) => Err(format!(
                "{} names no task and no success criterion of its own in `items`, so nobody owns the goal",
                without_an_item.join(", ")
            )),
        };
    }
    if owners.len() == 1 {
        owners.values_mut().for_each(|owner| owner.part = None);
    } else if let Some((at, _)) = owners.iter().find(|(_, owner)| owner.part.is_none()) {
        return Err(format!(
            "it has several owners, and {:?} does not say its `part`",
            phases[*at].heading
        ));
    }
    Ok(Answer::Owned(owners))
}

/// `headings` are those of the phases of the doc.
pub(crate) fn submit_owners_schema(headings: &[&str]) -> ToolSchema {
    ToolSchema {
        name: "submit_owners".to_string(),
        description: "Submit which phases own each goal and non-goal. Call this exactly once with all of them."
            .to_string(),
        input_schema: json!({
            "type": "object",
            "additionalProperties": false,
            "properties": {
                "goals": {
                    "type": "array",
                    "description": "One entry for each goal and non-goal of the list, in its order",
                    "items": {
                        "type": "object",
                        "additionalProperties": false,
                        "properties": {
                            "goal": {
                                "type": "string",
                                "description": "Its number in the list, such as \"21\""
                            },
                            "needs": {
                                "type": "array",
                                "items": {"type": "string"},
                                "description": "Written before the owners, one entry for each thing: what has to be built, changed, removed or shown until the goal is met, or how a change could break the non-goal"
                            },
                            "owners": {
                                "type": "array",
                                "description": "The phases that own it. Empty when none does",
                                "items": {
                                    "type": "object",
                                    "additionalProperties": false,
                                    "properties": {
                                        "phase": {
                                            "type": "string",
                                            "enum": headings,
                                            "description": "The heading of the phase"
                                        },
                                        "items": item_numbers(),
                                        "part": {
                                            "type": "string",
                                            "description": "One line: what of the goal is done when this phase ends. Empty only when no other phase owns it"
                                        }
                                    },
                                    "required": ["phase", "items", "part"]
                                }
                            },
                            "reason": {
                                "type": "string",
                                "description": "Only without an owner, and empty otherwise. One line: why no phase owns it"
                            }
                        },
                        "required": ["goal", "needs", "owners", "reason"]
                    }
                }
            },
            "required": ["goals"]
        }),
        strict: true,
    }
}
