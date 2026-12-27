//! A retry repairs a reply about the phases, and does not replace it. Each fault says what
//! of the reply it leaves open: a phase, a path or an item. Only that is taken out of the
//! next reply. What was right stays as it is, whatever the next one says about it.

use std::collections::BTreeSet;

use domain::{PathUse, SortedPath, scope_allows};

use super::Frame;
use super::paths::{Tree, bare, is_among};
use super::reply::{DocReply, FilledPhase};
use crate::owners::{one_line, read_range};
use crate::tool::{BackgroundEntry, RequirementEntry};

/// What the faults of a reply leave open. A phase is its place in the doc.
#[derive(Debug, Default)]
pub(crate) struct Open {
    /// Phases without an entry, or with several.
    pub(super) phases: BTreeSet<usize>,
    pub(super) briefs: BTreeSet<usize>,
    pub(super) paths: Vec<OpenPath>,
    /// Items about the whole doc, without a usable answer.
    pub items: BTreeSet<usize>,
    /// Items of a phase that the reply gave to somebody else. They are withdrawn by silence.
    pub(super) moved: BTreeSet<usize>,
    /// Entries that are no phase of the doc. The same.
    pub(super) strangers: bool,
}

impl Open {
    pub fn asks_for_briefs(&self) -> BTreeSet<usize> {
        self.phases.union(&self.briefs).copied().collect()
    }

    pub fn asks_for_paths(&self) -> BTreeSet<usize> {
        let of_paths = self.paths.iter().map(|fault| fault.phase);
        self.phases.iter().copied().chain(of_paths).collect()
    }
}

#[derive(Debug)]
pub(super) struct OpenPath {
    pub phase: usize,
    /// The paths of the reply that are at fault.
    pub drops: Vec<String>,
    pub takes: Takes,
}

/// Which paths are an answer to a fault.
#[derive(Debug)]
pub(super) enum Takes {
    Any,
    /// The use of one of these names, as the doc or the reply has them.
    Named(Vec<String>),
    /// What changes in `folder`, instead of all of it. `read` is what must not change there.
    Below {
        folder: String,
        read: String,
    },
    AnyChange,
    ChangeOf(String),
}

impl Takes {
    fn fits(&self, path: &SortedPath, tree: &Tree) -> bool {
        let is_change = path.purpose == PathUse::Change;
        let is_named = |name: &str| is_among(name, tree, [path].into_iter());
        match self {
            Self::Any => true,
            // A folder would allow more than was asked about.
            Self::Named(names) => names
                .iter()
                .any(|name| is_named(name) && !(is_change && path.path.ends_with('/') && !name.ends_with('/'))),
            Self::Below { folder, .. } => scope_allows(std::slice::from_ref(folder), bare(&path.path)),
            Self::AnyChange => is_change,
            Self::ChangeOf(name) => is_change && is_named(name),
        }
    }

    /// Whether the answer can give another use to a path that the reply has sorted.
    fn replaces(&self, path: &str) -> bool {
        match self {
            Self::AnyChange => true,
            Self::Below { read, .. } => read == path,
            Self::Any | Self::Named(_) | Self::ChangeOf(_) => false,
        }
    }
}

impl Frame {
    /// `reply` with the answers of `answer` to what is `open` in it.
    pub fn repair(&self, reply: DocReply, answer: &DocReply, open: &Open) -> DocReply {
        let mut reply = self.without_what_is_no_answer(reply, open);
        let entries_of = |at: usize| {
            let entries = answer.phases.iter();
            entries.filter(move |entry| self.place(&entry.phase) == Some(at))
        };
        for at in &open.phases {
            let new: Vec<FilledPhase> = entries_of(*at)
                .map(|entry| FilledPhase {
                    plan_requirements: Vec::new(),
                    plan_criteria: Vec::new(),
                    ..entry.clone()
                })
                .collect();
            if !new.is_empty() {
                self.replace(&mut reply, *at, new);
            }
        }
        for entry in &mut reply.phases {
            let Some(at) = self.place(&entry.phase) else { continue };
            if open.briefs.contains(&at) {
                let brief = entries_of(at)
                    .map(|new| &new.brief)
                    .find(|brief| !brief.trim().is_empty());
                entry.brief = brief.cloned().unwrap_or_default();
            }
            let faults: Vec<&OpenPath> = open.paths.iter().filter(|fault| fault.phase == at).collect();
            let paths = entries_of(at).flat_map(|new| &new.paths).collect();
            repair_paths(&mut entry.paths, &faults, paths, &self.tree);
        }
        for number in &open.items {
            self.assign_again(&mut reply, *number, answer);
        }
        // A retry that makes the same mistake again is refused for it again.
        for number in &open.moved {
            let shares = self.shares(answer, *number);
            let shares = shares
                .into_iter()
                .filter(|(at, ..)| !self.doc.phases[*at].holds(*number));
            give(self, &mut reply, *number, shares.collect());
            reply.background.extend(in_background(answer, *number));
        }
        if open.strangers {
            let strangers = answer.phases.iter().filter(|entry| self.place(&entry.phase).is_none());
            reply.phases.extend(strangers.cloned());
        }
        reply
    }

    /// Each item stands for itself, and what no fault has to be repeated for is gone.
    fn without_what_is_no_answer(&self, mut reply: DocReply, open: &Open) -> DocReply {
        let single = |entries: &[String]| -> Vec<String> {
            let ranges = entries.iter().filter_map(|entry| read_range(entry));
            let known = ranges.flat_map(|range| *range.start()..=(*range.end()).min(self.doc.items.len()));
            let known = known.filter(|number| *number > 0 && !open.moved.contains(number));
            known.map(|number| number.to_string()).collect()
        };
        reply.phases.retain(|entry| self.place(&entry.phase).is_some());
        for entry in &mut reply.phases {
            entry.plan_criteria = single(&entry.plan_criteria);
            for owned in &mut entry.plan_requirements {
                owned.items = single(&owned.items);
            }
        }
        for entry in &mut reply.background {
            entry.items = single(&entry.items);
        }
        reply
    }

    /// The phase keeps its items: they are asked about one by one.
    fn replace(&self, reply: &mut DocReply, at: usize, mut new: Vec<FilledPhase>) {
        let is_old = |entry: &FilledPhase| self.place(&entry.phase) == Some(at);
        let (old, others): (Vec<_>, Vec<_>) = std::mem::take(&mut reply.phases).into_iter().partition(is_old);
        for entry in old {
            new[0].plan_requirements.extend(entry.plan_requirements);
            new[0].plan_criteria.extend(entry.plan_criteria);
        }
        reply.phases = others;
        reply.phases.extend(new);
    }

    /// An answer about an item replaces all that the reply says about it. Without one it
    /// stays as it is, and so does its fault.
    fn assign_again(&self, reply: &mut DocReply, number: usize, answer: &DocReply) {
        let shares = self.shares(answer, number);
        let background = in_background(answer, number);
        let is_filled = |at: usize| reply.phases.iter().any(|entry| self.place(&entry.phase) == Some(at));
        if (shares.is_empty() && background.is_empty()) || !shares.iter().all(|(at, ..)| is_filled(*at)) {
            tracing::debug!(item = number, "decomposer: a retry does not answer for an item");
            return;
        }
        let text = number.to_string();
        for entry in &mut reply.phases {
            entry.plan_criteria.retain(|known| *known != text);
            for owned in &mut entry.plan_requirements {
                owned.items.retain(|known| *known != text);
            }
        }
        for entry in &mut reply.background {
            entry.items.retain(|known| *known != text);
        }
        give(self, reply, number, shares);
        reply.background.extend(background);
    }

    /// Who owns `number` in `reply`: the phase, whether as a criterion, and the part.
    fn shares(&self, reply: &DocReply, number: usize) -> Vec<(usize, bool, Option<String>)> {
        let mut shares = Vec::new();
        for entry in &reply.phases {
            let Some(at) = self.place(&entry.phase) else { continue };
            let owned = entry
                .plan_requirements
                .iter()
                .filter(|owned| names(&owned.items, number));
            shares.extend(owned.map(|owned| (at, false, owned.part.clone())));
            if names(&entry.plan_criteria, number) {
                shares.push((at, true, None));
            }
        }
        shares
    }

    /// The headings of these phases, for a prompt.
    pub fn named(&self, phases: BTreeSet<usize>) -> String {
        let headings = phases.iter().map(|at| format!("{:?}", self.doc.phases[*at].heading));
        let headings: Vec<String> = headings.collect();
        match headings.is_empty() {
            true => "no phase".to_string(),
            false => headings.join(", "),
        }
    }

    /// What `reply` says about the things that are `open`, for the model that repairs it.
    pub fn kept(&self, reply: &DocReply, open: &Open) -> String {
        let mut lines = Vec::new();
        for (at, phase) in self.doc.phases.iter().enumerate() {
            let is_open = open.briefs.contains(&at) || open.paths.iter().any(|fault| fault.phase == at);
            let Some(entry) = reply.phases.iter().find(|entry| self.place(&entry.phase) == Some(at)) else {
                continue;
            };
            if is_open && !open.phases.contains(&at) {
                let uses = [
                    ("change", PathUse::Change),
                    ("read", PathUse::Read),
                    ("example", PathUse::Example),
                ];
                let uses = uses.map(|(name, purpose)| {
                    let paths = entry.paths.iter().filter(|path| path.purpose == purpose);
                    let paths: Vec<String> = paths.map(|path| format!("`{}`", path.path)).collect();
                    (!paths.is_empty()).then(|| format!("{name} {}", paths.join(", ")))
                });
                let uses: Vec<String> = uses.into_iter().flatten().collect();
                let uses = if uses.is_empty() { "no path".to_string() } else { uses.join("; ") };
                lines.push(format!("- {}: {uses}", phase.heading));
            }
        }
        for number in &open.items {
            let shares = self.shares(reply, *number).into_iter();
            let shares = shares.map(|(at, _, part)| {
                let part = part.map_or("without a part".to_string(), |part| {
                    format!("part: {}", one_line(&part))
                });
                format!("{} ({part})", self.doc.phases[at].heading)
            });
            let background = in_background(reply, *number).into_iter();
            let background = background.map(|entry| format!("background ({})", one_line(&entry.reason)));
            let said: Vec<String> = shares.chain(background).collect();
            if !said.is_empty() {
                lines.push(format!("- [{number}]: {}", said.join("; ")));
            }
        }
        lines.join("\n")
    }
}

fn names(entries: &[String], number: usize) -> bool {
    let mut ranges = entries.iter().filter_map(|entry| read_range(entry));
    ranges.any(|range| range.contains(&number))
}

fn in_background(reply: &DocReply, number: usize) -> Vec<BackgroundEntry> {
    let entries = reply.background.iter().filter(|entry| names(&entry.items, number));
    let entries = entries.map(|entry| BackgroundEntry {
        items: vec![number.to_string()],
        reason: entry.reason.clone(),
    });
    entries.collect()
}

fn give(frame: &Frame, reply: &mut DocReply, number: usize, shares: Vec<(usize, bool, Option<String>)>) {
    let items = vec![number.to_string()];
    for (at, is_criterion, part) in shares {
        let mut entries = reply.phases.iter_mut();
        let Some(entry) = entries.find(|entry| frame.place(&entry.phase) == Some(at)) else {
            continue;
        };
        match is_criterion {
            true => entry.plan_criteria.extend(items.clone()),
            false => entry.plan_requirements.push(RequirementEntry {
                items: items.clone(),
                part,
            }),
        }
    }
}

/// Puts those of the `new` paths that answer one of the `faults` into `paths`. A path that
/// no fault is about keeps its use. One that is at fault goes, also without an answer: without
/// it the phase has no permission, and that cannot make the build wrong.
fn repair_paths(paths: &mut Vec<SortedPath>, faults: &[&OpenPath], new: Vec<&SortedPath>, tree: &Tree) {
    let is_in = |names: &[String], path: &SortedPath| names.iter().any(|name| bare(name) == bare(&path.path));
    let is_kept = |path: &SortedPath| {
        let mut kept = paths
            .iter()
            .filter(|known| !faults.iter().any(|fault| is_in(&fault.drops, known)));
        kept.any(|known| bare(&known.path) == bare(&path.path))
    };
    let mut goes: Vec<String> = Vec::new();
    let mut comes: Vec<SortedPath> = Vec::new();
    for fault in faults {
        let is_answer = |path: &&&SortedPath| {
            fault.takes.fits(path, tree) && (!is_kept(path) || fault.takes.replaces(bare(&path.path)))
        };
        let answers: Vec<&SortedPath> = new.iter().filter(is_answer).copied().collect();
        goes.extend(fault.drops.iter().cloned());
        goes.extend(answers.iter().map(|path| path.path.clone()));
        for path in answers {
            if !comes.contains(path) {
                comes.push(path.clone());
            }
        }
    }
    paths.retain(|path| !is_in(&goes, path));
    paths.extend(comes);
}
