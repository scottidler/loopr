//! Judges the owners that a decomposition of a fixture plan gave to the items of
//! the plan, against a key per plan. `tests/live_plan_items.rs` is the only user.
//! It is not in `tests/`, because the check that a test can fail breaks no file
//! there.

use std::collections::{BTreeMap, BTreeSet};
use std::ops::RangeInclusive;

use decomposer::{Decomposition, PlanItem};

const WALKER: &str = "src/walker.rs";
const CLI: &str = "src/cli.rs";
const CONFIG: &str = "src/config.rs";
const END_TO_END: &str = "tests/gitignore.rs";
const LINT: &str = ".otto.yml";
const HOSTED_CI: &str = ".github/workflows/ci.yml";
const ARCHITECTURE: &str = "docs/architecture.md";

const RATE: &str = "src/gmail/rate.rs";
const ENGINE: &str = "src/engine.rs";
const TRIAGE: &str = "src/triage/mod.rs";
const ACCOUNT_CONFIG: &str = "src/cfg/config.rs";
const EXAMPLE_CONFIG: &str = "eratosthenes.example.yml";
const MANIFEST: &str = "Cargo.toml";

/// What a plan expects. Written down before the first paid run on that plan: do
/// not change it to fit a result.
pub struct Key {
    /// Every line of the plan that begins an item, once.
    pub expected: &'static [(RangeInclusive<usize>, Expected)],
    /// Lines that must be a requirement of the Work that changes the file.
    pub requirements: &'static [Place],
    /// Lines that must be a criterion of the Work that changes the file.
    pub criteria: &'static [Place],
}

pub struct Place {
    pub line: usize,
    pub file: &'static str,
    /// What the report calls the Work.
    pub work: &'static str,
}

/// The plan of the fourth `whitespace` run. Line 38 is "Never scan or rewrite a
/// file that today's walk skips (subset)", line 138 "`otto ci` exits 0".
pub const WHITESPACE: Key = Key {
    expected: WHITESPACE_OWNERS,
    requirements: &[Place {
        line: 38,
        file: WALKER,
        work: "walker",
    }],
    criteria: &[Place {
        line: 138,
        file: WALKER,
        work: "walker",
    }],
};

/// `eratosthenes-goal.md`: five phases, three of which change `engine.rs` or
/// `rate.rs`. Lines 50 and 87 say what not to do, and 145 and 160 are success
/// criteria of two phases.
pub const ERATOSTHENES: Key = Key {
    expected: ERATOSTHENES_OWNERS,
    requirements: &[
        Place {
            line: 50,
            file: RATE,
            work: "retry",
        },
        Place {
            line: 87,
            file: ENGINE,
            work: "engine",
        },
    ],
    criteria: &[
        Place {
            line: 145,
            file: ENGINE,
            work: "engine",
        },
        Place {
            line: 160,
            file: TRIAGE,
            work: "triage",
        },
    ],
};

/// Who should own an item. A Work is named by a file that it changes, because
/// the model chooses the titles and the number of Works.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Expected {
    EveryWork,
    /// For each of these files a Work that changes it, and no other Work.
    Only(&'static [&'static str]),
    /// For each of these files a Work that changes it. Others may own it too.
    AtLeast(&'static [&'static str]),
    Background,
    /// A Work or the background, both can be defended. Never judged.
    Open,
}
use Expected::{AtLeast, Background, EveryWork, Only, Open};

/// By line of the plan. Written down on 2026-12-26, before the first paid run:
/// do not change it to fit a result. After that run the labels in lines 136,
/// 153 and 211 stopped being items, so the first two are gone from the list.
const WHITESPACE_OWNERS: &[(RangeInclusive<usize>, Expected)] = &[
    // Author, date, status.
    (3..=6, Background),
    // The scope of the whole plan.
    (8..=8, EveryWork),
    // The summary repeats the goals.
    (12..=12, Open),
    // "Background" and "Problem".
    (18..=32, Background),
    // Goals.
    (36..=39, AtLeast(&[WALKER])),
    // Non-goals that say what this change must not do.
    (43..=47, Only(&[WALKER])),
    // A non-goal, and also work in other repos.
    (48..=48, Open),
    (54..=54, Only(&[WALKER])),
    // Architecture.
    (60..=89, Only(&[WALKER])),
    // A known limit of the crate.
    (90..=90, Open),
    // Data model and API.
    (94..=94, Only(&[CLI])),
    (95..=95, Only(&[CONFIG])),
    (96..=115, Only(&[WALKER])),
    // Phase 1. "Model: opus" says nothing to build.
    (120..=120, Open),
    (121..=123, Only(&[WALKER])),
    (124..=124, Only(&[CLI, CONFIG, WALKER])),
    (125..=135, Only(&[WALKER])),
    (137..=137, Only(&[WALKER])),
    // Every Work can make it fail.
    (138..=138, AtLeast(&[WALKER])),
    // Phase 2.
    (141..=141, Open),
    (142..=149, Only(&[END_TO_END])),
    (150..=150, Only(&[LINT])),
    (151..=151, Only(&[HOSTED_CI])),
    (152..=152, Only(&[ARCHITECTURE])),
    (154..=154, Only(&[END_TO_END])),
    (155..=155, Only(&[HOSTED_CI])),
    // Acceptance criteria, each with what was observed on main.
    (159..=159, AtLeast(&[CLI])),
    (160..=160, Background),
    (161..=161, Only(&[END_TO_END])),
    (162..=162, Background),
    // Resolved decisions.
    (165..=165, AtLeast(&[CLI, WALKER])),
    (166..=171, Only(&[WALKER])),
    // Phase 3 is done elsewhere.
    (172..=172, Background),
    (173..=173, AtLeast(&[HOSTED_CI])),
    // The release is done elsewhere.
    (174..=174, Background),
    // Alternatives that were not chosen.
    (179..=200, Background),
    // Dependencies and the effect on users, said before as decisions.
    (205..=210, Open),
    // The order of shipping.
    (212..=214, Background),
    (217..=217, Open),
    // "The fixer writes fewer files than today; no new write path."
    (220..=220, AtLeast(&[WALKER])),
    // The tests of both phases in one item.
    (223..=223, AtLeast(&[WALKER, END_TO_END])),
    // The risks repeat the design, and there are no open questions.
    (227..=239, Open),
];

/// By line of the plan. Written down on 2026-12-26, before the first paid run.
const ERATOSTHENES_OWNERS: &[(RangeInclusive<usize>, Expected)] = &[
    // Author, date, status.
    (3..=6, Background),
    // The summary repeats the goals.
    (10..=10, Open),
    // "Background" and the measurements.
    (16..=33, Background),
    // Three defects that Phases 1 and 2 fix, and the count on main.
    (35..=38, Open),
    // Goals.
    (42..=42, AtLeast(&[ENGINE])),
    (43..=43, AtLeast(&[RATE])),
    (44..=44, AtLeast(&[ENGINE])),
    (45..=45, AtLeast(&[RATE])),
    // Non-goals. The alert is not in this repo.
    (49..=49, Open),
    (50..=50, AtLeast(&[RATE])),
    (51..=51, AtLeast(&[TRIAGE])),
    (52..=52, AtLeast(&[ENGINE])),
    (53..=53, AtLeast(&[RATE])),
    // Overview.
    (59..=60, AtLeast(&[RATE])),
    (61..=62, AtLeast(&[ENGINE])),
    (63..=63, AtLeast(&[ENGINE, ACCOUNT_CONFIG])),
    // The way every test runs.
    (64..=64, Open),
    (68..=73, AtLeast(&[ENGINE])),
    // The classifier. Line 77 says why it reads the body.
    (77..=77, Open),
    (79..=81, AtLeast(&[RATE])),
    (82..=82, Open),
    // The boundary, and the writes that are dropped. Line 92 says what is wrong.
    (86..=88, Only(&[ENGINE])),
    (92..=92, Open),
    (93..=95, Only(&[ENGINE])),
    // Data model and API.
    (99..=99, Only(&[RATE])),
    (100..=100, AtLeast(&[ACCOUNT_CONFIG])),
    (101..=101, Open),
    (102..=104, AtLeast(&[ENGINE])),
    (108..=114, Only(&[RATE])),
    (115..=116, AtLeast(&[ENGINE])),
    // "Model: sonnet" says nothing to build.
    (121..=121, Open),
    // Phase 0, the proof of the test seam.
    (122..=126, AtLeast(&[MANIFEST])),
    (129..=129, Open),
    // Phase 1.
    (130..=135, AtLeast(&[RATE])),
    (138..=138, Open),
    // Phase 2.
    (139..=139, AtLeast(&[RATE])),
    (140..=140, AtLeast(&[ENGINE])),
    (141..=141, AtLeast(&[ENGINE, ACCOUNT_CONFIG, EXAMPLE_CONFIG])),
    (142..=146, AtLeast(&[ENGINE])),
    (149..=149, Open),
    // Phase 3.
    (150..=154, Only(&[ENGINE])),
    (157..=157, Open),
    // Phase 4.
    (158..=160, Only(&[TRIAGE])),
    // Acceptance criteria, each with what was observed on main.
    (164..=164, AtLeast(&[ENGINE])),
    (165..=165, Background),
    (166..=166, AtLeast(&[RATE])),
    (167..=167, Background),
    (168..=168, AtLeast(&[ENGINE])),
    (169..=169, Background),
    // Measured after the install, over seven days.
    (170..=170, Open),
    (171..=171, Background),
    (172..=172, Open),
    (173..=173, Background),
    // Resolved decisions. Lines 179, 182, 185 and 186 are about the doc and tests.
    (177..=177, AtLeast(&[ENGINE])),
    (178..=178, AtLeast(&[RATE])),
    (179..=179, Open),
    (180..=181, AtLeast(&[ENGINE])),
    (182..=182, Open),
    (183..=183, AtLeast(&[RATE])),
    (184..=184, AtLeast(&[ENGINE])),
    (185..=186, Open),
    // Alternatives that were not chosen.
    (191..=210, Background),
    // Dependencies, performance, security and tests repeat the phases.
    (215..=225, Open),
    // Release, install, and another repo.
    (228..=231, Background),
    // The risks repeat the design, and there are no open questions.
    (235..=246, Open),
    // References.
    (250..=254, Background),
];

/// `None` for an item that the key forgot.
pub fn expected(item: &PlanItem, key: &Key) -> Option<Expected> {
    let line = item.lines.start();
    key.expected
        .iter()
        .find(|(lines, _)| lines.contains(line))
        .map(|(_, e)| *e)
}

#[derive(Debug)]
pub struct Owner {
    pub title: String,
    pub files: Vec<String>,
    pub requirements: BTreeSet<usize>,
    pub criteria: BTreeSet<usize>,
}

impl Owner {
    fn owns(&self, number: usize) -> bool {
        self.requirements.contains(&number) || self.criteria.contains(&number)
    }

    /// `src/` in a scope covers everything under it.
    fn changes(&self, file: &str) -> bool {
        self.files.iter().any(|scope| {
            let scope = scope.trim().trim_start_matches("./");
            scope == file || (scope.ends_with('/') && file.starts_with(scope))
        })
    }
}

/// Who owns what, read from the briefs and criteria that the agents would get.
#[derive(Debug)]
pub struct Assignment {
    pub works: Vec<Owner>,
    pub background: BTreeMap<usize, String>,
}

impl Assignment {
    pub fn of(decomposition: &Decomposition) -> Self {
        let works = decomposition.works.iter().map(|work| {
            let brief = work.brief.as_deref().unwrap_or_default();
            let copied = brief.rsplit_once("\n## From the Plan\n").map_or("", |(_, items)| items);
            Owner {
                title: work.title.clone(),
                files: work.files.clone(),
                requirements: copied
                    .lines()
                    .filter_map(|l| item_number(l.trim_start().strip_prefix("- ")?))
                    .collect(),
                criteria: work
                    .acceptance_criteria
                    .0
                    .iter()
                    .filter_map(|c| item_number(&c.text))
                    .collect(),
            }
        });
        Self {
            works: works.collect(),
            background: decomposition
                .background
                .iter()
                .map(|b| (b.number, b.reason.clone()))
                .collect(),
        }
    }
}

/// The 23 of `[23] Never scan ...`.
fn item_number(line: &str) -> Option<usize> {
    line.strip_prefix('[')?.split_once(']')?.0.parse().ok()
}

/// What the author asked to see of one decomposition. Only `failures` decides.
#[derive(Debug, Default, PartialEq)]
pub struct Score {
    /// Lines of the key that are not where they belong.
    pub misplaced: Vec<String>,
    /// Items that the list expects at a Work and that are background.
    pub called_background: Vec<usize>,
    pub missing_owners: Vec<String>,
    pub too_many_owners: Vec<String>,
    pub all_to_every_work: bool,
}

impl Score {
    /// Empty when the decomposition meets the pass condition.
    pub fn failures(&self) -> Vec<String> {
        let mut failures = self.misplaced.clone();
        if !self.called_background.is_empty() {
            failures.push(format!(
                "items {:?} belong to a Work and are background",
                self.called_background
            ));
        }
        if self.all_to_every_work {
            failures.push("every Work got every item".to_string());
        }
        failures
    }
}

pub fn score(items: &[PlanItem], assignment: &Assignment, key: &Key) -> Score {
    let mut score = Score::default();
    for item in items {
        let number = item.number;
        let owners: Vec<&Owner> = assignment.works.iter().filter(|w| w.owns(number)).collect();
        let is_background = assignment.background.contains_key(&number);
        let titles = |works: &[&Owner]| works.iter().map(|w| format!("{:?}", w.title)).collect::<Vec<_>>();
        let place = format!("[{number}] line {}", item.lines.start());

        let expected = expected(item, key).unwrap_or(Open);
        let is_for_a_work = matches!(expected, EveryWork | Only(_) | AtLeast(_));
        if is_for_a_work && is_background {
            score.called_background.push(number);
            continue;
        }
        let (missing, extra): (Vec<String>, Vec<&Owner>) = match expected {
            EveryWork => {
                let without: Vec<&Owner> = assignment.works.iter().filter(|w| !w.owns(number)).collect();
                (titles(&without), Vec::new())
            }
            Only(files) | AtLeast(files) => {
                let ownerless = files.iter().filter(|f| !owners.iter().any(|w| w.changes(f)));
                let mut extra = owners.clone();
                extra.retain(|w| matches!(expected, Only(_)) && !files.iter().any(|f| w.changes(f)));
                (ownerless.map(|f| format!("the Work of {f}")).collect(), extra)
            }
            Background => (Vec::new(), owners.clone()),
            Open => (Vec::new(), Vec::new()),
        };
        if !missing.is_empty() {
            score
                .missing_owners
                .push(format!("{place}: not at {}", missing.join(", ")));
        }
        if !extra.is_empty() {
            score
                .too_many_owners
                .push(format!("{place}: also at {}", titles(&extra).join(", ")));
        }
    }

    let is_at = |place: &Place, owned: fn(&Owner) -> &BTreeSet<usize>| {
        let item = items.iter().find(|i| i.lines.contains(&place.line));
        item.is_some_and(|item| {
            let mut works = assignment.works.iter().filter(|w| w.changes(place.file));
            works.any(|w| owned(w).contains(&item.number))
        })
    };
    let requirements = key.requirements.iter().filter(|p| !is_at(p, |w| &w.requirements));
    let criteria = key.criteria.iter().filter(|p| !is_at(p, |w| &w.criteria));
    score.misplaced = requirements
        .map(|p| (p, "requirement"))
        .chain(criteria.map(|p| (p, "criterion")))
        .map(|(p, role)| format!("line {} is not a {role} of the {} Work", p.line, p.work))
        .collect();

    let mut owned = items.iter().filter(|i| !assignment.background.contains_key(&i.number));
    // With one Work, only an empty background says that nothing was sorted.
    score.all_to_every_work = (assignment.works.len() > 1 || assignment.background.is_empty())
        && owned.all(|i| assignment.works.iter().all(|w| w.owns(i.number)));
    score
}

/// How one paid run ended.
#[derive(Debug)]
pub enum Run {
    Decomposed(Score),
    /// The model's replies were not usable. The Plan would stall.
    Rejected(String),
    /// The API gave no reply, so there is nothing to judge.
    ApiError(String),
}

/// `Ok` when every run passes. A run without a reply decides nothing, and one
/// that fails decides it all.
pub fn verdict(runs: &[Run]) -> Result<String, String> {
    let mut failures = Vec::new();
    let mut errors = Vec::new();
    for (index, run) in runs.iter().enumerate() {
        let number = index + 1;
        match run {
            Run::Decomposed(score) => {
                failures.extend(score.failures().into_iter().map(|f| format!("run {number}: {f}")));
            }
            Run::Rejected(error) => failures.push(format!("run {number}: the Plan would stall: {error}")),
            Run::ApiError(error) => errors.push(format!("run {number}: no reply: {error}")),
        }
    }
    if !failures.is_empty() {
        failures.extend(errors);
        Err(format!("FAIL\n{}", failures.join("\n")))
    } else if !errors.is_empty() {
        Err(format!("ERROR, not a result\n{}", errors.join("\n")))
    } else {
        Ok(format!("PASS in all {} runs", runs.len()))
    }
}
