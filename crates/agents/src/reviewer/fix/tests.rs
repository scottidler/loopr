use super::*;

/// As the store has it: the issues of a review as the reason of an attempt.
#[test]
fn the_tests_are_read_from_the_words_of_the_issues() {
    let issue = |test: &str| format!("- error: {}{test}. {RULE}\n", GONE[0]);
    let reason = format!(
        "the review\n{}{}",
        issue("tests/a.rs: it_is_a.b"),
        issue("b.py: test_b")
    );
    assert_eq!(tests_asked_back(&reason), ["tests/a.rs: it_is_a.b", "b.py: test_b"]);
    let cut = &reason[..reason.len() - RULE.len()];
    // A reason is capped, so the last name can have a rest behind it.
    assert!(tests_asked_back(cut)[1].starts_with("b.py: test_b"));
    assert!(tests_asked_back("the file is still there").is_empty());
}
