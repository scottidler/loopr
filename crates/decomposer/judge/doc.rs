//! Judges the Works that a model made of a planning doc: the files that each may change,
//! and who owns the shared goals. `judge/doc/known.rs` has what is expected,
//! `judge/doc/tries.rs` runs and saves the tries, `judge/doc/verdict.rs` has the pass
//! condition, and `judge/doc/report.rs` says all of it to a person.
//! `judge/doc/others.rs` tries docs without a list. `tests/live_plan_doc.rs` is the only user. It is not in `tests/`, because
//! the check that a test can fail breaks no file there.

use std::collections::BTreeSet;

use decomposer::{PlanItem, binding_sentences, plan_items, read_doc};
use domain::{BackgroundItem, SentenceKind, Work, scope_allows};
use serde::{Deserialize, Serialize};

use self::known::{Case, OneOf, Phase};

#[path = "doc/known.rs"]
pub mod known;
#[path = "doc/others.rs"]
pub mod others;
#[path = "doc/report.rs"]
pub mod report;
#[path = "doc/tries.rs"]
pub mod tries;
#[path = "doc/verdict.rs"]
pub mod verdict;

/// What `decompose` returned.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Made {
    pub works: Vec<Work>,
    pub background: Vec<BackgroundItem>,
    /// `Decomposition::unproven_owners`.
    #[serde(default)]
    pub unproven_owners: Option<String>,
}

/// Each entry is one line for a person. The first three lists fail a try, the others are
/// only reported.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Score {
    pub without_work: Vec<String>,
    pub shared_goals: Vec<String>,
    /// Non-goals that a Work does not tell its phase. Every phase has to keep all of them.
    pub untold_non_goals: Vec<String>,
    /// The expected files that a phase may not change. It can ask the Director for them.
    pub not_allowed: Vec<String>,
    /// How many of them each phase lacks, in the order of the doc. No phase with none.
    pub missing_files: Vec<(&'static str, usize)>,
    /// A file that the doc names only to be read or kept.
    pub should_stay: Vec<String>,
    /// Goals that one phase meets, and who reports on a non-goal.
    pub other_goals: Vec<String>,
    /// What the phase took when it was built by hand, beside the expected files.
    pub also_built: Vec<String>,
    pub open: OpenPoints,
}

/// What a reply left open and the product took all the same. A person looks at it.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct OpenPoints {
    /// Goals, non-goals and decisions that no Work owns.
    pub goals: Vec<String>,
    /// Acceptance criteria of the whole doc.
    pub criteria: Vec<String>,
    /// Paths that a phase names and nobody sorted.
    pub paths: Vec<String>,
}

impl OpenPoints {
    pub fn lists(self) -> Vec<(&'static str, Vec<String>)> {
        vec![
            ("goals, non-goals and decisions that no Work owns", self.goals),
            ("acceptance criteria that no Work checks", self.criteria),
            ("paths that were not sorted", self.paths),
        ]
    }
}

pub fn open_points(doc: &str, made: &Made) -> OpenPoints {
    let sentences = binding_sentences(doc, &made.works);
    let mut points = OpenPoints::default();
    for item in made.background.iter().filter(|item| item.checked_by_no_work) {
        let is_rule = sentences
            .iter()
            .any(|s| s.number == item.number && matches!(s.kind, SentenceKind::Rule | SentenceKind::Decision));
        let list = if is_rule { &mut points.goals } else { &mut points.criteria };
        let heading = item.headings.last().map(|h| format!("{h}: ")).unwrap_or_default();
        list.push(format!("[{}] {heading}{} ({})", item.number, item.text, item.reason));
    }
    for work in &made.works {
        let paths = work.unsorted_paths.iter();
        points.paths.extend(paths.map(|path| format!("{}: {path}", work.title)));
    }
    points
}

impl Score {
    pub fn failures(&self) -> Vec<String> {
        [&self.without_work[..], &self.shared_goals, &self.untold_non_goals].concat()
    }
}

/// Whether a Work with these `files` can do a job that one of several files can do.
/// `known` are the files of the target.
fn allows_one_of(files: &[String], one: &OneOf, known: &BTreeSet<&str>) -> bool {
    // A file has nothing in it.
    let is_possible = |path: &str| {
        let mut above = path.char_indices().filter(|(_, c)| *c == '/');
        !above.any(|(at, _)| known.contains(&path[..at]))
    };
    let is_new = |entry: &String, folder: &str, ending: &str| {
        entry.starts_with(folder) && entry.ends_with(ending) && !known.contains(entry.as_str()) && is_possible(entry)
    };
    one.files.iter().any(|file| scope_allows(files, file))
        || one.new.is_some_and(|(folder, ending)| {
            scope_allows(files, &format!("{folder}new{ending}"))
                || files.iter().any(|entry| is_new(entry, folder, ending))
        })
}

/// The Work of a phase. `read_doc` takes the headings for the titles, so the name with its
/// colon finds exactly one.
fn work_of<'a>(works: &'a [Work], phase: &str) -> Option<&'a Work> {
    let mut named = works.iter().filter(|work| begins_with(&work.title, phase));
    named.next().filter(|_| named.next().is_none())
}

fn begins_with(heading: &str, phase: &str) -> bool {
    heading.strip_prefix(phase).is_some_and(|rest| rest.starts_with(':'))
}

pub fn item_at(items: &[PlanItem], line: usize) -> Option<&PlanItem> {
    items.iter().find(|item| *item.lines.start() == line)
}

fn owns(work: &Work, number: usize) -> bool {
    work.plan_requirements.contains(&number) || work.plan_criteria.contains(&number)
}

pub fn score(case: &Case, made: &Made) -> Score {
    let mut score = Score::default();
    let known: BTreeSet<&str> = case.files().collect();
    for phase in case.phases {
        match work_of(&made.works, phase.name) {
            Some(work) => score_files(phase, &work.files, &known, &mut score),
            None => score.without_work.push(format!("{}: it has no Work", phase.name)),
        }
    }
    let items = plan_items(case.doc);
    score.untold_non_goals = untold_non_goals(&items, &made.works);
    for goal in case.goals.iter().filter(|goal| !goal.owners.is_empty()) {
        let Some(item) = item_at(&items, goal.line) else {
            score
                .shared_goals
                .push(format!("line {}: the doc has no item there", goal.line));
            continue;
        };
        // Only a requirement can say which part of a shared goal is meant.
        let is_owner = |work: &Work| match goal.is_shared() {
            true => work.plan_requirements.contains(&item.number),
            false => owns(work, item.number),
        };
        let owners: BTreeSet<&str> = case
            .phases
            .iter()
            .map(|phase| phase.name)
            .filter(|name| work_of(&made.works, name).is_some_and(is_owner))
            .collect();
        let missing: Vec<&str> = goal.owners.iter().copied().filter(|p| !owners.contains(p)).collect();
        let wrong = owners.iter().copied();
        let wrong: Vec<&str> = wrong
            .filter(|p| !goal.owners.contains(p) && !goal.others.contains(p))
            .collect();
        let list = match goal.is_shared() && !is_non_goal(item) {
            true => &mut score.shared_goals,
            false => &mut score.other_goals,
        };
        for (phases, what) in [(missing, "not at"), (wrong, "wrongly at")] {
            if !phases.is_empty() {
                let text = item.text.split_whitespace().collect::<Vec<_>>().join(" ");
                let text: String = text.chars().take(80).collect();
                list.push(format!(
                    "[{}] {text:?} is {what} {} ({})",
                    item.number,
                    phases.join(", "),
                    goal.why
                ));
            }
        }
    }
    score.open = open_points(case.doc, made);
    score
}

/// The docs of the cases have their non-goals under this heading. The product finds them in
/// its own way, which is what is judged here.
fn is_non_goal(item: &PlanItem) -> bool {
    item.headings.last().is_some_and(|heading| heading.text == "Non-Goals")
}

fn untold_non_goals(items: &[PlanItem], works: &[Work]) -> Vec<String> {
    let words = |text: &str| text.split_whitespace().collect::<Vec<_>>().join(" ");
    let mut untold = Vec::new();
    for work in works {
        let brief = words(work.brief.as_deref().unwrap_or_default());
        let missing = items
            .iter()
            .filter(|item| is_non_goal(item) && !brief.contains(&words(&item.text)));
        untold.extend(missing.map(|item| {
            let text: String = words(&item.text).chars().take(80).collect();
            format!("{}: its Work does not say [{}] {text:?}", work.title, item.number)
        }));
    }
    untold
}

fn score_files(phase: &Phase, files: &[String], known: &BTreeSet<&str>, score: &mut Score) {
    let name = phase.name;
    let before = score.not_allowed.len();
    let missing = phase.change.iter().filter(|(path, _)| !scope_allows(files, path));
    score
        .not_allowed
        .extend(missing.map(|(path, why)| format!("{name}: {path} ({why})")));
    let missing = phase.one_of.iter().filter(|one| !allows_one_of(files, one, known));
    score
        .not_allowed
        .extend(missing.map(|one| format!("{name}: one of {} ({})", one.files.join(", "), one.why)));
    let count = score.not_allowed.len() - before;
    score.missing_files.extend((count > 0).then_some((name, count)));
    let allowed = phase.keep.iter().filter(|(path, _)| scope_allows(files, path));
    score
        .should_stay
        .extend(allowed.map(|(path, why)| format!("{name}: {path} ({why})")));
    let expected = |path: &str| phase.change.iter().any(|(known, _)| *known == path);
    let unseen = phase.built.iter().filter(|p| !expected(p) && !scope_allows(files, p));
    score.also_built.extend(unseen.map(|path| format!("{name}: {path}")));
}

/// What is wrong with the list of a case itself, without any reply.
pub fn faults_of(case: &Case) -> Vec<String> {
    let mut faults = Vec::new();
    let doc = match read_doc(case.doc, case.repo) {
        Ok(doc) => doc,
        Err(refused) => return vec![refused.to_string()],
    };
    let headings: Vec<&str> = doc.phases.iter().map(|phase| phase.heading.as_str()).collect();
    let is_same = headings.len() == case.phases.len()
        && headings
            .iter()
            .zip(case.phases)
            .all(|(heading, phase)| begins_with(heading, phase.name));
    if !is_same {
        faults.push(format!("the phases of the doc are {headings:?}"));
    }
    let files: BTreeSet<&str> = case.files().collect();
    for phase in case.phases {
        let name = phase.name;
        for (path, _) in phase.change {
            let file = path.rsplit('/').next().unwrap_or(path);
            if !files.contains(path) && !case.doc.contains(file) {
                faults.push(format!(
                    "{name}: {path} is no file of the target, and the doc does not name it"
                ));
            }
            if phase.keep.iter().any(|(kept, _)| kept == path) {
                faults.push(format!("{name}: {path} has to change and to stay"));
            }
        }
        for one in phase.one_of {
            for path in one.files {
                let is_named = path.rsplit('/').next().is_some_and(|file| case.doc.contains(file));
                if !files.contains(path) && !is_named {
                    faults.push(format!(
                        "{name}: {path} is no file of the target, and the doc does not name it"
                    ));
                }
            }
            let folder = one.new.map(|(folder, _)| folder);
            if folder.is_some_and(|f| !f.ends_with('/') || !files.iter().any(|file| file.starts_with(f))) {
                faults.push(format!("{name}: {folder:?} is no folder of the target"));
            }
        }
        for (path, _) in phase.keep {
            let is_new = case.phases.iter().any(|p| p.change.iter().any(|(new, _)| new == path));
            if !files.contains(path) && !is_new {
                faults.push(format!("{name}: {path} is no file of the target"));
            }
        }
    }
    for goal in case.goals {
        let is_goal = |item: &PlanItem| {
            let mut headings = item.headings.iter();
            headings.any(|heading| ["Goals", "Non-Goals"].contains(&heading.text.as_str()))
        };
        if !item_at(&doc.items, goal.line).is_some_and(is_goal) {
            faults.push(format!("line {} is no goal and no non-goal", goal.line));
        }
        for name in goal.owners.iter().chain(goal.others) {
            if !case.phases.iter().any(|phase| phase.name == *name) {
                faults.push(format!("line {}: there is no {name}", goal.line));
            }
        }
    }
    let goals = doc.items.iter().filter(|item| {
        let is_goals = |text: &str| text == "Goals";
        item.headings.last().is_some_and(|heading| is_goals(&heading.text))
    });
    for item in goals {
        let line = *item.lines.start();
        // "Each traces to Scott's ask above", the sentence over a list, is no goal.
        let is_entry = item.kind == decomposer::ItemKind::Entry;
        if is_entry && !case.goals.iter().any(|goal| goal.line == line) {
            faults.push(format!("the goal in line {line} is not in the list"));
        }
    }
    faults
}
