#![allow(clippy::unwrap_used)]

use std::sync::Arc;

use crate::{AssembledContext, BreaksRequest, ContextBuilder, EarlierBreak, InlineContextBuilder};

/// Both as they were sent when the breaks were measured, see "What I measured"
/// in `docs/plan/2026-12-26-plan-to-trusted-branch.md`.
const MEASURED: &str = "\
You review a change that another agent wrote. The message below is what the reviewer gets.

For every test that this change adds, name one break: the smallest edit of the non-test code that removes the behaviour which that test exists to protect. The harness applies the edit, runs the whole suite, and expects that test to fail. If it stays green, the test does not protect the behaviour.

Rules:
- Take the behaviour from the Brief and the name of the test, not from what the test's body happens to check.
- Edit only non-test code. `old` is copied exactly from the file as it is after the change, and stands in that file exactly once. `new` replaces it and must compile.
- Break that one behaviour and leave the others working. Do not break the whole function or make it return nothing.
- One entry per added test. If no edit can make a test fail for the right reason, leave `old` and `new` empty and say why in `behaviour`.
";
const MEASURED_TESTS_ONLY: (&str, &str) = (
    "- Edit only non-test code. ",
    "- Edit only non-test code, also in the source files that the change does not touch. ",
);

fn strings(items: &[&str]) -> Vec<String> {
    items.iter().map(|s| s.to_string()).collect()
}

fn build(request: &BreaksRequest<'_>) -> AssembledContext {
    // As the daemon holds it, behind an `Arc`.
    Arc::new(InlineContextBuilder::new()).build_for_breaks(request).unwrap()
}

#[test]
fn the_measured_text_is_sent_word_for_word() {
    let tests = strings(&["src/walk.rs: tests::a"]);
    let request = BreaksRequest {
        review: "## Work",
        tests: &tests,
        ..BreaksRequest::default()
    };
    assert_eq!(build(&request).system_prompt, MEASURED);

    let sources = [("src/walk.rs".to_string(), "fn walk() {}\n".to_string())];
    let with_sources = BreaksRequest {
        sources: &sources,
        ..request
    };
    let (one, other) = MEASURED_TESTS_ONLY;
    assert_eq!(build(&with_sources).system_prompt, MEASURED.replace(one, other));
}

#[test]
fn the_message_is_the_review_and_the_list_of_tests() {
    let tests = strings(&["src/walk.rs: tests::a", "web/walk.test.ts: walk > takes `b`\nand c"]);
    let context = build(&BreaksRequest {
        review: "## Work\nreview me\n",
        tests: &tests,
        ..BreaksRequest::default()
    });
    assert_eq!(
        context.first_user_text().unwrap(),
        "\
## Work
review me

## New tests

The harness compared the files before and after the change. These tests are new:
```
src/walk.rs: tests::a
web/walk.test.ts: walk > takes `b`\\nand c
```

Name one break for each, and copy its line into `test`.
"
    );
}

#[test]
fn files_are_shown_in_fences_and_a_file_that_does_not_fit_is_named() {
    let unlisted = strings(&["tests/walk.sh"]);
    let left_out = strings(&["src/big.rs (90000 bytes)"]);
    let sources = [("src/walk.rs".to_string(), "/// ```\nfn walk() {}\n".to_string())];
    let own_sources = [("src/own.rs".to_string(), "fn own() {}\n".to_string())];
    let context = build(&BreaksRequest {
        review: "## Work",
        tests: &[],
        unlisted: &unlisted,
        sources: &sources,
        own_sources: &own_sources,
        left_out: &left_out,
        ..BreaksRequest::default()
    });
    assert_eq!(
        context.first_user_text().unwrap(),
        "\
## Work

## Source files that this change does not touch

The tests exercise this code, which another Work built.

### src/walk.rs
````
/// ```
fn walk() {}
````

## Source files in which this change only touches tests or comments

### src/own.rs
```
fn own() {}
```

Source files that are not shown, because they did not fit:
```
src/big.rs (90000 bytes)
```

## New tests

The harness cannot list the tests in these files. Find the ones that this change adds, and name one break for each:
```
tests/walk.sh
```

"
    );
}

#[test]
fn what_an_earlier_review_left_has_its_own_sections() {
    let earlier = |name: &str| {
        [EarlierBreak {
            test: format!("src/walk.rs: tests::{name}\n## x"),
            behaviour: format!("{name}\n## heading"),
            detail: format!("detail of {name}\n"),
        }]
    };
    let (misfits, lost, green) = (earlier("old_edit"), earlier("gone"), earlier("again"));
    let context = build(&BreaksRequest {
        review: "## Work",
        misfits: &misfits,
        lost: &lost,
        green: &green,
        others_settled: true,
        ..BreaksRequest::default()
    });
    let text = context.first_user_text().unwrap();
    assert!(!text.contains("## New tests"), "{text}");
    let sections: Vec<&str> = text.split("\n## ").collect();
    let find = |heading: &str| *sections.iter().find(|s| s.starts_with(heading)).unwrap();
    for (heading, name, field) in [
        ("Breaks that no longer work", "old_edit", "same behaviour"),
        ("Behaviours that lost their test", "gone", "`replaces`"),
        ("Breaks that are still green", "again", "`withdrawn`"),
    ] {
        let section = find(heading);
        assert!(section.contains(field), "{section}");
        assert!(
            section.contains(&format!("```\nsrc/walk.rs: tests::{name}\\n## x\n```\n")),
            "{section}"
        );
        assert!(section.contains(&format!("```\n{name}")), "{section}");
        assert!(
            text.contains(&format!("## heading\n```\n\ndetail of {name}\n")),
            "{text}"
        );
    }
    assert!(text.contains("an entry for it is ignored"), "{text}");
}
