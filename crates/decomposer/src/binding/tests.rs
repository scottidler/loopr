use domain::{PlanId, SentenceKind::*};

use super::*;

/// The plan of the fourth `whitespace` run.
const WHITESPACE: &str = include_str!("../../tests/fixtures/whitespace-goal.md");

fn work(requirements: &[usize], criteria: &[usize]) -> Work {
    let mut work = Work::new(PlanId::new(), "a Work".to_string());
    work.plan_requirements = requirements.to_vec();
    work.plan_criteria = criteria.to_vec();
    work
}

fn texts(sentences: &[AuditSentence], kind: SentenceKind) -> Vec<&str> {
    let of_kind = sentences.iter().filter(|s| s.kind == kind);
    of_kind.map(|s| s.text.as_str()).collect()
}

fn lines(plan: &str, range: std::ops::RangeInclusive<usize>) -> Vec<&str> {
    let lines = plan.lines().skip(range.start() - 1).take(range.count());
    lines.map(|line| line.trim_start_matches("- ")).collect()
}

#[test]
fn the_goals_of_the_recorded_plan_come_first() {
    let sentences = binding_sentences(WHITESPACE, &[]);
    let rules = [lines(WHITESPACE, 36..=39), lines(WHITESPACE, 43..=48)].concat();
    assert_eq!(texts(&sentences, Rule), rules);
    assert_eq!(texts(&sentences, Decision).len(), 10);
    let criteria = texts(&sentences, Criterion);
    assert_eq!(criteria.len(), 2, "{criteria:?}");
    assert!(criteria[1].starts_with("`cargo test --test gitignore`"));
    assert!(texts(&sentences, Requirement).is_empty());

    let kinds: Vec<_> = sentences.iter().map(|s| s.kind).collect();
    let in_order = [vec![Rule; 10], vec![Decision; 10], vec![Criterion; 2]].concat();
    assert_eq!(kinds, in_order);
    assert_eq!(sentences[4].heading, "Non-Goals");
    let shown = numbered_plan(WHITESPACE);
    for sentence in &sentences {
        assert!(shown.contains(&format!("[{}] ", sentence.number)));
    }
}

/// As in the plan that a check for bullets refused three times.
#[test]
fn criteria_in_a_table_and_in_a_fenced_block_count() {
    let plan = "# Do it\n\n## Goals\n- a list\n\n## Acceptance criteria\n\n| call | result |\n|---|---|\n\
                | GET | 200 |\n\n```\nmake check\n```\n\nAfter the release, the site shows it.\n";
    let sentences = binding_sentences(plan, &[]);
    let table = "| call | result |\n|---|---|\n| GET | 200 |";
    assert_eq!(texts(&sentences, Criterion), [table, "```\nmake check\n```"]);
}

#[test]
fn a_criterion_beyond_the_branch_counts_only_when_a_work_owns_it() {
    let plan = "## Goals\n- a list\n\n## Acceptance criteria\n- it lists\n- after the release, it lists there too\n";
    let count = |works: &[Work]| texts(&binding_sentences(plan, works), Criterion).len();
    assert_eq!(count(&[work(&[1], &[2])]), 1);
    assert_eq!(count(&[work(&[1], &[2, 3])]), 2);
}

#[test]
fn without_goals_the_items_that_the_works_own_count() {
    let plan = "Some words before.\n\n## Decisions\n- plain text\n\n## Steps\n- write it\n- test it\n";
    let sentences = binding_sentences(plan, &[work(&[3], &[2]), work(&[4], &[])]);
    let found: Vec<_> = sentences.iter().map(|s| (s.kind, s.text.as_str())).collect();
    assert_eq!(
        found,
        [
            (Requirement, "write it"),
            (Requirement, "test it"),
            (Decision, "plain text")
        ]
    );
    assert_eq!(sentences[0].heading, "Steps");
}

#[test]
fn a_plan_of_one_item_or_of_none_has_a_sentence() {
    for plan in ["build it", "- build it", "# build it"] {
        let sentences = binding_sentences(plan, &[work(&[], &[])]);
        let found: Vec<_> = sentences.iter().map(|s| (s.kind, s.number, s.text.as_str())).collect();
        assert_eq!(found, [(Requirement, 1, "build it")], "{plan}");
    }
    assert_eq!(binding_sentences("---\n", &[])[0].text, "---");
}

/// Whatever its section is. The final audit names what is broken by its number.
#[test]
fn an_item_is_given_by_its_number() {
    let plan = "## Goals\n\n- a list\n\n## Steps\n\nFirst:\n\n- a step\n";
    let all: Vec<_> = plan_items(plan).iter().map(|item| item.number).collect();
    let named = sentences_named(plan, &all);
    assert_eq!(named.len(), all.len());
    let step = named.iter().find(|s| s.text == "a step").unwrap();
    assert_eq!(
        (step.kind, step.heading.as_str()),
        (SentenceKind::Requirement, "Steps > First:")
    );
    assert_eq!(named[0].kind, SentenceKind::Rule);
    assert!(sentences_named(plan, &[99]).is_empty());
    assert_eq!(sentences_named("build it", &[1])[0].text, "build it");
}

/// The frame has it as background, and no Work gets it as a rule.
#[test]
fn what_was_observed_under_a_goal_is_no_sentence() {
    let plan = "## Goals\n- Preserve A.\n  Observed on main: A fails.\n- Preserve B.\n";
    let sentences = binding_sentences(plan, &[work(&[1, 2, 3], &[])]);
    assert_eq!(texts(&sentences, Rule), ["Preserve A.", "Preserve B."]);
    assert_eq!(sentences.len(), 2);
    let without_goals = binding_sentences("## Steps\n- write it\n  Observed on main: nothing is there\n", &[]);
    assert_eq!(texts(&without_goals, Requirement), ["write it"]);
    let only = binding_sentences("Observed on main: A fails.", &[]);
    assert_eq!(only.len(), 1, "it is never empty");
}

#[test]
fn a_doc_has_its_items_with_their_place_and_which_ones_are_rules() {
    let doc = "# Shop\n\n## Goals\n- it opens\n\n## Non-Goals\nNever change:\n- `a.rs`\n\n## Resolved Decisions\n- no cash\n\n\
               ## Implementation Plan\n### Phase 1: Doors\n- Hang them\n- **Success criteria:**\n  - they open\n";
    let sentences = doc_sentences(doc);
    let found: Vec<_> = sentences
        .iter()
        .map(|s| (s.number, s.place.as_str(), s.text.as_str(), s.is_rule))
        .collect();
    assert_eq!(
        found,
        [
            (1, "Goals", "it opens", true),
            (2, "Non-Goals > Never change:", "`a.rs`", true),
            (3, "Resolved Decisions", "no cash", true),
            (4, "Implementation Plan > Phase 1: Doors", "Hang them", false),
            (
                5,
                "Implementation Plan > Phase 1: Doors > **Success criteria:**",
                "they open",
                false
            ),
        ]
    );
    assert!(numbered_plan(doc).contains("\n- [2] `a.rs`\n") || numbered_plan(doc).contains("\n[2] - `a.rs`\n"));
}

/// The goals come first, and then what the Plan cannot complete without either.
#[test]
fn a_changed_item_binds_whatever_it_is() {
    let plan = "## Intent\n- it is short\n\n## Goals\n- a list\n\n## Design\n- a table\n- a file\n\n## Decisions\n- in Rust\n\
                - no network\n\n## Acceptance criteria\n- it lists\n  Observed on main: 3 tests fail\n\
                - after the release, it lists there too\n";
    let of = |changed: &[usize]| -> Vec<(usize, SentenceKind)> {
        let sentences = amended_sentences(plan, &[], changed);
        sentences.iter().map(|s| (s.number, s.kind)).collect()
    };
    assert_eq!(of(&[]), [(2, Rule), (5, Decision), (6, Decision), (7, Criterion)]);
    assert_eq!(amended_sentences(plan, &[], &[]), binding_sentences(plan, &[]));
    assert_eq!(
        of(&[2, 3, 6]),
        [(2, Rule), (3, Amended), (6, Amended), (5, Decision), (7, Criterion)]
    );
    // Nobody owns a criterion that no branch shows. With new words it is looked at.
    assert!(of(&[9]).contains(&(9, Amended)));
    assert_eq!(of(&[1, 8]), of(&[]), "the Intent and what was observed bind nobody");
}
