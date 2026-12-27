//! A reply can put a goal, a non-goal or a decision in `background` although its reason
//! names the phase that builds it. It goes to that phase, because the implementer of a
//! phase never sees what the phase does not own.
//!
//! A drawing of the proposed solution goes there too: it is never background.
//!
//! Decisions have no other way there. The goals and non-goals get their owners from a call
//! of their own (`crate::goals`), and this counts for them when that call gives none.

use std::collections::{BTreeMap, BTreeSet};

use super::Frame;
use super::named::phases_named;
use super::reply::{DocReply, FilledPhase};
use crate::owners::{is_drawn_design, read_range};
use crate::section::{Section, section_of};
use crate::tool::RequirementEntry;

impl Frame {
    /// The items of `entries` that the model assigns.
    fn open_in<'a>(&'a self, entries: &'a [String]) -> impl Iterator<Item = usize> + 'a {
        let count = self.doc.items.len();
        let ranges = entries.iter().filter_map(|entry| read_range(entry));
        let known = ranges.filter(move |range| *range.end() <= count);
        known.flatten().filter(|number| self.open.contains(number))
    }

    /// Gives each goal, non-goal, decision and drawing in `background` to the phases that its reason
    /// names. A reason about several of them that names several phases does not say which
    /// goes where, so nothing is moved. `kept` is the reply that this one repairs, and has the
    /// phases that this one does not mention.
    pub fn follow_reasons(&self, reply: &mut DocReply, kept: Option<&DocReply>) {
        let owned: BTreeSet<usize> = reply.phases.iter().flat_map(|entry| self.owned_in(entry)).collect();
        let mut moved: BTreeMap<usize, BTreeSet<usize>> = BTreeMap::new();
        for entry in &reply.background {
            let is_rule = |number: &usize| {
                let section = section_of(&self.doc.items[number - 1], &self.doc.items);
                matches!(section, Some((Section::Rules | Section::Decisions, _)))
            };
            let is_drawn = |number: &usize| is_drawn_design(&self.doc.items[number - 1], &self.doc.items);
            let is_free = |number: &usize| (is_rule(number) || is_drawn(number)) && !owned.contains(number);
            let free: BTreeSet<usize> = self.open_in(&entry.items).filter(is_free).collect();
            let phases = phases_named(&entry.reason, &self.doc.phases);
            let known = || reply.phases.iter().chain(kept.iter().flat_map(|kept| &kept.phases));
            let is_filled = |at: &usize| known().any(|entry| self.place(&entry.phase) == Some(*at));
            if phases.is_empty() || (phases.len() > 1 && free.len() > 1) || !phases.iter().all(is_filled) {
                continue;
            }
            for number in free {
                moved.entry(number).or_default().extend(&phases);
            }
        }
        for (number, phases) in &moved {
            for at in phases {
                let heading = &self.doc.phases[*at].heading;
                if !reply.phases.iter().any(|entry| self.place(&entry.phase) == Some(*at)) {
                    reply.phases.push(FilledPhase {
                        phase: heading.clone(),
                        ..Default::default()
                    });
                }
                let entry = reply
                    .phases
                    .iter_mut()
                    .find(|entry| self.place(&entry.phase) == Some(*at));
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
}
