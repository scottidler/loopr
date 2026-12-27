use super::{labels, phases_named};
use crate::doc::DocPhase;

/// The numbers are not in a row, two phases have the same one, and one has a letter.
const PHASES: [&str; 8] = [
    "Phase 0: Prove it",
    "Phase 1: Scaffold",
    "Phase 2: Read",
    "Phase 2b: Read more",
    "Phase 3: Write",
    "Phase 7: Ship",
    "Phase 7: Ship again",
    "Phase C: Clean up",
];

fn named(text: &str) -> Vec<&'static str> {
    let phases = PHASES.map(|heading| DocPhase {
        heading: heading.to_string(),
        line: 1,
        model: None,
        tasks: vec![1],
        criteria: vec![2],
        notes: Vec::new(),
    });
    let places = phases_named(text, &phases);
    let ids = PHASES.map(|heading| heading.split([' ', ':']).nth(1).unwrap_or_default());
    places.into_iter().map(|at| ids[at]).collect()
}

fn check(cases: &[(&str, &[&str])]) {
    for (text, expected) in cases {
        assert_eq!(named(text), *expected, "{text}");
    }
}

#[test]
fn a_reason_names_the_phase_that_does_the_work() {
    check(&[
        ("built by Phase 2", &["2"]),
        ("Goal label; built by phase 3 under items 7, 8 and 12-14.", &["3"]),
        ("**Phase 1** implements it", &["1"]),
        ("the rule is a part of Phase 1's parser", &["1"]),
        ("Phase 1 already carries it", &["1"]),
        ("Phase 3 must keep it", &["3"]),
        ("Phase 3", &["3"]),
        ("item 21 (Phase 3) has the rule", &["3"]),
        ("no single phase owns it, Phase 1 builds the most", &["1"]),
        (
            "excluded; its files are cleaned by Phase C \u{2014} the exclusion itself needs no code",
            &["C"],
        ),
        ("done as the doc says, in Phase 2b", &["2b"]),
        ("not a task of its own, but Phase 0 shows it", &["0"]),
    ]);
}

#[test]
fn a_reason_can_name_several_phases() {
    check(&[
        ("built by Phases 1-3", &["1", "2", "2b", "3"]),
        ("built by phases 1\u{2013}2", &["1", "2"]),
        ("Phases 0 through 2 collectively achieve it", &["0", "1", "2"]),
        ("checked by Phases 0, 1, and 3", &["0", "1", "3"]),
        ("owned by Phase 1 and Phase 3", &["1", "3"]),
        ("in Phase 1 (the reader), Phase 3 and Phase C", &["1", "3", "C"]),
        ("from Phase 1 to Phase 2", &["1", "2"]),
        ("built by Phase 1; Phase 3 tests it", &["1", "3"]),
        (
            "in the criteria of Phase 0 (clears it) and Phase 3 (wires it), not a task",
            &["0", "3"],
        ),
        ("built by Phase 0/1", &["0", "1"]),
        ("built by Phases 1, C and 3", &["1", "3", "C"]),
    ]);
}

#[test]
fn a_phase_that_is_named_to_exclude_it_is_not_meant() {
    check(&[
        ("not built by Phase 2", &[]),
        ("Phase 2 does not touch it", &[]),
        ("Phase 2 doesn't build it", &[]),
        ("nothing in Phase 2 changes it", &[]),
        ("out of scope for Phase 2", &[]),
        ("excluded from Phase 2", &[]),
        ("built without Phase 2", &[]),
        ("every phase except Phase 2 keeps it", &[]),
        ("not in Phase 1, Phase 2 or Phase 3", &[]),
        ("rejected in Phase 2", &[]),
        ("Phase 2, which has no tests, stands beside it", &[]),
        ("built by Phase 1, not by Phase 2", &["1"]),
        ("Phase 2 must not change it; Phase 3 builds it", &["3"]),
    ]);
}

#[test]
fn a_phase_that_only_comes_before_or_after_is_not_meant() {
    check(&[
        ("done already, before Phase 1 starts", &[]),
        ("committed before the start of Phase 1", &[]),
        ("a person does it after Phase 3", &[]),
        ("deferred until Phase 3 is there", &[]),
        ("it waits for Phase 3", &[]),
        ("caching Phase 1 results is another plan", &[]),
        ("see Phase 3", &[]),
        ("like Phase 3", &[]),
    ]);
}

#[test]
fn a_number_that_is_no_phase_names_none() {
    check(&[
        ("built by item 2", &[]),
        ("all 3 phases build it", &[]),
        ("in 2 phases", &[]),
        ("the phases build it together", &[]),
        ("built in phase two", &[]),
        ("in a phase 2 of 3 tests pass", &[]),
        ("covered by v2 and step 3", &[]),
        ("Phase 1 fixes 2 and 3", &["1"]),
        ("built by Phase 1 (items 2, 3)", &["1"]),
        ("multi-phase, 2 steps", &[]),
        ("built in phases, 2 at a time", &[]),
    ]);
}

/// The reason is about another doc, or it is wrong. Nobody knows which part of it holds.
#[test]
fn a_phase_that_the_doc_does_not_have_makes_the_reason_unreadable() {
    check(&[
        ("built by Phase 9", &[]),
        ("built by Phases 1 and 9", &[]),
        ("built by Phase 1; Phase 12 tests it", &[]),
        ("built by Phases 2-9", &[]),
        ("built by Phases 3-1", &[]),
        ("built by Phase 1.5", &[]),
        ("built by Phase 1, Phase 9", &[]),
        // Two phases have this number.
        ("built by Phase 7", &[]),
        ("built in Phase 2 of the parent plan", &[]),
        ("built in Phase 2 of this plan", &["2"]),
        // It is only talked about, so it takes nothing away.
        ("built by Phase 1; it was idea 4 before Phase 9 of the old doc", &["1"]),
    ]);
}

#[test]
fn a_reason_that_can_be_read_in_two_ways_names_none() {
    check(&[
        ("built by Phase 1 or Phase 2", &[]),
        ("built by Phase 1 and 3 tests", &[]),
        ("owned by Phases 3, 1 and 2 respectively", &[]),
        ("built by Phase 1 if there is time", &[]),
    ]);
}

#[test]
fn labels_are_read_with_their_ranges() {
    let read = |text: &str| labels(text).into_iter().collect::<Vec<_>>().join(" ");
    assert_eq!(read("Fix B1-B3, see (D4)"), "B1 B2 B3 D4");
    assert_eq!(read("Close H1\u{2013}H2"), "H1 H2");
    assert_eq!(read("B2, B4 and AC10"), "AC10 B2 B4");
    assert_eq!(read("B4-B2, B1-H3"), "B1 B2 B4 H3");
    assert_eq!(read("b1, ABCD2, B123, B, 12, sha1, x86, B1a"), "");
}
