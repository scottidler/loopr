//! Which phases own a goal of the whole doc, where the reply does not say it well.
//!
//! - It puts a goal in `background`, and the reason names the phase that builds it. The
//!   goal goes to that phase, because its implementer never sees what it does not own.
//! - It gives a goal to some phases, and another one can be about it too. Code cannot know
//!   whether it is, so the model is asked once.

use std::collections::{BTreeMap, BTreeSet};

use domain::scope_allows;

use super::named::{labels, phases_named};
use super::reply::{DocReply, FilledPhase};
use super::{Frame, texts};
use crate::owners::{Owners, as_ranges, read_range};
use crate::section::{Section, section_of};
use crate::tool::{DecomposeChild, RequirementEntry};

/// What a reply says between the lines about who does what.
pub(crate) struct Said {
    /// By the number of an item, the places of the phases that a part or a reason names.
    phases: BTreeMap<usize, BTreeSet<usize>>,
    /// By the place of a phase, the labels in its brief and its parts.
    labels: BTreeMap<usize, BTreeSet<String>>,
}

/// The question about goals that can lack a phase.
pub(crate) struct Question {
    pub text: String,
    pub items: BTreeSet<usize>,
}

impl Frame {
    fn section(&self, number: usize) -> Option<Section> {
        section_of(&self.doc.items[number - 1], &self.doc.items).map(|(section, _)| section)
    }

    /// The items of `entries` that the model assigns.
    fn open_in<'a>(&'a self, entries: &'a [String]) -> impl Iterator<Item = usize> + 'a {
        let count = self.doc.items.len();
        let ranges = entries.iter().filter_map(|entry| read_range(entry));
        let known = ranges.filter(move |range| *range.end() <= count);
        known.flatten().filter(|number| self.open.contains(number))
    }

    /// Gives each goal, non-goal and decision in `background` to the phases that its reason
    /// names. A reason about several of them that names several phases does not say which
    /// goes where, so nothing is moved.
    pub fn follow_reasons(&self, reply: &mut DocReply) {
        let owned: BTreeSet<usize> = reply.phases.iter().flat_map(|entry| self.owned_in(entry)).collect();
        let mut moved: BTreeMap<usize, BTreeSet<usize>> = BTreeMap::new();
        for entry in &reply.background {
            let is_rule = |number: &usize| matches!(self.section(*number), Some(Section::Rules | Section::Decisions));
            let is_free = |number: &usize| is_rule(number) && !owned.contains(number);
            let free: BTreeSet<usize> = self.open_in(&entry.items).filter(is_free).collect();
            let phases = phases_named(&entry.reason, &self.doc.phases);
            let is_filled = |at: &usize| reply.phases.iter().any(|entry| self.place(&entry.phase) == Some(*at));
            if phases.is_empty() || (phases.len() > 1 && free.len() > 1) || !phases.iter().all(is_filled) {
                continue;
            }
            for number in free {
                moved.entry(number).or_default().extend(&phases);
            }
        }
        for (number, phases) in &moved {
            for at in phases {
                let entry = reply
                    .phases
                    .iter_mut()
                    .find(|entry| self.place(&entry.phase) == Some(*at));
                let heading = &self.doc.phases[*at].heading;
                let part = format!("what the tasks and success criteria of {heading:?} do for it");
                entry.into_iter().for_each(|entry| {
                    entry.plan_requirements.push(RequirementEntry {
                        items: vec![number.to_string()],
                        part: (phases.len() > 1).then(|| part.clone()),
                    })
                });
            }
        }
        if !moved.is_empty() {
            tracing::debug!(moved = ?moved, "decomposer: goals of the background given to the phases that the reasons name");
        }
    }

    fn owned_in<'a>(&'a self, entry: &'a FilledPhase) -> impl Iterator<Item = usize> + 'a {
        let requirements = entry
            .plan_requirements
            .iter()
            .flat_map(|owned| self.open_in(&owned.items));
        requirements.chain(self.open_in(&entry.plan_criteria))
    }

    pub fn said(&self, reply: &DocReply) -> Said {
        let mut phases: BTreeMap<usize, BTreeSet<usize>> = BTreeMap::new();
        let mut add = |entries: &[String], text: &str| {
            let named = phases_named(text, &self.doc.phases);
            for number in self.open_in(entries).filter(|_| !named.is_empty()) {
                phases.entry(number).or_default().extend(&named);
            }
        };
        reply
            .background
            .iter()
            .for_each(|entry| add(&entry.items, &entry.reason));
        let mut known: BTreeMap<usize, BTreeSet<String>> = BTreeMap::new();
        for entry in &reply.phases {
            let mut said = labels(&entry.brief);
            for owned in &entry.plan_requirements {
                let part = owned.part.as_deref().unwrap_or_default();
                add(&owned.items, part);
                said.extend(labels(part));
            }
            if let Some(at) = self.place(&entry.phase) {
                known.entry(at).or_default().extend(said);
            }
        }
        Said { phases, labels: known }
    }

    /// Asks about each goal and non-goal that can lack one of its phases, apart from those
    /// in `skip`. The signs, the first that there is:
    ///
    /// - The doc or the reply names another phase for it, or another phase names its label,
    ///   as "(B4)" does for the goal "Fix B1-B6".
    /// - Another phase changes a file that one of its owners changes.
    ///
    /// Decisions are not asked about: one phase builds what they are about. A goal that no
    /// longer fits into `most_bytes` is left out, because the model would not see it.
    pub fn ask_for_other_phases(
        &self,
        owners: &Owners,
        children: &[DecomposeChild],
        said: &Said,
        skip: impl Fn(usize) -> bool,
        most_bytes: usize,
    ) -> Option<Question> {
        let phases = &self.doc.phases;
        let known_labels: Vec<BTreeSet<String>> = phases
            .iter()
            .enumerate()
            .map(|(at, phase)| {
                let of_reply = said.labels.get(&at).into_iter().flatten().cloned();
                texts(phase, &self.doc.items).flat_map(labels).chain(of_reply).collect()
            })
            .collect();
        let mut groups: BTreeMap<(BTreeSet<usize>, BTreeSet<usize>), BTreeSet<usize>> = BTreeMap::new();
        for number in self.open.iter().copied().filter(|number| !skip(*number)) {
            let works = owners.works.iter().enumerate().filter(|(_, work)| work.owns(number));
            let known: BTreeSet<usize> = works.map(|(at, _)| at).collect();
            if known.is_empty() || self.section(number) != Some(Section::Rules) {
                continue;
            }
            let text = &self.doc.items[number - 1].text;
            let own = labels(text);
            let names_it = |at: &usize| !known_labels[*at].is_disjoint(&own);
            let mut linked: BTreeSet<usize> = (0..phases.len()).filter(names_it).collect();
            linked.extend(phases_named(text, phases));
            linked.extend(said.phases.get(&number).into_iter().flatten());
            // When a label says where the goal is, a file that many phases change says less.
            if linked.is_subset(&known) && !(0..phases.len()).any(|at| names_it(&at)) {
                let shares = |at: &usize| {
                    known
                        .iter()
                        .any(|k| shares_a_file(&children[*at].files, &children[*k].files))
                };
                linked.extend((0..children.len()).filter(shares));
            }
            let others: BTreeSet<usize> = linked.difference(&known).copied().collect();
            if !others.is_empty() {
                groups.entry((known, others)).or_default().insert(number);
            }
        }
        let mut question = Question {
            text: QUESTION.to_string(),
            items: BTreeSet::new(),
        };
        for ((known, others), numbers) in groups {
            let (known, others) = (self.names_of(&known), self.names_of(&others));
            let line = format!("\n- {}: only at {known}. Also at {others}?", as_ranges(&numbers));
            if question.text.len() + line.len() <= most_bytes {
                question.text.push_str(&line);
                question.items.extend(numbers);
            }
        }
        (!question.items.is_empty()).then_some(question)
    }

    /// "Phase 2, Phase 5". With another phase of the same number, its whole heading.
    fn names_of(&self, places: &BTreeSet<usize>) -> String {
        let phases = &self.doc.phases;
        let names = places.iter().map(|at| {
            let same = phases.iter().filter(|phase| phase.id() == phases[*at].id()).count();
            match phases[*at].id().filter(|_| same == 1) {
                Some(id) => format!("Phase {id}"),
                None => format!("{:?}", phases[*at].heading),
            }
        });
        names.collect::<Vec<_>>().join(", ")
    }
}

const QUESTION: &str = "Goals and non-goals that can lack one of their phases, to look at once more. A phase that does \
                        something for one of them, or whose changes could break it, owns it too, and then each owner \
                        says its `part`. Where the other phases have nothing to do with it, leave it as it is: then it \
                        is accepted.";

/// Whether two phases may change the same file.
fn shares_a_file(files: &[String], others: &[String]) -> bool {
    files.iter().any(|file| scope_allows(others, file)) || others.iter().any(|file| scope_allows(files, file))
}
