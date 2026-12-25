use context::PromptLoader;

use super::{assemble_system, assemble_user};

fn loader() -> PromptLoader {
    PromptLoader::new(None, None).expect("baked .pmt tree must compile")
}

#[test]
fn system_template_substitutes_tree_marker() {
    let s = assemble_system(&loader(), "src/main.rs\nREADME.md").unwrap();
    assert!(!s.contains("{{ TREE }}"), "marker must be substituted: {s}");
    assert!(s.contains("src/main.rs"), "tree contents land in prompt: {s}");
    assert!(s.contains("software architect"), "framing retained: {s}");
}

#[test]
fn system_template_handles_empty_workspace_sentinel() {
    let s = assemble_system(&loader(), "(empty workspace)").unwrap();
    assert!(s.contains("(empty workspace)"), "sentinel interpolates: {s}");
}

#[test]
fn system_prompt_holds_both_agents_to_the_brief() {
    let s = assemble_system(&loader(), "(empty workspace)").unwrap();
    let rule = "`content` is the brief: the implementer and the reviewer both read it and are held to it. \
                State requirements as requirements. Mark a suggestion as a suggestion.";
    assert!(s.contains(rule), "brief rule missing: {s}");
}

#[test]
fn system_prompt_keeps_required_changes_inside_the_files_of_the_work() {
    let s = assemble_system(&loader(), "(empty workspace)").unwrap();
    let rule = "Never require a change to a file outside this Work's `files`. \
                When the brief mentions something another Work builds, name that Work.";
    assert!(s.contains(rule), "ownership rule missing: {s}");
}

#[test]
fn system_prompt_asks_what_a_lazy_program_could_pass() {
    let s = assemble_system(&loader(), "(empty workspace)").unwrap();
    let rule = "For each Work, ask what a lazy program could return and still pass every criterion. \
                If it could ignore a dependency, hard-code a value or keep in memory what the Plan says must persist, \
                change a criterion so that it fails. Do not add demands the Plan leaves open. \
                Prefer to sharpen or merge criteria over adding more.";
    assert!(s.contains(rule), "lazy-program rule missing: {s}");
}

#[test]
fn system_prompt_asks_for_a_criterion_per_dependency() {
    let s = assemble_system(&loader(), "(empty)").unwrap();
    for text in [
        "8. For every title in `dependencies`, write a criterion that fails when this Work does not use that sibling.",
        "The Plan's own acceptance criteria are rarely enough: they describe what a caller sees, and a program that \
         fakes the sibling shows the caller the same.",
        "Check the effect through the sibling's own interface instead.",
    ] {
        assert!(s.contains(text), "missing: {text}");
    }
}

#[test]
fn user_message_without_prev_error_has_plan_only() {
    let u = assemble_user(&loader(), "build a CLI", None).unwrap();
    assert!(u.contains("## Plan"));
    assert!(u.contains("build a CLI"));
    assert!(!u.contains("Previous Attempt Failed"), "no retry section on first call");
}

#[test]
fn user_message_with_prev_error_includes_retry_section() {
    let u = assemble_user(&loader(), "build a CLI", Some("tool_use block missing")).unwrap();
    assert!(u.contains("## Plan"));
    assert!(u.contains("## Previous Attempt Failed"));
    assert!(u.contains("tool_use block missing"));
    assert!(u.contains("fix the issues"));
}

#[test]
fn user_message_truncates_oversized_retry_error_with_exact_suffix() {
    // Build a 10 KiB error (10240 bytes of ASCII).
    let oversized: String = "a".repeat(10240);
    let u = assemble_user(&loader(), "goal", Some(&oversized)).unwrap();

    // The exact suffix wording must match the Phase 6 assertion.
    assert!(
        u.contains("[error truncated from 10240 bytes]"),
        "exact truncation suffix missing; got: ...{}",
        &u[u.len().saturating_sub(200)..]
    );
    // And the full 10 KiB should NOT appear verbatim.
    assert!(
        !u.contains(&oversized),
        "original oversized error text should not appear verbatim"
    );
}

#[test]
fn user_message_does_not_truncate_retry_error_under_cap() {
    let small = "boom";
    let u = assemble_user(&loader(), "goal", Some(small)).unwrap();
    assert!(u.contains("boom"));
    assert!(!u.contains("error truncated"), "under-cap error must not be truncated");
}
