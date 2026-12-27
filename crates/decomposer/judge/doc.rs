//! Judges the Works that a model made of a planning doc: the files that each may change,
//! and who owns the shared goals. `judge/doc/known.rs` has what is expected,
//! `judge/doc/tries.rs` runs and saves the tries, `judge/doc/verdict.rs` has the pass
//! condition, and `judge/doc/report.rs` says all of it to a person. `tests/live_plan_doc.rs` is the only user. It is not in `tests/`, because
//! the check that a test can fail breaks no file there.

use std::collections::BTreeSet;

use decomposer::{PlanItem, plan_items, read_doc};
use domain::{BackgroundItem, Work};
use serde::{Deserialize, Serialize};

use self::known::{Case, Phase};

#[path = "doc/known.rs"]
pub mod known;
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
}

/// Each entry is one line for a person. The first two lists fail a try, the others are
/// only reported.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Score {
    pub not_allowed: Vec<String>,
    pub shared_goals: Vec<String>,
    /// A file that the doc names only to be read or kept.
    pub should_stay: Vec<String>,
    /// Goals that one phase meets.
    pub other_goals: Vec<String>,
    /// What the phase took when it was built by hand, beside the expected files.
    pub also_built: Vec<String>,
    /// Acceptance criteria of the whole doc.
    pub checked_by_no_work: Vec<String>,
}

impl Score {
    pub fn failures(&self) -> Vec<String> {
        [&self.not_allowed[..], &self.shared_goals].concat()
    }
}

/// Whether a Work with these `files` may change `path`: a folder ends in `/`, and any
/// other entry is one file. The rule of `agents/src/scope.rs`, which is private.
pub fn allows(files: &[String], path: &str) -> bool {
    files.iter().any(|entry| {
        let entry = entry.strip_prefix("./").unwrap_or(entry);
        entry == path || (entry.len() > 1 && entry.ends_with('/') && path.starts_with(entry))
    })
}

/// Whether some file in `folder` is allowed.
fn allows_some_in(files: &[String], folder: &str) -> bool {
    let below = |entry: &String| entry.strip_prefix("./").unwrap_or(entry).starts_with(folder);
    files.iter().any(below) || allows(files, folder)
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
    for phase in case.phases {
        match work_of(&made.works, phase.name) {
            Some(work) => score_files(phase, &work.files, &mut score),
            None => score.not_allowed.push(format!("{}: it has no Work", phase.name)),
        }
    }
    let items = plan_items(case.doc);
    for goal in case.goals.iter().filter(|goal| !goal.owners.is_empty()) {
        let Some(item) = item_at(&items, goal.line) else {
            score
                .shared_goals
                .push(format!("line {}: the doc has no item there", goal.line));
            continue;
        };
        let owners: BTreeSet<&str> = case
            .phases
            .iter()
            .map(|phase| phase.name)
            .filter(|name| work_of(&made.works, name).is_some_and(|work| owns(work, item.number)))
            .collect();
        let missing: Vec<&str> = goal.owners.iter().copied().filter(|p| !owners.contains(p)).collect();
        let wrong = owners.iter().copied();
        let wrong: Vec<&str> = wrong
            .filter(|p| !goal.owners.contains(p) && !goal.others.contains(p))
            .collect();
        let list = match goal.is_shared() {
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
    let unchecked = made.background.iter().filter(|item| item.checked_by_no_work);
    score.checked_by_no_work = unchecked
        .map(|item| format!("[{}] {} ({})", item.number, item.text, item.reason))
        .collect();
    score
}

fn score_files(phase: &Phase, files: &[String], score: &mut Score) {
    let name = phase.name;
    let missing = phase.change.iter().filter(|(path, _)| !allows(files, path));
    score
        .not_allowed
        .extend(missing.map(|(path, why)| format!("{name}: {path} ({why})")));
    let missing = phase
        .some_in
        .iter()
        .filter(|(folder, _)| !allows_some_in(files, folder));
    score
        .not_allowed
        .extend(missing.map(|(folder, why)| format!("{name}: any file in {folder} ({why})")));
    let allowed = phase.keep.iter().filter(|(path, _)| allows(files, path));
    score
        .should_stay
        .extend(allowed.map(|(path, why)| format!("{name}: {path} ({why})")));
    let expected = |path: &str| phase.change.iter().any(|(known, _)| *known == path);
    let unseen = phase.built.iter().filter(|p| !expected(p) && !allows(files, p));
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
        for (folder, _) in phase.some_in {
            if !folder.ends_with('/') || !files.iter().any(|file| file.starts_with(folder)) {
                faults.push(format!("{name}: {folder} is no folder of the target"));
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
