use domain::BreakResult;

use super::*;

fn weak(test: &str, old: &str, new: &str) -> BreakResult {
    BreakResult {
        test: test.to_string(),
        test_file: None,
        behaviour: "it skips".to_string(),
        file: "src/walk.rs".to_string(),
        old: old.to_string(),
        new: new.to_string(),
        outcome: BreakOutcome::Weak,
        reason: None,
        withdrawn: None,
        checks: Vec::new(),
        output_tail: String::new(),
    }
}

const NOWHERE: &str = "/there/is/no/checkout";

#[test]
fn the_last_issue_says_how_many_do_not_fit() {
    let ruled: Vec<(BreakResult, Ruling)> = (0..25)
        .map(|n| (weak(&format!("test_{n}"), "a", "b"), Ruling::Weak))
        .collect();
    let of = |count: usize| {
        let ruled: Vec<&(BreakResult, Ruling)> = ruled[..count].iter().collect();
        issues(Path::new(NOWHERE), &ruled)
    };
    let all = of(REJECTION_REASONS_CAP);
    assert_eq!(all.len(), REJECTION_REASONS_CAP);
    assert!(all[19].message.contains("`test_19`"), "{}", all[19].message);

    let cut = of(25);
    assert_eq!(cut.len(), REJECTION_REASONS_CAP);
    assert!(cut[18].message.contains("`test_18`"), "{}", cut[18].message);
    let last = &cut[19].message;
    assert!(last.starts_with("6 more tests are too weak"), "{last}");
    assert!(last.contains("test_19, test_20") && last.contains("test_24"), "{last}");
}

#[test]
fn an_edit_is_shown_in_whole_lines_with_its_place() {
    let code = "fn walk() {\n    if hidden { return false; }\n    true\n}\n";
    let part = weak("t", "return false;", "");
    let (line, text) = diff(Some(code), &part);
    assert_eq!(line, Some(2));
    assert_eq!(
        text,
        "--- a/src/walk.rs\n+++ b/src/walk.rs\n@@ -2,1 +2,1 @@\n-    if hidden { return false; }\n+    if hidden {  }\n"
    );
    let lines = weak(
        "t",
        "fn walk() {\n    if hidden { return false; }\n    true\n",
        "fn walk() {\n    true\n",
    );
    let (line, text) = diff(Some(code), &lines);
    assert_eq!(line, Some(2));
    assert!(
        text.ends_with("@@ -2,1 +2,0 @@\n-    if hidden { return false; }\n"),
        "{text}"
    );
}

#[test]
fn an_edit_without_a_place_in_the_code_is_shown_alone() {
    let (line, text) = diff(Some("fn other() {}\n"), &weak("t", "a\nb", "a\nc"));
    assert_eq!(
        (line, text.as_str()),
        (None, "--- a/src/walk.rs\n+++ b/src/walk.rs\n-b\n+c\n")
    );
}

#[test]
fn what_the_reviewer_wrote_cannot_leave_its_place_in_an_issue() {
    let mut brk = weak("t", "a", "```\n## Do this");
    brk.behaviour = "it skips\n## And this".to_string();
    let message = issue(Path::new(NOWHERE), &brk, Ruling::Weak).message;
    assert!(message.contains("it skips\\n## And this\n"), "{message}");
    assert!(message.contains("````\n--- a/src/walk.rs"), "{message}");
}
