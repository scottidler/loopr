use super::{Mark, holds_no_phases, mark_of, names_several_phases};

#[test]
fn a_phase_is_a_number_and_a_mark_after_it() {
    for (heading, id) in [
        ("Phase 1: Scaffold", "1"),
        ("Phase 2 - Enrichment", "2"),
        ("Phase 3 \u{2014} Ship", "3"),
        ("Phase 4", "4"),
        ("Phase 5 (parked): drop it", "5"),
        ("**Phase 6:** docs", "6"),
        ("3.2 Phase 7: docs", "7"),
        ("phase 0b: spike", "0b"),
        ("Phase 8.5: summaries", "8.5"),
        ("Phase 9c-image \u{2013} cutover", "9c-image"),
        ("Phase A: gating", "A"),
        ("Phase B2: transcripts", "B2"),
    ] {
        assert_eq!(mark_of(heading), Some(Mark::Phase(id.to_string())), "{heading}");
    }
    for heading in [
        "Phase 0 results (2026-10-01)",
        "Phase 2 API surface",
        "Phase Model Summary",
        "Phases",
        "Phased rollout: later",
        "Implementation Plan",
        "",
    ] {
        assert_eq!(mark_of(heading), None, "{heading}");
    }
}

#[test]
fn an_operator_step_is_told_from_a_sentence_about_them() {
    let step = |id: Option<&str>| Some(Mark::Step(id.map(str::to_string)));
    for (text, id) in [
        ("Operator step 5b: one more run (after step 5)", Some("5b")),
        ("Operator steps", None),
        ("Operator step: paid rerun", None),
        ("**Operator step (Scott):** label the set", None),
        ("Operator step, on the server: restart it", None),
        ("Operator steps after release: install it", None),
    ] {
        assert_eq!(mark_of(text), step(id), "{text}");
    }
    for text in [
        "Operator steps between two phases are refused",
        "Operator docs",
        "The operator step is skipped",
    ] {
        assert_eq!(mark_of(text), None, "{text}");
    }
}

#[test]
fn one_heading_can_name_several_phases() {
    for heading in [
        "Phase 5 + Phase 6: one commit",
        "Phase 1 and 2: docs",
        "Phases 12 to 30: drafts",
    ] {
        assert!(names_several_phases(heading), "{heading}");
    }
    for heading in ["Phase 1: read and write", "Phase 0 results", "Phases"] {
        assert!(!names_several_phases(heading), "{heading}");
    }
}

#[test]
fn some_sections_only_talk_about_phases() {
    for headings in [
        vec!["Alternatives Considered"],
        vec!["9. Risks and Mitigations"],
        vec!["Acceptance Criteria"],
        vec!["Implementation Plan", "Rejected phases"],
    ] {
        assert!(holds_no_phases(headings.iter().copied()), "{headings:?}");
    }
    for headings in [
        vec![],
        vec!["Proposed Solution"],
        vec!["Phase 0 results"],
        vec!["Goals", "Implementation Plan"],
    ] {
        assert!(!holds_no_phases(headings.iter().copied()), "{headings:?}");
    }
}
