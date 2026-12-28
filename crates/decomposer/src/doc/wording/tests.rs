use super::{before_the_approval, is_finished, is_none, says_no_code, waits_for_a_yes};

#[test]
fn a_phase_without_code_says_so_in_a_statement() {
    for text in [
        "Zero code.",
        "Zero repo code. Scratch files only.",
        "curl the endpoint with a token, zero code",
        "Phase 0: Prove the token (zero code)",
        "Prove the flag with zero code",
        "Zero code in the repo. Run the probe",
        "No repo code.",
        "This phase builds nothing.",
        "This phase has no code, only a decision",
    ] {
        assert!(says_no_code(text).is_some(), "{text}");
    }
    for text in [
        "Move it into the zero-code phase",
        "No code reads the old field any more",
        "Set the two knobs in the config file, no code",
        "This costs zero code changes",
        "A dry run builds nothing",
    ] {
        assert_eq!(says_no_code(text), None, "{text}");
    }
}

#[test]
fn a_phase_that_waits_for_a_person_is_found() {
    for text in [
        "Push the branch, on the author's yes.",
        "Run it with the author\u{2019}s explicit approval",
        "Ship on Anna's explicit go-ahead",
        "Update the wiki (gated on approval)",
        "Publish only on his approval",
        "Blocked on owner sign-off",
        "Anna confirms that the page draws",
        "The operator approves the list",
        "Approval required before starting",
        "Approval is needed first",
        "Requires approval:",
    ] {
        assert!(waits_for_a_yes(text, Some("anna")).is_some(), "{text}");
    }
    for text in [
        "Print yes when the check passes",
        "The operator confirms the dialog with Enter",
        "Rename the approval field",
        "Bob confirms the test plan",
    ] {
        assert_eq!(waits_for_a_yes(text, Some("anna")), None, "{text}");
    }
}

#[test]
fn a_phase_that_waits_until_somebody_has_approved_it_is_found() {
    for text in [
        "Do not start until approved by the author.",
        "Do not start until the author has approved it",
        "Must be approved by Anna before it runs",
        "Stop here until Anna says yes",
        "Run it once signed off by the owner",
        "Only when it has been explicitly approved by Anna",
        "The list is approved by the operator before the second task",
        "Not without being signed off by Bob",
        "Wait until Bob has signed off",
        "The author has to approve the list first",
        "Hold this until I approve it",
        "Start it after Anna has given her OK",
        "Go on when the owner gives the go-ahead",
        "Do not run it until approved",
        "Nothing is sent until the list is approved.",
        "Wait until it has been signed off by legal",
        "Never merge it unless the security team has approved it",
    ] {
        assert!(waits_for_a_yes(text, Some("anna")).is_some(), "{text}");
    }
}

#[test]
fn what_a_program_or_a_record_says_about_an_approval_waits_for_nobody() {
    for text in [
        "An approved request is stored",
        "Approved by author: one paid run (2026-12-26)",
        "The list was approved by the author on Monday",
        "Once approved, the request is stored",
        "Store the request once it is approved by the server",
        "Wait until `status` is `approved`",
        "A Bundle must be approved by the Reviewer before the merge",
        "Print the requests that must be approved by an admin",
        "After the migration, run the steps approved by the author",
        "Test that a request is not sent until it is approved",
        "Do not store an approved request twice",
        "Loop until the user says yes",
        "Until the build is green, show who approved it",
        "Do not wait. Print the approved ones",
        "Once done, use the list that was approved by the author",
    ] {
        assert_eq!(waits_for_a_yes(text, Some("anna")), None, "{text}");
    }
}

fn is_approved(text: &str) -> bool {
    before_the_approval(text).is_some()
}

#[test]
fn an_approval_needs_the_action_and_a_date() {
    assert!(is_approved(
        "**Approved by author: one paid run, capped at $5 (2026-12-26)**"
    ));
    assert!(is_approved("Approved by author: one run (the third) (2026-12-26)"));
    for text in [
        "Approved by author: (2026-12-26)",
        "Approved by author: one run",
        "Approved by author: one run (the third)",
        "Approved (2026-12-26)",
        "Write \"Approved by author: one run (2026-12-26)\" into the phase",
        "`Approved by author: one run (2026-12-26)`",
    ] {
        assert!(!before_the_approval(text).is_some(), "{text}");
    }
}

#[test]
fn no_open_question_can_be_written_in_a_few_ways() {
    for text in [
        "None.",
        "none",
        "(none)",
        "_None._",
        "N/A",
        "<!-- one bullet each -->",
        "None. <!-- x -->",
    ] {
        assert!(is_none(text), "{text}");
    }
    for text in ["None of them is closed", "None blocking.", "Which port?"] {
        assert!(!is_none(text), "{text}");
    }
}

#[test]
fn a_finished_status_is_not_a_status_that_mentions_it() {
    for status in [
        "Implemented",
        "IMPLEMENTED (v1.2)",
        "Superseded by `x.md`",
        "Draft, shape SUPERSEDED (see below)",
    ] {
        assert!(is_finished(status), "{status}");
    }
    for status in [
        "In Review",
        "Approved",
        "Not implemented",
        "Draft. The old one was implemented",
        "",
    ] {
        assert!(!is_finished(status), "{status}");
    }
}
