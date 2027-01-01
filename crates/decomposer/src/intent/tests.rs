#![allow(clippy::unwrap_used)]

use std::path::Path;

use serde_json::json;

use super::*;
use crate::frame::{Asked, Frame, read_doc_reply};
use crate::owners::as_ranges;
use crate::section::is_intent_heading;
use crate::{Refusal, binding_sentences, doc_sentences, read_doc};

const CLAUDE: &str = include_str!("../../tests/fixtures/doc/claude.md");
const RIKI: &str = include_str!("../../tests/fixtures/doc/riki.md");
const SECOND_BRAIN: &str = include_str!("../../tests/fixtures/doc/second-brain.md");

const REPO: &str = "acme/shop";
const FIRST: &str = "Phase 1: Add the cart";

/// A doc with an Intent of two items, `[1]` to `[3]` being its head and `[4]` and `[5]` the Intent.
const DOC: &str = "\
# Planning Doc: A shop

**Author:** Anna Smith
**Status:** Approved
**Date:** 2026-01-02

## Intent

- Buying is quick
- Nothing is lost

## Goals

- People can buy things

## Implementation Plan

### Phase 1: Add the cart
- Keep what was picked in `src/cart.rs`
- **Success criteria:** `cargo test cart` passes
";

fn numbers_of(items: &[PlanItem]) -> Vec<usize> {
    items.iter().map(|item| item.number).collect()
}

fn texts_of(items: &[PlanItem]) -> Vec<&str> {
    items.iter().map(|item| item.text.as_str()).collect()
}

/// What a doc is read as, by item number.
struct Read {
    items: usize,
    binding: Vec<usize>,
    rules: String,
    phases: Vec<[String; 3]>,
    background: String,
}

fn read(doc: &str) -> Read {
    let plan = read_doc(doc, "scottidler/loopr").unwrap();
    let ranges = |numbers: &[usize]| as_ranges(&numbers.iter().copied().collect());
    let rules = doc_sentences(doc).into_iter().filter(|s| s.is_rule);
    Read {
        items: plan.items.len(),
        binding: binding_sentences(doc, &[]).iter().map(|s| s.number).collect(),
        rules: as_ranges(&rules.map(|s| s.number).collect()),
        phases: plan
            .phases
            .iter()
            .map(|p| [ranges(&p.tasks), ranges(&p.criteria), ranges(&p.notes)])
            .collect(),
        background: as_ranges(&plan.background().into_keys().collect()),
    }
}

/// The numbers are the ones that the code read before it knew the Intent.
#[test]
fn a_doc_without_an_intent_reads_as_before_item_for_item() {
    for (name, doc) in [("claude", CLAUDE), ("riki", RIKI), ("second-brain", SECOND_BRAIN)] {
        assert!(intent_of(doc).is_empty(), "{name}");
        let read = read(doc);
        let shown = format!(
            "{} {:?} {:?} {:?} {:?}",
            read.items, read.binding, read.rules, read.phases, read.background
        );
        let before = BEFORE.iter().find(|(known, _)| *known == name).unwrap().1;
        assert_eq!(shown, before, "{name}");
    }
}

const BEFORE: &[(&str, &str)] = &[
    (
        "claude",
        r#"125 [11, 12, 13, 14, 15, 16, 17, 18, 19, 20, 21, 87, 88, 89, 90, 91, 92, 93, 94, 95, 96, 97, 77, 79, 81, 83, 85] "11-21, 87-97" [["41-42", "43", "40"], ["45-57", "58", "44"], ["60-62", "63", "59"], ["65-66", "67", "64"], ["69-71", "72", "68"], ["74-75", "76", "73"]] "1, 40, 44, 59, 64, 68, 73, 78, 80, 82, 84, 86, 98-109, 119-125""#,
    ),
    (
        "riki",
        r#"190 [20, 21, 22, 23, 24, 25, 26, 27, 152, 153, 154, 155, 156, 157, 158, 159, 160, 161, 141, 142, 144, 146, 148, 150] "20-27, 152-161" [["72-77", "78", "71"], ["80", "81", "79"], ["83-87", "88", "82"], ["90-94", "95", "89"], ["97-98", "99", "96"], ["101-106", "107", "100"], ["109-110", "111", "108"], ["113-116", "117", "112"], ["119-125", "126", "118"], ["128-129", "130", "127"], ["132-133", "134", "131"], ["136-137", "138", "135"]] "1, 71, 79, 82, 89, 96, 100, 108, 112, 118, 127, 131, 135, 143, 145, 147, 149, 151, 162-165, 176, 188-190""#,
    ),
    (
        "second-brain",
        r#"166 [15, 16, 17, 18, 19, 20, 21, 22, 23, 24, 25, 26, 27, 28, 29, 127, 128, 129, 130, 131, 132, 133, 134, 135, 136, 117, 119, 121, 123, 125] "15-29, 127-136" [["85-88", "89-90", "84"], ["92-98", "99-104", "91"], ["106-108", "109-111", "105"], ["113-114", "115-116", "112"]] "1, 84, 91, 105, 112, 118, 120, 122, 124, 126, 137-148, 163-166""#,
    ),
];

#[test]
fn intent_of_has_the_items_under_the_heading_with_their_numbers() {
    let intent = intent_of(DOC);
    assert_eq!(numbers_of(&intent), [2, 3]);
    assert_eq!(texts_of(&intent), ["Buying is quick", "Nothing is lost"]);
}

#[test]
fn an_intent_item_is_in_no_open_item_and_in_no_work() {
    let plan = read_doc(DOC, REPO).unwrap();
    let frame = Frame::new(plan, &["src/cart.rs".to_string()], Path::new("/nowhere"));
    let intent = numbers_of(&intent_of(DOC));
    assert!(intent.iter().all(|n| !frame.open().contains(n)), "{:?}", frame.open());
    assert!(!frame.numbered(DOC).contains("] Buying is quick"));

    // A reply that gives them to the phase all the same.
    let all: Vec<String> = intent.iter().map(ToString::to_string).collect();
    let reply = json!({
        "phases": [{
            "phase": FIRST,
            "brief": "Keep it.",
            "paths": [{"path": "src/cart.rs", "use": "change"}],
            "plan_requirements": [{"items": all}],
            "plan_criteria": all,
            "acceptance_criteria": [],
        }],
        "background": [],
    });
    let merged = frame.merge(read_doc_reply(&reply).unwrap(), &Asked::default());
    let work = &merged.response.children[0];
    let owned: Vec<&String> = work.plan_requirements.iter().flat_map(|r| &r.items).collect();
    let given = |number: &String| owned.contains(&number) || work.plan_criteria.contains(number);
    assert!(!all.iter().any(given), "{owned:?} {:?}", work.plan_criteria);
    let background: Vec<&String> = merged.response.background.iter().flat_map(|b| &b.items).collect();
    assert!(all.iter().all(|n| background.contains(&n)), "{background:?}");
}

#[test]
fn no_intent_item_is_in_binding_sentences_or_is_a_rule() {
    let with_goals = "## Goals\n- a list\n### Intent\n- it is short\n";
    let without_goals = "## Intent\n- it is short\n\n## Design\n- a list\n";
    let lead_in = "## Intent\n\nWhat counts:\n\n- it is short\n\n## Acceptance criteria\n- it lists\n";
    for doc in [DOC, with_goals, without_goals, lead_in] {
        let intent = numbers_of(&intent_of(doc));
        assert!(!intent.is_empty(), "{doc}");
        let bound: Vec<usize> = binding_sentences(doc, &[]).iter().map(|s| s.number).collect();
        assert!(!bound.is_empty(), "{doc}");
        assert!(intent.iter().all(|n| !bound.contains(n)), "{bound:?}: {doc}");
        let rules = doc_sentences(doc).into_iter().filter(|s| s.is_rule);
        assert!(rules.map(|s| s.number).all(|n| !intent.contains(&n)), "{doc}");
    }
}

#[test]
fn goals_under_an_intent_are_goals_and_the_plan_under_it_is_to_be_built() {
    let nested = "## Intent\n- it is short\n### Goals\n- a list\n";
    assert_eq!(texts_of(&intent_of(nested)), ["it is short"]);
    assert_eq!(binding_sentences(nested, &[]).len(), 1);

    let too_deep = "## Intent\n- it is short\n### Implementation Plan\n#### Phase 1: List\n- list it\n";
    assert_eq!(texts_of(&intent_of(too_deep)), ["it is short"]);
}

#[test]
fn a_title_and_an_empty_heading_are_no_items_of_the_intent() {
    let title = "# Intent\n- it is short\n";
    assert_eq!(texts_of(&intent_of(title)), ["it is short"]);
    let empty = "## Intent\n\n## Goals\n- a list\n";
    assert!(intent_of(empty).is_empty());
    let bound: Vec<usize> = binding_sentences(empty, &[]).iter().map(|s| s.number).collect();
    assert_eq!(bound, [2]);
}

#[test]
fn the_word_stands_alone_or_with_known_words() {
    for heading in ["Intent", "INTENT", "3. The Intent", "Design intent of the plan"] {
        assert!(is_intent_heading(heading), "{heading}");
    }
    for heading in [
        "The Intent section",
        "Who sees the Intent",
        "Intent and Goals",
        "Goals",
        "The plan",
    ] {
        assert!(!is_intent_heading(heading), "{heading}");
    }
}

fn refusals(doc: &str) -> Vec<Refusal> {
    read_doc(doc, REPO).expect_err("the doc has to be refused").0
}

#[test]
fn intent_and_goals_is_refused_with_a_sentence_that_names_the_heading() {
    for heading in [
        "Intent and Goals",
        "Intent and Acceptance Criteria",
        "Decisions on intent, for riki",
    ] {
        let doc = DOC.replace("## Intent", &format!("## {heading}"));
        let refused = refusals(&doc);
        let mixed = Refusal::MixedIntent {
            heading: heading.to_string(),
        };
        assert_eq!(refused, [mixed], "{heading}");
        let said = refused[0].to_string();
        assert!(said.contains(&format!("{heading:?}")), "{said}");
    }
}

/// The title names a topic, and the heading of a phase says what to build.
#[test]
fn a_title_or_a_phase_with_both_words_is_accepted() {
    let doc = DOC
        .replace("A shop", "The intent and the goals of a shop")
        .replace(FIRST, "Phase 1: Check the intent against the goals");
    assert_eq!(read_doc(&doc, REPO).unwrap().phases.len(), 1);
}

#[test]
fn an_intent_inside_a_phase_is_refused() {
    let below = format!("{DOC}\n#### Intent\n\n- Fast\n");
    let refused = refusals(&below);
    let inside = Refusal::IntentInPhase {
        phase: FIRST.to_string(),
        heading: "Intent".to_string(),
    };
    assert!(refused.contains(&inside), "{refused:?}");

    let beside = format!("{DOC}\n### Intent\n\n- Fast\n");
    assert!(read_doc(&beside, REPO).is_ok());
}

#[test]
fn a_phase_under_an_intent_is_only_talked_about() {
    let doc = DOC.replace(
        "- Nothing is lost\n",
        "- Nothing is lost\n\n### Phase 9: Someday\n- A gift card\n- **Success criteria:** it sells\n",
    );
    assert_eq!(read_doc(&doc, REPO).unwrap().phases.len(), 1);
    assert!(texts_of(&intent_of(&doc)).contains(&"A gift card"));
}

/// The form that the template of `/plan:create` has: five bullets, each with a bold label.
#[test]
fn the_intent_of_the_template_is_read_binds_nobody_and_is_the_authors() {
    let intent = [
        "**Problem:** buying takes ten clicks",
        "**Outcome:** buying takes one click",
        "**Affected:** everybody who buys, and the goals of the till",
        "**Matters most:** nothing is lost",
        "**Does not matter:** how it looks",
    ];
    let bullets: String = intent.iter().map(|line| format!("- {line}\n")).collect();
    let doc = DOC.replace("- Buying is quick\n- Nothing is lost\n", &bullets);
    assert!(read_doc(&doc, REPO).is_ok());
    let items = intent_of(&doc);
    assert_eq!(texts_of(&items), intent);
    let numbers = numbers_of(&items);
    let binding = binding_sentences(&doc, &[]);
    assert!(!binding.is_empty() && binding.iter().all(|s| !numbers.contains(&s.number)));
    assert_eq!(crate::amendment::protected(&doc, REPO, &numbers), numbers);
}
