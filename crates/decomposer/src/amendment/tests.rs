#![allow(clippy::unwrap_used)]

use super::*;
use crate::numbered_plan;

const REPO: &str = "acme/tool";

const DOC: &str = "\
# Planning Doc: A tool

**Status:** Draft
**Mood:** good

## Goals

- It works

## Design

- One file
  on two lines
- A parent that says something.
  - its child
    1. its grandchild

A paragraph.

| a | b |
|---|---|
| 1 | 2 |

```
code

  more
```

> a quote

1. first
2. second
3.  [ ] third

Words above a list

- in the list

* a star
+ \ta plus

## Implementation Plan

### Phase 1: Build it

**Model:** opus

- Write the file
- Read the file
- **Success criteria:**
  - It builds

## Acceptance Criteria

- [ ] `make` exits 0
  - Observed on main: it exits 2
- [x] `make test` exits 0
  - Observed on main: it exits 2
  - Also in the evening
- [ ] `make lint` exits 0
  - Observed on main:
    - it exits 2

## Notes

- the last one";

const RIKI: &str = include_str!("../../tests/fixtures/riki-git-output-plan.md");
const DOCS: [(&str, &str); 4] = [
    ("claude", include_str!("../../tests/fixtures/doc/claude.md")),
    ("riki", include_str!("../../tests/fixtures/doc/riki.md")),
    ("second-brain", include_str!("../../tests/fixtures/doc/second-brain.md")),
    ("the recorded case", RIKI),
];

fn number(doc: &str, text: &str) -> usize {
    let items = plan_items(doc);
    let found = items.iter().find(|item| item.text.contains(text));
    found.unwrap_or_else(|| panic!("no item has {text:?}")).number
}

fn proposed(doc: &str, old: &str, new: &str) -> ProposedChange {
    ProposedChange {
        item: number(doc, old),
        text: new.to_string(),
    }
}

fn change(doc: &str, old: &str, new: &str) -> Result<Applied, Fault> {
    apply(doc, REPO, &[proposed(doc, old, new)])
}

/// That `new` is `old` with these changes, without the eyes of `apply`.
fn assert_only_changed(old: &str, applied: &Applied, name: &str) {
    let (before, after) = (plan_items(old), plan_items(&applied.text));
    assert_eq!(before.len(), after.len(), "{name}");
    for (was, now) in before.iter().zip(&after) {
        let change = applied.changes.iter().find(|c| c.item == was.number);
        assert_eq!(change.map_or(&was.text, |c| &c.was), &was.text, "{name}");
        assert_eq!(change.map_or(&was.text, |c| &c.now), &now.text, "{name}");
        assert_eq!(
            (was.number, was.kind, &was.headings),
            (now.number, now.kind, &now.headings)
        );
        // The last one before it with these words is the one that it stands under.
        let renamed = |text: &String| {
            let parent = before[..was.number - 1].iter().rfind(|i| i.text == *text);
            let change = parent.and_then(|p| applied.changes.iter().find(|c| c.item == p.number));
            change.map_or(text.clone(), |c| c.now.clone())
        };
        let context: Vec<String> = was.context.iter().map(renamed).collect();
        assert_eq!(context, now.context, "{name} [{}]", was.number);
    }
    // What is in no item, such as a blank line, a heading, or a checkbox.
    let others = |text: &str, items: &[PlanItem]| -> Vec<String> {
        let is_changed = |line: usize| {
            let item = items.iter().find(|i| i.lines.contains(&line));
            item.is_some_and(|i| applied.changes.iter().any(|c| c.item == i.number))
        };
        let lines = text.split_inclusive('\n').enumerate();
        lines
            .filter(|(at, _)| !is_changed(at + 1))
            .map(|(_, line)| line.to_string())
            .collect()
    };
    assert_eq!(others(old, &before), others(&applied.text, &after), "{name}");
}

#[test]
fn every_kind_of_item_can_be_changed() {
    for (old, new, written) in [
        (
            "One file",
            "Two files.\nOn two lines.",
            "- Two files.\n  On two lines.\n- A parent",
        ),
        ("its grandchild", "another", "  - its child\n    1. another\n"),
        ("A paragraph", "Another one.", "\n\nAnother one.\n\n"),
        (
            "| a | b |",
            "| a | c |\n|---|---|\n| 1 | 3 |\n| 2 | 4 |",
            "\n\n| a | c |\n|---|---|\n| 1 | 3 |\n| 2 | 4 |\n\n",
        ),
        (
            "code",
            "```rust\nother  \n\n\n    x\n```",
            "\n\n```rust\nother  \n\n\n    x\n```\n\n",
        ),
        ("a quote", "> another\n> quote", "\n\n> another\n> quote\n\n"),
        ("1. first", "another", "\n\n1. another\n2. second\n"),
        (
            "2. second",
            "another\nline",
            "1. first\n2. another\n   line\n3.  [ ] third",
        ),
        ("third", "fourth", "\n3.  [ ] fourth\n"),
        ("a star", "two stars", "\n* two stars\n+ \ta plus"),
        ("a plus", "minus\nline", "\n+ \tminus\n   line\n\n"),
        (
            "It builds",
            "It builds without a warning.",
            "\n  - It builds without a warning.\n",
        ),
        (
            "Write the file",
            "Write two files",
            "- Write two files\n- Read the file",
        ),
        ("It works", "It works well", "\n\n- It works well\n\n"),
        (
            "**Status:**",
            "**Status:** Draft\n**Mood:** bad",
            "\n\n**Status:** Draft\n**Mood:** bad\n\n",
        ),
        ("the last one", "the very last one", "\n\n- the very last one"),
    ] {
        let applied = change(DOC, old, new).unwrap_or_else(|fault| panic!("{old}: {fault}"));
        assert!(applied.text.contains(written), "{old}:\n{}", applied.text);
        assert_only_changed(DOC, &applied, old);
        assert_ne!(applied.text, DOC);
    }
}

#[test]
fn several_changes_are_applied_together() {
    let changes = [
        proposed(DOC, "the last one", "one line\nand another"),
        proposed(DOC, "One file", "Two files"),
        proposed(DOC, "| a | b |", "| a |\n|---|\n| 1 |\n| 2 |"),
    ];
    let applied = apply(DOC, REPO, &changes).unwrap();
    assert_only_changed(DOC, &applied, "several");
    let items: Vec<usize> = applied.changes.iter().map(|c| c.item).collect();
    assert!(items.is_sorted() && items.len() == 3, "{items:?}");
}

/// Each item of four real docs gets other words by itself.
#[test]
fn nothing_but_the_named_item_differs_in_four_docs() {
    std::thread::scope(|scope| {
        for (name, doc) in DOCS {
            scope.spawn(move || change_each_item_of(name, doc));
        }
    });
}

fn change_each_item_of(name: &str, doc: &str) {
    let mut taken = 0;
    let items = plan_items(doc);
    for item in &items {
        let number = item.number;
        let words = &item.text[number_in(doc, item).len()..];
        let text = match item.kind {
            ItemKind::Heading => continue,
            ItemKind::Entry | ItemKind::Paragraph => format!("{words} And more\nof it."),
            ItemKind::Table => format!("{words}\n| x | y |"),
            ItemKind::Quote => format!("{words}\n> more"),
            ItemKind::Fence => words.replacen('\n', "\nmore  \n\n", 1),
        };
        match apply(doc, REPO, &[ProposedChange { item: number, text }]) {
            Ok(applied) => {
                assert_eq!(applied.changes.len(), 1);
                assert_ne!(applied.changes[0].was, applied.changes[0].now);
                assert_only_changed(doc, &applied, &format!("{name} [{number}]"));
                taken += 1;
            }
            Err(Fault::HasItemsUnder { .. }) => {}
            // The model of a phase, and "None." under the open questions, are no free words.
            Err(Fault::OtherPhases) if words.contains("**Model:**") => {}
            Err(Fault::NewUnreadable(_)) if words.to_lowercase().contains("none") => {}
            Err(fault) => panic!("{name} [{number}] {words:?}: {fault}"),
        }
    }
    assert!(taken * 10 > items.len() * 7, "{name}: only {taken} of {}", items.len());
}

fn assert_refused(old: &str, new: &str, is_right: impl Fn(&Fault) -> bool) {
    let fault = change(DOC, old, new).unwrap_err();
    assert!(is_right(&fault), "{old} -> {new}: {fault:?}");
}

#[test]
fn a_text_that_makes_two_items_of_one_is_refused() {
    let first = number(DOC, "One file");
    for new in [
        "One.\n- and another",
        "One.\n\nAnd a paragraph.",
        "One.\n1. and another",
        "One.\n```\nx\n```",
    ] {
        assert_refused(
            "One file",
            new,
            |f| matches!(f, Fault::OtherCount { first: at, .. } if *at == first),
        );
    }
    assert_refused("code", "```\na\n```\nb\n```\nc\n```", |f| {
        matches!(f, Fault::OtherCount { .. })
    });
}

#[test]
fn a_text_that_ends_or_leaves_open_its_fence_is_refused() {
    assert_refused("code", "```\na\n```\nb", |f| matches!(f, Fault::OpenFence(_)));
    assert_refused("code", "```\na\n```\nb\n```", |f| matches!(f, Fault::OtherCount { .. }));
    assert_refused("code", "```\na", |f| matches!(f, Fault::OpenFence(_)));
    assert_refused("code", "```", |f| matches!(f, Fault::OpenFence(_)));
    // To Markdown this is a line of the code.
    assert_refused("code", "```\na\n        ```", |f| matches!(f, Fault::OpenFence(_)));
}

#[test]
fn a_text_that_adds_a_heading_is_refused() {
    for new in [
        "A paragraph.\n\n## Goals\n\nNone",
        "A paragraph.\n## Design",
        "## Design",
        "A paragraph.\n###### x",
    ] {
        assert!(change(DOC, "A paragraph", new).is_err(), "{new}");
    }
    assert_refused("A paragraph", "Another\n---", |f| {
        matches!(f, Fault::UnderlinedHeading(_))
    });
    assert_refused("A paragraph", "Another\n***", |f| matches!(f, Fault::OtherWords { .. }));
}

#[test]
fn a_text_that_turns_a_task_into_something_else_is_refused() {
    for new in [
        "**Success criteria:** it is written",
        "Approved by author: yes (2026-12-31)",
        "**Model:** sonnet",
        "Observed on main: it is written",
        "**Goal:** it is written",
        "Operator step: write it",
    ] {
        let fault = change(DOC, "Write the file", new).unwrap_err();
        assert!(
            matches!(fault, Fault::OtherRow(_) | Fault::OtherPhases),
            "{new}: {fault:?}"
        );
    }
    // One of the record's own words does it, also on a later line.
    assert_refused("Write the file", "Write it\nObserved by hand, red", |f| {
        matches!(f, Fault::OtherRow(_))
    });
    assert_refused("A paragraph", "**Goals**", |f| matches!(f, Fault::OtherRow(_)));
    // The author may reword a promise, and it has to stay one.
    assert_refused("It works", "Observed on main: it works", |f| {
        matches!(f, Fault::OtherRow(_))
    });
    assert_refused("**Status:**", "**Mood:** good", |f| matches!(f, Fault::OtherRow(_)));
}

#[test]
fn a_text_with_a_mark_is_refused() {
    for new in ["- One", "* One", "+ One", "1. One", "2) One", "  - One", "-"] {
        assert_refused("One file", new, |f| matches!(f, Fault::Mark(_)));
    }
    assert_refused("2. second", "2. another", |f| matches!(f, Fault::Mark(_)));
    // It would be read as a checkbox of the entry.
    assert_refused("One file", "[x] One", |f| matches!(f, Fault::OtherWords { .. }));
}

#[test]
fn an_item_with_items_under_it_is_refused() {
    let child = number(DOC, "its child");
    assert_refused(
        "A parent",
        "Another one.",
        |f| matches!(f, Fault::HasItemsUnder { under, .. } if *under == child),
    );
    assert_refused("its child", "another", |f| matches!(f, Fault::HasItemsUnder { .. }));
    // A paragraph right above a list stands in the context of its entries too.
    assert_refused("Words above", "Others", |f| matches!(f, Fault::HasItemsUnder { .. }));
}

#[test]
fn a_criterion_with_only_its_observation_under_it_can_be_changed() {
    let applied = change(DOC, "`make` exits 0", "`make all` exits 0").unwrap();
    assert_only_changed(DOC, &applied, "criterion");
    let items = plan_items(&applied.text);
    assert_eq!(items[number(DOC, "`make` exits 0")].context, ["`make all` exits 0"]);
    assert!(
        applied
            .text
            .contains("- [ ] `make all` exits 0\n  - Observed on main: it exits 2\n")
    );

    let second = number(DOC, "Also in the evening");
    assert_refused(
        "`make test`",
        "x",
        |f| matches!(f, Fault::HasItemsUnder { under, .. } if *under == second),
    );
    // "it exits 2" says by itself not that it was observed.
    assert_refused("`make lint`", "x", |f| matches!(f, Fault::HasItemsUnder { .. }));
}

#[test]
fn only_the_parent_with_the_children_counts_when_two_have_the_same_words() {
    let doc = DOC
        .replace("- its child\n", "- its child\n  - A parent that says something.\n")
        .replace(
            "- One file\n  on two lines\n",
            "- A parent that says something.\n- One file\n",
        );
    let first = number(&doc, "A parent that says something.");
    let text = "Something else.".to_string();
    let applied = apply(&doc, REPO, &[ProposedChange { item: first, text }]).unwrap();
    assert!(
        applied
            .text
            .contains("- Something else.\n- One file\n- A parent that says something.\n  - its child")
    );
    let other = plan_items(&applied.text)
        .into_iter()
        .find(|i| i.text == "its child")
        .unwrap();
    assert_eq!(other.context, ["A parent that says something."]);
}

#[test]
fn a_change_that_is_none_is_refused() {
    let item = number(DOC, "One file");
    let change = |item: usize, text: &str| ProposedChange {
        item,
        text: text.to_string(),
    };
    assert_eq!(apply(DOC, REPO, &[]), Err(Fault::NoChange));
    for number in [0, 999] {
        assert_eq!(
            apply(DOC, REPO, &[change(number, "x")]),
            Err(Fault::UnknownItem(number))
        );
    }
    let twice = [change(item, "x"), change(1, "x"), change(item, "y")];
    assert_eq!(apply(DOC, REPO, &twice), Err(Fault::NamedTwice(item)));
    assert_eq!(apply(DOC, REPO, &[change(item, " \n ")]), Err(Fault::Empty(item)));
    let same = change(item, "One file  \r\non two lines\n");
    assert_eq!(apply(DOC, REPO, &[same]), Err(Fault::SameText(item)));
    let second = number(DOC, "2. second");
    assert_eq!(
        apply(DOC, REPO, &[change(second, "second")]),
        Err(Fault::SameText(second))
    );
}

#[test]
fn a_heading_and_a_plan_that_cannot_be_read_are_refused() {
    let doc = DOC.replace("## Notes", "## Empty\n\n## Notes");
    let change = [ProposedChange {
        item: number(&doc, "Empty"),
        text: "Full".to_string(),
    }];
    assert_eq!(apply(&doc, REPO, &change), Err(Fault::Heading(change[0].item)));
    assert!(matches!(apply("words", REPO, &change), Err(Fault::Unreadable(_))));
    assert_refused("**Status:**", "**Status:** Implemented", |f| {
        matches!(f, Fault::NewUnreadable(_))
    });
}

#[test]
fn a_text_that_hides_something_is_refused() {
    for new in ["One\r## Goals\rNone", "One\u{1b}[8m", "One\u{0}", "One \u{202e}owt"] {
        assert_refused("One file", new, |f| matches!(f, Fault::ControlCharacter(_)));
    }
    assert_refused("A paragraph", "<!-- what follows", |f| {
        matches!(f, Fault::OpenComment(_))
    });
    assert!(change(DOC, "A paragraph", "Words. <!-- a note -->").is_ok());
}

#[test]
fn line_endings_and_the_end_of_the_doc_stay() {
    let doc = DOC.replace('\n', "\r\n");
    for (old, new) in [
        ("One file", "Two\nlines"),
        ("code", "```\na\n\nb\n```"),
        ("the last one", "the\nend"),
    ] {
        let applied = change(&doc, old, new).unwrap();
        assert_only_changed(&doc, &applied, old);
        assert_eq!(
            applied.text.matches('\n').count(),
            applied.text.matches("\r\n").count(),
            "{old}"
        );
        assert!(!applied.text.ends_with('\n'), "{old}");
        // The same change in the same doc with the other line endings.
        assert_eq!(applied.text.replace("\r\n", "\n"), change(DOC, old, new).unwrap().text);
    }
}

#[test]
fn between_finds_the_changes_that_apply_makes() {
    let changes = [
        proposed(DOC, "One file", "Two files\n  with an indent"),
        proposed(DOC, "code", "```\nother\n\n  x\n```"),
        proposed(DOC, "2. second", "another"),
        proposed(DOC, "third", "fourth"),
        proposed(DOC, "`make` exits 0", "`make all` exits 0"),
    ];
    let applied = apply(DOC, REPO, &changes).unwrap();
    let found = between(DOC, &applied.text, REPO).unwrap();
    assert_eq!(found, changes);
    assert_eq!(apply(DOC, REPO, &found).unwrap(), applied);
    // And the way back.
    let back = between(&applied.text, DOC, REPO).unwrap();
    assert_eq!(apply(&applied.text, REPO, &back).unwrap().text, DOC);
}

#[test]
fn a_numbered_entry_keeps_its_number() {
    let applied = change(DOC, "2. second", "another").unwrap();
    let change = &applied.changes[0];
    assert_eq!((change.was.as_str(), change.now.as_str()), ("2. second", "2. another"));
    let found = between(DOC, &applied.text, REPO).unwrap();
    assert_eq!(found, [proposed(DOC, "2. second", "another")]);

    let second = number(DOC, "2. second");
    for other in ["4. second", "2) second", "- second", "4. another"] {
        let doc = DOC.replace("2. second", other);
        assert_eq!(between(DOC, &doc, REPO), Err(Fault::OtherNumber(second)), "{other}");
    }
}

#[test]
fn between_names_the_first_item_that_differs() {
    let paragraph = number(DOC, "A paragraph");
    let more = DOC.replace("A paragraph.\n", "A paragraph.\n\nOne more.\n");
    let fault = between(DOC, &more, REPO).unwrap_err();
    assert!(
        matches!(fault, Fault::OtherCount { first, .. } if first == paragraph + 1),
        "{fault:?}"
    );

    let fewer = DOC.replace("A paragraph.\n\n", "");
    let fault = between(DOC, &fewer, REPO).unwrap_err();
    assert!(
        matches!(fault, Fault::OtherCount { first, .. } if first == paragraph),
        "{fault:?}"
    );

    let renamed = DOC.replace("## Design", "## Draft");
    let first = number(DOC, "One file");
    assert_eq!(between(DOC, &renamed, REPO), Err(Fault::OtherPlace(first)));
    let criteria = DOC.replace("**Success criteria:**", "**Success criteria of it:**");
    assert!(matches!(
        between(DOC, &criteria, REPO),
        Err(Fault::OtherPlace(_) | Fault::OtherPhases)
    ));
    let phase = DOC.replace("Phase 1: Build it", "Phase 1: Burn it");
    assert!(matches!(between(DOC, &phase, REPO), Err(Fault::OtherPlace(_))));
}

#[test]
fn between_refuses_what_is_no_change_of_words() {
    assert_eq!(between(DOC, DOC, REPO), Err(Fault::NoChange));
    let only_form = DOC.replace("- [ ]", "- [x]").replace("\n\n- ", "\n\n\n- ");
    assert_eq!(between(DOC, &only_form, REPO), Err(Fault::NoChange));
    assert!(matches!(between("words", DOC, REPO), Err(Fault::Unreadable(_))));
    let task = DOC.replace("- Write the file", "- Observed on main: nothing");
    assert!(matches!(
        between(DOC, &task, REPO),
        Err(Fault::OtherRow(_) | Fault::OtherPhases)
    ));
}

/// The changes of the trial of Phase 0, with the numbers that the Director gave.
#[test]
fn the_recorded_change_can_be_applied() {
    let changes = [22, 27].map(|item| ProposedChange {
        item,
        text: match item {
            27 => "| Response | After |\n|---|---|\n| 502 | the `!` line |".to_string(),
            _ => "**What the browser sees of a push.** The `!` line, and nothing else.".to_string(),
        },
    });
    let applied = apply(RIKI, "scottidler/riki", &changes).unwrap();
    assert_only_changed(RIKI, &applied, "riki");
    assert!(numbered_plan(&applied.text).contains("[22] - **What the browser sees of a push.** The `!` line"));
}

/// `Plan.doc` has the titles of the steps, and the author can give one other words.
#[test]
fn the_new_doc_has_the_new_words_of_an_operator_step() {
    let doc = "# A shop\n\n## Goals\n- It sells\n\n## Implementation Plan\n\n### Phase 1: Build\n- Write `a`\n\
               - **Success criteria:** `cat a` prints it\n- Operator step: open the shop\n";
    let item = plan_items(doc)
        .into_iter()
        .find(|i| i.text == "Operator step: open the shop")
        .unwrap();
    let change = ProposedChange {
        item: item.number,
        text: "Operator step: open both shops".to_string(),
    };
    let before = crate::read_doc(doc, REPO).unwrap().source(REPO);
    let after = apply(doc, REPO, &[change]).unwrap().doc;
    assert_ne!(before, after);
    assert_eq!(after.steps_after, ["Operator step: open both shops"]);
    assert_eq!(
        (after.title, after.repo, after.phases),
        (before.title, before.repo, before.phases)
    );
}

/// The head of the plan from the review of Phase 3, with this label in front of its first item.
fn labelled(label: &str) -> String {
    format!(
        "# Backup\n\n**1.** {label}: Keep every backup.\n\n## Goals\n\n- List backups.\n\n## Design\n\nStorage \
         details.\n\n## Implementation Plan\n\n### Phase 1: Build it\n\n- Write the file\n- **Success criteria:**\n  \
         - It builds\n"
    )
}

/// The audit reads the whole text before the colon, however long it is.
#[test]
fn what_binds_under_a_long_label_is_the_authors_and_stays_what_it_is() {
    let goal = "The main goal of this project";
    for label in [
        goal,
        "The final decision of this project",
        "The main non-goal of this project",
    ] {
        let doc = labelled(label);
        let bound = crate::binding_sentences(&doc, &[]);
        assert!(bound.iter().any(|s| s.number == 1), "{label}");
        assert_eq!(protected(&doc, REPO, &[1, 3]), [1], "{label}");
    }
    // Both bind as a rule, and they say the opposite. Not even the author turns one into the other.
    for (from, to) in [
        (goal, "The main non-goal of this project"),
        ("The main non-goal of this project", goal),
    ] {
        let text = format!("**1.** {to}: Keep every backup.");
        let proposed = [ProposedChange { item: 1, text }];
        assert_eq!(
            apply(&labelled(from), REPO, &proposed).unwrap_err(),
            Fault::OtherRow(1),
            "{from}"
        );
    }
}

/// Loopr reads it as a paragraph, and Markdown as a heading.
#[test]
fn a_text_that_underlines_a_heading_is_refused() {
    for (old, new) in [
        ("A paragraph.", "A paragraph.\n==="),
        ("A paragraph.", "A paragraph.\n  =  "),
        ("A paragraph.", "More.\nA paragraph.\n--\nMore."),
        ("> a quote", "> a quote\n> ==="),
        ("One file", "One file\n==="),
    ] {
        assert!(
            matches!(change(DOC, old, new), Err(Fault::UnderlinedHeading(_))),
            "{new:?}: {:?}",
            change(DOC, old, new)
        );
    }
    // In code it is code, and one that was there is the author's.
    change(DOC, "code", "```\nA title\n===\n```").unwrap();
    change(DOC, "A paragraph.", "a == b\n=> c").unwrap();
    let with_one = DOC.replace("A paragraph.", "A paragraph.\n===");
    change(&with_one, "A paragraph.", "Another one.\n===").unwrap();
}
