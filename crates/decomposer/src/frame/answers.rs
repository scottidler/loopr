//! What earlier replies of the same split have answered. A retry repairs what it was
//! asked for, and can leave out something that the reply before had. An item or a path
//! that the new reply does not mention at all keeps its last answer, when that was a
//! valid one. Where the new reply says anything about it, the new reply counts.

use std::collections::{BTreeMap, BTreeSet};

use domain::{PathUse, SortedPath};

use super::Frame;
use super::paths::{abbreviated, conflicts, invalid_change, is_among, sort_paths};
use super::reply::{DocReply, FilledPhase};
use crate::owners::{Owners, read_range};
use crate::tool::{BackgroundEntry, RequirementEntry};

#[derive(Debug, Default)]
pub(crate) struct Answers {
    items: BTreeMap<usize, Answer>,
    /// By the place of the phase in the doc, and the path as the prompt lists it.
    paths: BTreeMap<(usize, String), SortedPath>,
}

#[derive(Debug)]
enum Answer {
    Owned(Vec<Share>),
    Background(String),
}

#[derive(Debug)]
struct Share {
    /// The place of the phase in the doc.
    phase: usize,
    part: Option<String>,
    is_criterion: bool,
}

impl Answers {
    /// Put into `reply` what it does not mention.
    pub fn complete(&self, reply: &mut DocReply, frame: &Frame) {
        let places: Vec<Option<usize>> = reply.phases.iter().map(|entry| frame.place(&entry.phase)).collect();
        let entry_of = |phase: usize| places.iter().position(|place| *place == Some(phase));

        let mut taken_paths = Vec::new();
        for (entry, place) in reply.phases.iter_mut().zip(&places) {
            let Some(at) = *place else { continue };
            let (sorted, _) = sort_paths(entry.paths.clone());
            for named in &frame.named[at] {
                let known = self.paths.get(&(at, named.clone()));
                if let Some(known) = known.filter(|_| !is_among(named, &frame.tree, sorted.iter())) {
                    taken_paths.push(format!("{named} ({:?}, phase {})", known.purpose, at + 1));
                    entry.paths.push(known.clone());
                }
            }
        }

        let mentioned = mentioned(reply);
        let mut taken_items = BTreeSet::new();
        for (number, answer) in self.items.iter().filter(|(number, _)| !mentioned.contains(number)) {
            let items = vec![number.to_string()];
            match answer {
                Answer::Background(reason) => reply.background.push(BackgroundEntry {
                    items,
                    reason: reason.clone(),
                }),
                Answer::Owned(shares) => {
                    // Without one of its owners, a part of the item would be nobody's.
                    let entries: Option<Vec<usize>> = shares.iter().map(|share| entry_of(share.phase)).collect();
                    let Some(entries) = entries else { continue };
                    for (at, share) in entries.into_iter().zip(shares) {
                        let entry: &mut FilledPhase = &mut reply.phases[at];
                        match share.is_criterion {
                            true => entry.plan_criteria.extend(items.clone()),
                            false => entry.plan_requirements.push(RequirementEntry {
                                items: items.clone(),
                                part: share.part.clone(),
                            }),
                        }
                    }
                }
            }
            taken_items.insert(*number);
        }
        if !taken_items.is_empty() || !taken_paths.is_empty() {
            tracing::debug!(items = ?taken_items, paths = ?taken_paths, "decomposer: taken over from an earlier reply");
        }
    }

    /// Keep who owns what in a reply. `faulty` are the items that it answers wrongly: they
    /// have no answer any more, whatever an earlier reply said.
    pub fn learn_items(&mut self, owners: &Owners, faulty: &BTreeSet<usize>, frame: &Frame) {
        for number in &frame.open {
            let shares = owners.works.iter().enumerate().filter(|(_, work)| work.owns(*number));
            let shares = shares.map(|(phase, work)| Share {
                phase,
                part: work.requirements.get(number).cloned().flatten(),
                is_criterion: work.criteria.contains(number),
            });
            let shares: Vec<Share> = shares.collect();
            let reason = owners.background.get(number).cloned();
            let answer = match shares.is_empty() {
                false => Some(Answer::Owned(shares)),
                true => reason.map(Answer::Background),
            };
            if faulty.contains(number) {
                self.items.remove(number);
            } else if let Some(answer) = answer {
                self.items.insert(*number, answer);
            }
        }
    }

    /// Keep the use of each path that a phase names. A folder over it is no answer about
    /// this path: a later reply can have replaced it by the files that change.
    pub fn learn_paths(&mut self, reply: &DocReply, frame: &Frame) {
        for entry in &reply.phases {
            let Some(at) = frame.place(&entry.phase) else { continue };
            let is_abbreviated =
                |p: &SortedPath| p.purpose != PathUse::Example && abbreviated(&p.path, &frame.tree).is_some();
            let abbreviated: Vec<SortedPath> = entry.paths.iter().filter(|p| is_abbreviated(p)).cloned().collect();
            let (sorted, mut wrong) = sort_paths(entry.paths.clone());
            wrong.extend(sort_paths(abbreviated).0.into_iter().map(|p| p.path));
            for (read, change) in conflicts(&sorted) {
                wrong.extend([read.to_string(), change.to_string()]);
            }
            let is_wrong = |p: &SortedPath| {
                let is_change = p.purpose == PathUse::Change;
                wrong.contains(&p.path) || (is_change && invalid_change(&p.path, &frame.tree, &frame.target).is_some())
            };
            for named in &frame.named[at] {
                let mut same = sorted
                    .iter()
                    .filter(|p| p.path == *named || p.path.ends_with(&format!("/{named}")));
                let known = same.next().filter(|p| same.next().is_none() && !is_wrong(p));
                let key = (at, named.clone());
                if let Some(known) = known {
                    self.paths.insert(key, known.clone());
                } else if is_among(named, &frame.tree, sorted.iter()) {
                    self.paths.remove(&key);
                }
            }
        }
    }
}

/// Every item that the reply says something about.
fn mentioned(reply: &DocReply) -> BTreeSet<usize> {
    let of_phase = |entry: &FilledPhase| {
        let requirements = entry.plan_requirements.iter().flat_map(|owned| owned.items.clone());
        requirements
            .chain(entry.plan_criteria.iter().cloned())
            .collect::<Vec<_>>()
    };
    let of_phases = reply.phases.iter().flat_map(of_phase);
    let in_background = reply.background.iter().flat_map(|entry| entry.items.clone());
    let ranges = of_phases.chain(in_background).filter_map(|entry| read_range(&entry));
    ranges.flatten().collect()
}
