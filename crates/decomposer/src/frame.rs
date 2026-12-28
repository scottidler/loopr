//! A planning doc as Works: one per phase, in the order of the doc, each depending
//! on the one before. Code decides all that the doc says. The model fills in the
//! rest: the brief, the use of each path, sharper criteria, and who owns the items
//! that are about the whole doc. The owners of the goals come from `crate::goals`.
//!
//! [`Frame::merge`] puts both together, and `owners` checks the result.

mod asked;
mod named;
mod paths;
mod reasons;
mod repair;
mod reply;

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use domain::{PathUse, SortedPath};

use crate::doc::{DocPhase, PlanDoc};
use crate::items::{ItemKind, PlanItem, number_items};
use crate::label::is_about_the_phase;
use crate::owners::{as_ranges, is_block, one_line, read_range};
use crate::section::{Section, section_of};
use crate::tool::{BackgroundEntry, DecomposeChild, DecomposeResponse, RequirementEntry};

use paths::{
    Tree, abbreviated, conflicts, in_full, invalid_change, is_among, named_paths, paths_to_change, sort_paths,
};
use repair::{OpenPath, Takes};
use reply::FilledPhase;

pub(crate) use asked::Asked;
pub(crate) use repair::Open;
pub(crate) use reply::{DocReply, read_doc_reply, submit_phases_schema};

/// How long the briefs of all phases together may be, so that the reply stays below
/// the default of `llm.max-tokens`, 32,000 tokens. The rest is for thinking and the other fields.
const BRIEFS_MAX_WORDS: usize = 6000;
const BRIEF_MAX_WORDS: usize = 250;
const BRIEF_MIN_WORDS: usize = 40;

/// What code knows about the Works before the model is asked.
#[derive(Debug)]
pub(crate) struct Frame {
    doc: PlanDoc,
    /// Per phase, the paths that its text names.
    named: Vec<Vec<String>>,
    /// Per phase, those of them that a task says to change.
    to_change: Vec<Vec<String>>,
    tree: Tree,
    target: PathBuf,
    /// Items that no Work gets, with the reason.
    background: BTreeMap<usize, String>,
    /// The items about the whole doc. The model assigns them, and no others.
    open: BTreeSet<usize>,
    /// The goals and non-goals among them.
    goals: BTreeSet<usize>,
}

/// The reply of the model in the frame.
#[derive(Debug)]
pub(crate) struct Merged {
    /// One child per phase, in the order of the doc.
    pub response: DecomposeResponse,
    /// Per phase, the paths that the model sorted.
    pub sorted: Vec<Vec<SortedPath>>,
    /// Per phase, the paths that it names and the model did not sort, also when it was
    /// asked for them. Without a use, a path has no permission.
    pub unsorted: Vec<Vec<String>>,
    /// What is wrong with the reply, apart from the owners of the items.
    pub faults: Vec<String>,
    /// The unsorted paths that `faults` asks for.
    pub asks_for: BTreeSet<(usize, String)>,
    /// What a retry may change, apart from the owners of the items.
    pub open: Open,
}

/// What the prompt says about a phase.
#[derive(Debug, serde::Serialize)]
pub(crate) struct PhaseToFill {
    pub heading: String,
    pub paths: String,
}

impl Frame {
    /// `files` are those of `target`.
    pub fn new(doc: PlanDoc, files: &[String], target: &Path) -> Self {
        let tree = Tree::new(files);
        let background = doc.background();
        let is_open = |item: &&PlanItem| {
            !background.contains_key(&item.number) && !doc.phases.iter().any(|phase| phase.holds(item.number))
        };
        let open: BTreeSet<usize> = doc.items.iter().filter(is_open).map(|item| item.number).collect();
        let is_goal = |number: &usize| {
            let section = section_of(&doc.items[number - 1], &doc.items);
            matches!(section, Some((Section::Rules, _)))
        };
        let goals = open.iter().copied().filter(is_goal).collect();
        let phases = doc.phases.iter();
        let named = phases.clone().map(|phase| named_paths(texts(phase, &doc.items), &tree));
        let to_change = phases.map(|phase| {
            let paths = plain_tasks(phase, &doc.items).flat_map(|task| paths_to_change(task, &tree));
            paths.map(str::to_string).collect()
        });
        Self {
            named: named.collect(),
            to_change: to_change.collect(),
            background,
            open,
            goals,
            doc,
            tree,
            target: target.to_path_buf(),
        }
    }

    pub fn items(&self) -> &[PlanItem] {
        &self.doc.items
    }

    pub fn doc(&self) -> &PlanDoc {
        &self.doc
    }

    pub fn open(&self) -> &BTreeSet<usize> {
        &self.open
    }

    /// The goals and non-goals about the whole doc.
    pub fn goals(&self) -> &BTreeSet<usize> {
        &self.goals
    }

    /// The doc with `[N]` in front of the items that the model has to assign. The
    /// others show no number, so that nobody is asked about them.
    pub fn numbered(&self, text: &str) -> String {
        let open = self.doc.items.iter().filter(|item| self.open.contains(&item.number));
        number_items(text, &open.cloned().collect::<Vec<_>>())
    }

    pub fn open_numbers(&self) -> String {
        as_ranges(&self.open)
    }

    pub fn phases_to_fill(&self) -> Vec<PhaseToFill> {
        let phases = self.doc.phases.iter().zip(&self.named);
        let phases = phases.map(|(phase, named)| PhaseToFill {
            heading: phase.heading.clone(),
            paths: named.iter().map(|p| format!("`{p}`")).collect::<Vec<_>>().join(", "),
        });
        phases.collect()
    }

    pub fn brief_max_words(&self) -> usize {
        (BRIEFS_MAX_WORDS / self.doc.phases.len()).clamp(BRIEF_MIN_WORDS, BRIEF_MAX_WORDS)
    }

    pub fn headings(&self) -> Vec<&str> {
        self.doc.phases.iter().map(|phase| phase.heading.as_str()).collect()
    }

    /// The place of the phase with this heading.
    pub fn place(&self, heading: &str) -> Option<usize> {
        let heading = one_line(heading);
        self.doc.phases.iter().position(|phase| phase.heading == heading)
    }

    /// Writes a path in full that `reply` leaves short, when the text of the phase says which
    /// one it is. When the reply has sorted that one too, its use counts.
    pub fn settle_names(&self, reply: &mut DocReply) {
        for entry in &mut reply.phases {
            let Some(at) = self.place(&entry.phase) else { continue };
            let sorted: BTreeSet<String> = entry.paths.iter().map(|path| path.path.clone()).collect();
            entry.paths.retain_mut(|path| {
                let full = in_full(&path.path, &self.named[at], &self.tree);
                let Some(full) = full.filter(|_| path.purpose != PathUse::Example) else {
                    return true;
                };
                path.path = full.to_string();
                !sorted.contains(full)
            });
        }
    }

    /// Put `reply` into the frame. The doc is right wherever both say something:
    /// a phase keeps its heading, its place and its items. `asked` is what earlier replies
    /// were asked.
    pub fn merge(&self, reply: DocReply, asked: &Asked) -> Merged {
        let phases = &self.doc.phases;
        let mut faults = Faults::default();
        let mut open = Open::default();
        let mut filled: Vec<Option<FilledPhase>> = phases.iter().map(|_| None).collect();
        for entry in reply.phases {
            let heading = one_line(&entry.phase);
            match self.place(&heading) {
                None => {
                    open.strangers = true;
                    faults.unknown.push(format!("{heading:?}"));
                }
                Some(at) if filled[at].is_some() => {
                    open.phases.insert(at);
                    faults.doubled.push(format!("{heading:?}"));
                }
                Some(at) => filled[at] = Some(entry),
            }
        }

        let mut children: Vec<DecomposeChild> = Vec::new();
        let mut sorted = Vec::new();
        let mut unsorted = Vec::new();
        let mut asks_for = BTreeSet::new();
        for (at, entry) in filled.into_iter().enumerate() {
            let phase = &phases[at];
            let name = format!("{:?}", phase.heading);
            if entry.is_none() {
                open.phases.insert(at);
                faults.missing.push(name.clone());
            }
            let is_filled = entry.is_some();
            let entry = entry.unwrap_or_default();
            if is_filled && entry.brief.trim().is_empty() {
                open.briefs.insert(at);
                faults.without_brief.push(name.clone());
            }
            let mut asks = |drops: &[&str], takes: Takes| {
                open.paths.push(OpenPath {
                    phase: at,
                    drops: drops.iter().map(ToString::to_string).collect(),
                    takes,
                })
            };
            for path in entry.paths.iter().filter(|p| p.purpose != PathUse::Example) {
                if let Some(why) = abbreviated(&path.path, &self.tree) {
                    faults.paths.push(format!("{name}: {why}"));
                    asks(&[&path.path], Takes::Named(vec![path.path.trim().to_string()]));
                }
            }
            let (paths, unclear) = sort_paths(entry.paths);
            let conflicts = conflicts(&paths);
            for (read, change) in conflicts {
                faults.paths.push(format!(
                    "{name} only reads `{read}`, and `{change}` would allow to change it (name the files that change)"
                ));
                let (folder, read) = (change.to_string(), read.to_string());
                asks(&[change], Takes::Below { folder, read });
            }
            for path in &unclear {
                faults.paths.push(format!("{name} sorts {path:?} in two ways"));
                asks(&[path], Takes::Named(vec![path.clone()]));
            }
            let files: Vec<String> = paths
                .iter()
                .filter(|p| p.purpose == PathUse::Change)
                .map(|p| p.path.clone())
                .collect();
            if is_filled {
                if files.is_empty() {
                    faults.without_files.push(name.clone());
                    asks(&[], Takes::AnyChange);
                }
                for file in &files {
                    if let Some(why) = invalid_change(file, &self.tree, &self.target) {
                        faults.paths.push(format!("{name} may not change {file:?}: {why}"));
                        asks(&[file], Takes::Any);
                    }
                }
                let changed = || paths.iter().filter(|p| p.purpose == PathUse::Change);
                let kept = self.to_change[at].iter();
                let kept = kept.filter(|path| !is_among(path, &self.tree, changed()));
                for path in kept {
                    faults
                        .paths
                        .push(format!("{name} has a task to change `{path}`, and may not change it"));
                    asks(&[path], Takes::ChangeOf(path.clone()));
                }
            }
            let left_out = match is_filled {
                true => self.left_out(at, &paths),
                false => Vec::new(),
            };
            let new = left_out.iter().map(|path| (at, path.clone()));
            let new: Vec<(usize, String)> = new.filter(|path| !asked.paths.contains(path)).collect();
            if !new.is_empty() {
                asks(&[], Takes::Named(new.iter().map(|(_, path)| path.clone()).collect()));
                let new: Vec<String> = new.iter().map(|(_, path)| format!("`{path}`")).collect();
                faults.unsorted.push(format!("{name}: {}", new.join(", ")));
            }
            asks_for.extend(new);
            unsorted.push(left_out);
            sorted.push(paths);

            let requirements = entry.plan_requirements.into_iter().map(|owned| RequirementEntry {
                items: self.keep_open(&owned.items, Some(phase), &mut faults),
                part: owned.part,
            });
            let requirements: Vec<RequirementEntry> = requirements.collect();
            let criteria = self.keep_open(&entry.plan_criteria, Some(phase), &mut faults);
            let mut acceptance_criteria = entry.acceptance_criteria;
            // A goal is a requirement, wherever the reply lists it.
            let of_doc = numbers_in(&criteria).filter(|number| !self.goals.contains(number));
            let numbers = phase.criteria.iter().copied().chain(of_doc);
            acceptance_criteria.extend(numbers.filter_map(|number| self.pointer_to_a_block(number)));
            children.push(DecomposeChild {
                title: phase.heading.clone(),
                content: format!("{}\n\n{}", self.place_of(at), entry.brief.trim()),
                dependencies: phases[..at].last().map(|p| p.heading.clone()).into_iter().collect(),
                acceptance_criteria,
                files,
                plan_requirements: [RequirementEntry {
                    items: as_entries(&phase.tasks),
                    part: None,
                }]
                .into_iter()
                .chain(requirements)
                .collect(),
                plan_criteria: [as_entries(&phase.criteria), criteria].concat(),
            });
        }

        let decided = self.background.iter().map(|(number, reason)| BackgroundEntry {
            items: vec![number.to_string()],
            reason: reason.clone(),
        });
        let mut background: Vec<BackgroundEntry> = decided.collect();
        for entry in reply.background {
            background.push(BackgroundEntry {
                items: self.keep_open(&entry.items, None, &mut faults),
                reason: entry.reason,
            });
        }
        open.moved = faults.moved.clone();
        Merged {
            response: DecomposeResponse { children, background },
            sorted,
            unsorted,
            faults: faults.into_texts(),
            asks_for,
            open,
        }
    }

    /// The paths that the phase names and `sorted` does not have. One that a task says to
    /// change is not among them: that is a fault of its own, however often it comes back.
    fn left_out(&self, at: usize, sorted: &[SortedPath]) -> Vec<String> {
        let bare = |path: &str| path.trim_end_matches('/').to_string();
        let has_to_change = |named: &str| self.to_change[at].iter().any(|path| bare(path) == bare(named));
        let named = self.named[at].iter();
        let left_out = named.filter(|path| !has_to_change(path) && !is_among(path, &self.tree, sorted.iter()));
        left_out.cloned().collect()
    }

    /// `entries` without the items that the model does not assign. An item of another
    /// phase, or of any phase in `background`, is a fault. One of `phase` itself has
    /// its owner, and the background of the doc stays where it is: a range over
    /// several items can have such ones in the middle. What is no range of the doc
    /// stays in, and `owners` names it.
    fn keep_open(&self, entries: &[String], phase: Option<&DocPhase>, faults: &mut Faults) -> Vec<String> {
        let mut kept = Vec::new();
        for entry in entries {
            let count = self.doc.items.len();
            let Some(range) = read_range(entry).filter(|r| *r.start() > 0 && *r.end() <= count) else {
                kept.push(entry.clone());
                continue;
            };
            for number in range {
                if self.open.contains(&number) {
                    kept.push(number.to_string());
                } else if !self.background.contains_key(&number) && !phase.is_some_and(|p| p.holds(number)) {
                    faults.moved.insert(number);
                }
            }
        }
        kept
    }

    /// A criterion has one line, and a table would lose its shape. So the block itself
    /// goes into the brief, and this makes the Work answer for it.
    fn pointer_to_a_block(&self, number: usize) -> Option<String> {
        let item = self
            .doc
            .items
            .get(number.checked_sub(1)?)
            .filter(|item| is_block(item))?;
        let name = match item.kind {
            ItemKind::Table => "table",
            ItemKind::Quote => "quote",
            _ => "block",
        };
        Some(format!(
            "Everything holds that the {name} [{number}] under \"From the Plan\" in the Brief says, line by line"
        ))
    }

    /// Where the phase stands among the others. Without it, a Reviewer of Phase 1
    /// could ask for what Phase 4 builds.
    fn place_of(&self, at: usize) -> String {
        let phases = &self.doc.phases;
        let names = |phases: &[DocPhase]| {
            let names = phases.iter().map(|p| format!("- {}", p.heading));
            names.collect::<Vec<_>>().join("\n")
        };
        let mut text = format!(
            "This Work is phase {} of {} of a planning doc. The phases are built one after the other.",
            at + 1,
            phases.len()
        );
        if at > 0 {
            text.push_str(&format!("\n\nMerged before it:\n\n{}", names(&phases[..at])));
        }
        if at + 1 < phases.len() {
            let later = names(&phases[at + 1..]);
            text.push_str(&format!("\n\nBuilt after it, and no job of this Work:\n\n{later}"));
        }
        text
    }
}

/// The heading of `phase`, its tasks and its criteria with what stands above them. A fence
/// can hold a tree of files or the output of a command.
fn texts<'a>(phase: &'a DocPhase, items: &'a [PlanItem]) -> impl Iterator<Item = &'a str> {
    let numbers = phase.tasks.iter().chain(&phase.criteria);
    let items = numbers.map(|number| &items[number - 1]);
    let items = items.filter(|item| item.kind != ItemKind::Fence).flat_map(|item| {
        let headings = item.headings.iter().map(|h| &h.text);
        let below = headings
            .skip_while(|heading| one_line(heading) != phase.heading)
            .skip(1);
        below.chain(&item.context).chain([&item.text])
    });
    [&phase.heading].into_iter().chain(items).map(String::as_str)
}

/// The tasks that stand right below the heading of `phase`. Under a lead-in or a heading
/// of its own, the same words can say the opposite.
fn plain_tasks<'a>(phase: &'a DocPhase, items: &'a [PlanItem]) -> impl Iterator<Item = &'a str> {
    let tasks = phase.tasks.iter().map(|number| &items[number - 1]);
    let tasks = tasks.filter(|item| {
        let is_right_below = item.headings.last().is_some_and(|h| one_line(&h.text) == phase.heading);
        is_right_below && item.context.iter().all(|text| text.lines().all(is_about_the_phase))
    });
    tasks.map(|item| item.text.as_str())
}

fn as_entries(numbers: &[usize]) -> Vec<String> {
    numbers.iter().map(ToString::to_string).collect()
}

fn numbers_in(entries: &[String]) -> impl Iterator<Item = usize> {
    entries.iter().filter_map(|entry| entry.parse().ok())
}

/// What is wrong with a reply, by kind, so that the whole of it fits into the retry.
#[derive(Default)]
struct Faults {
    missing: Vec<String>,
    unknown: Vec<String>,
    doubled: Vec<String>,
    without_brief: Vec<String>,
    without_files: Vec<String>,
    moved: BTreeSet<usize>,
    paths: Vec<String>,
    unsorted: Vec<String>,
}

impl Faults {
    fn into_texts(self) -> Vec<String> {
        let mut texts = Vec::new();
        let mut add = |names: Vec<String>, separator: &str, text: &str| {
            if !names.is_empty() {
                texts.push(format!("{text}: {}.", names.join(separator)));
            }
        };
        add(self.missing, ", ", "Phases of the doc without an entry in `phases`");
        add(
            self.unknown,
            ", ",
            "Entries in `phases` that are no phase of the doc. Copy each heading as it stands, and add none",
        );
        add(self.doubled, ", ", "Phases with more than one entry");
        add(
            (!self.moved.is_empty())
                .then(|| as_ranges(&self.moved))
                .into_iter()
                .collect(),
            "",
            "Items of a phase that the reply gives to another phase or to `background`. Each phase keeps its own items, \
             and you assign only the items with a number in front",
        );
        add(self.without_brief, ", ", "Phases with a blank `brief`");
        add(
            self.without_files,
            ", ",
            "Phases without a path to change. List every file that the phase creates, changes or deletes",
        );
        add(self.paths, "; ", "Paths that cannot stay as they are");
        add(
            self.unsorted,
            "; ",
            "Paths that a phase names and the reply does not sort. One that the text only mentions is an `example`, \
             written as the doc has it",
        );
        texts
    }
}

#[cfg(test)]
mod tests;
