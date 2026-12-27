use super::{DocPhase, Place, PlanDoc, Refusal, Refused, read_doc};

/// The doc that this reader was built from, as it was on 2026-12-27.
const TRUSTED_BRANCH: &str = include_str!("../../tests/fixtures/trusted-branch-plan.md");
/// Two recorded docs with phases for several repos.
const ORPHAN_SWEEP: &str = include_str!("../../tests/fixtures/orphan-sweep-plan.md");
const SECRETS_SPLIT: &str = include_str!("../../tests/fixtures/secrets-split-plan.md");
const WHITESPACE: &str = include_str!("../../tests/fixtures/whitespace-goal.md");
const ERATOSTHENES: &str = include_str!("../../tests/fixtures/eratosthenes-goal.md");

const REPO: &str = "acme/shop";
const FIRST: &str = "Phase 1: Add the cart";
const SECOND: &str = "Phase 2: Add the till";

/// A doc with two good phases. `inside` stands at the end of the first one, `after`
/// behind the second one.
fn doc(inside: &str, after: &str) -> String {
    format!(
        "\
# Planning Doc: A shop

**Author:** Anna Smith
**Status:** Approved

## Goals

- People can buy things

## Proposed Solution

### Implementation Plan

#### {FIRST}
**Model:** opus
- Keep what was picked
{inside}
- **Success criteria:** `cargo test cart` passes

#### {SECOND}
**Model:** sonnet
- Add up the prices
- **Success criteria:** `cargo test till` passes

{after}
"
    )
}

fn refusals(doc: &str) -> Vec<Refusal> {
    read_doc(doc, REPO).expect_err("the doc has to be refused").0
}

fn accepted(doc: &str) -> PlanDoc {
    read_doc(doc, REPO).expect("the doc has to be accepted")
}

fn texts<'a>(doc: &'a PlanDoc, numbers: &[usize]) -> Vec<&'a str> {
    numbers.iter().map(|n| doc.items[n - 1].text.as_str()).collect()
}

fn headings(doc: &PlanDoc) -> Vec<&str> {
    doc.phases.iter().map(|p| p.heading.as_str()).collect()
}

fn without_operator_steps(doc: &str) -> String {
    let start = doc.find("### Operator steps\n").expect("the operator steps");
    let end = start + doc[start..].find("\n## ").expect("the section after them");
    format!("{}{}", &doc[..start], &doc[end..])
}

/// Every heading of a phase with the `Model:` line below it, found without the reader.
fn phases_by_line(doc: &str) -> Vec<(&str, &str)> {
    let lines: Vec<&str> = doc.lines().collect();
    let pairs = lines.windows(2).filter_map(|pair| {
        let heading = pair[0].strip_prefix("#### ").filter(|h| h.starts_with("Phase "))?;
        Some((heading, pair[1].strip_prefix("**Model:** ")?))
    });
    pairs.collect()
}

#[test]
fn this_plan_is_refused_for_the_operator_steps_between_its_phases() {
    let Refused(refusals) = read_doc(TRUSTED_BRANCH, "scottidler/loopr").expect_err("steps between phases");
    let between: Vec<(&str, &str, &str)> = refusals
        .iter()
        .map(|refusal| match refusal {
            Refusal::StepBetweenPhases { step, before, after } => (
                step.split(':').next().unwrap(),
                before.split(':').next().unwrap(),
                after.split(':').next().unwrap(),
            ),
            other => panic!("refused for another reason: {other}"),
        })
        .collect();
    assert_eq!(
        between,
        [
            ("Operator step 2", "Phase 8", "Phase 9"),
            // It names only step 2.
            ("Operator step 3", "Phase 8", "Phase 9"),
            ("Operator step 4", "Phase 15", "Phase 16"),
            ("Operator step 5", "Phase 15", "Phase 16"),
            ("Operator step 5b", "Phase 15", "Phase 16"),
            ("Operator step 6", "Phase 21", "Phase 22"),
        ]
    );
}

#[test]
fn this_plan_is_read_once_its_operator_steps_are_taken_out() {
    let text = without_operator_steps(TRUSTED_BRANCH);
    let expected = phases_by_line(&text);
    assert_eq!(expected.len(), 24);

    let doc = read_doc(&text, "scottidler/loopr").unwrap();

    let read: Vec<(&str, &str)> = doc
        .phases
        .iter()
        .map(|p| (p.heading.as_str(), p.model.as_deref().unwrap_or_default()))
        .collect();
    assert_eq!(read, expected);
    assert!(doc.operator_steps.is_empty());
    let first = &doc.phases[0];
    assert_eq!(first.criteria.len(), 4);
    assert!(texts(&doc, &first.tasks)[0].starts_with("The registry, the three results"));
}

#[test]
fn each_item_of_a_phase_is_in_exactly_one_list() {
    let text = without_operator_steps(TRUSTED_BRANCH);
    let doc = read_doc(&text, "scottidler/loopr").unwrap();
    let lines: Vec<&str> = text.lines().collect();
    for phase in &doc.phases {
        let last = lines[phase.line..].iter().position(|l| l.starts_with("##"));
        let end = phase.line + last.expect("a heading after the phase") + 1;
        let inside = doc.items.iter().filter(|i| (phase.line..end).contains(i.lines.start()));
        let mut listed = [&phase.tasks[..], &phase.criteria, &phase.notes].concat();
        listed.sort_unstable();
        assert_eq!(
            listed,
            inside.map(|i| i.number).collect::<Vec<_>>(),
            "{}",
            phase.heading
        );
    }
}

#[test]
fn recorded_plans_of_another_shape_are_read() {
    let doc = accepted(WHITESPACE);
    assert_eq!(doc.phases.len(), WHITESPACE.matches("\n#### Phase ").count());
    assert_eq!(doc.phases.len(), 2);
    let doc = accepted(ERATOSTHENES);
    assert_eq!(doc.phases.len(), ERATOSTHENES.matches("\n#### Phase ").count());
    assert_eq!(doc.phases.len(), 5);
}

#[test]
fn recorded_docs_with_phases_for_two_repos_are_refused() {
    let other_repos = |doc: &str, target: &str| -> Vec<(String, String)> {
        let Refused(refusals) = read_doc(doc, target).expect_err("two repos");
        let others = refusals.into_iter().filter_map(|refusal| match refusal {
            Refusal::OtherRepo { phase, repo, .. } => Some((phase, repo)),
            _ => None,
        });
        others.collect()
    };
    assert_eq!(
        other_repos(ORPHAN_SWEEP, "scottidler/dotfiles"),
        [(
            "Phase 1: Harden relocate-targets".to_string(),
            "scottidler/claude".to_string()
        )]
    );
    assert_eq!(
        other_repos(SECRETS_SPLIT, "scottidler/manifest"),
        [
            (
                "Phase 2: keep: move the files, drop the list".to_string(),
                "scottidler/keep".to_string()
            ),
            (
                "Phase 3: callers that hardcode a ciphertext path".to_string(),
                "scottidler/claude, scottidler/dotfiles".to_string()
            ),
        ]
    );
}

#[test]
fn a_phase_keeps_its_items_and_its_model_line() {
    let doc = accepted(&doc("**Depends on:** nothing\n\nSome words about it.", ""));
    assert_eq!(headings(&doc), [FIRST, SECOND]);
    let DocPhase {
        model,
        tasks,
        criteria,
        notes,
        ..
    } = &doc.phases[0];
    assert_eq!(model.as_deref(), Some("opus"));
    assert_eq!(
        texts(&doc, tasks),
        ["Keep what was picked\n**Depends on:** nothing", "Some words about it."]
    );
    assert_eq!(
        texts(&doc, criteria),
        ["**Success criteria:** `cargo test cart` passes"]
    );
    assert_eq!(texts(&doc, notes), ["**Model:** opus"]);
    let elsewhere: Vec<&str> = doc
        .items
        .iter()
        .filter(|i| i.number < notes[0])
        .map(|i| i.text.as_str())
        .collect();
    assert_eq!(elsewhere.last(), Some(&"People can buy things"));
}

#[test]
fn two_phases_with_the_same_number_stay_apart() {
    let text = doc("", "").replace(SECOND, "Phase 1: Add the till");
    let doc = accepted(&text);
    assert_eq!(headings(&doc), [FIRST, "Phase 1: Add the till"]);
    assert_eq!(doc.phases[1].model.as_deref(), Some("sonnet"));
    assert_eq!(texts(&doc, &doc.phases[0].tasks), ["Keep what was picked"]);
    assert_eq!(texts(&doc, &doc.phases[1].tasks), ["Add up the prices"]);
}

#[test]
fn what_was_observed_on_main_is_never_a_requirement() {
    for observed in [
        "- Observed on main: the cart is empty",
        "- **Success criteria:** it keeps two things\n  Observed on main: it keeps none",
        "- **Success criteria:**\n  - it keeps two things\n    - **Observed on `main` (2026-12-26):** it keeps none",
        "- It keeps two things\n  `Observed on main:` it keeps none,\n  not even one",
        "\nObserved on main, 2026-12-26: it keeps none\n",
    ] {
        let doc = read_doc(&doc(observed, ""), REPO).expect(observed);
        let phase = &doc.phases[0];
        let required = [&phase.tasks[..], &phase.criteria].concat();
        for text in texts(&doc, &required) {
            assert!(
                !text.contains("bserved on"),
                "{observed}\ngave the requirement {text:?}"
            );
        }
        let notes = texts(&doc, &phase.notes).join("\n");
        assert!(
            notes.contains("bserved on"),
            "{observed}\nis not among the notes: {notes}"
        );
    }
}

#[test]
fn success_criteria_are_found_in_each_form() {
    for (criteria, expected) in [
        ("**Success criteria:** it sells", vec!["**Success criteria:** it sells"]),
        (
            "- **Success criteria:**\n  - it sells\n  - it counts",
            vec!["it sells", "it counts"],
        ),
        ("##### Success criteria\n\n1. it sells", vec!["1. it sells"]),
        (
            "**Success criteria:**\n\nIt sells.\n\nIt counts.",
            vec!["It sells.", "It counts."],
        ),
    ] {
        let text = doc("", "").replace(
            "- **Success criteria:** `cargo test till` passes",
            &format!("\n{criteria}"),
        );
        let doc = accepted(&text);
        assert_eq!(texts(&doc, &doc.phases[1].criteria), expected, "{criteria}");
        assert_eq!(texts(&doc, &doc.phases[1].tasks), ["Add up the prices"], "{criteria}");
    }
}

#[test]
fn a_heading_about_a_phase_is_none() {
    let after = "\
#### Phase 2 results

- it sold one thing

## Alternatives Considered

#### Phase 1: Buy a shop

- too expensive

```text
#### Phase 9: inside a fence
```";
    assert_eq!(
        headings(&accepted(&doc("##### Phase 1 results\n\n- it kept two", after))),
        [FIRST, SECOND]
    );
}

#[test]
fn a_heading_over_several_phases_is_only_their_title() {
    let text = doc("", "").replace(
        &format!("#### {FIRST}"),
        &format!("### Phase 1: The first half\n\nBoth belong together.\n\n#### {FIRST}"),
    );
    assert_eq!(headings(&accepted(&text)), [FIRST, SECOND]);

    // With work of its own it is a phase, and has to say when it is done.
    let text = text.replace("Both belong together.", "- Rent a room");
    let phase = "Phase 1: The first half".to_string();
    assert_eq!(refusals(&text), [Refusal::NoCriterion { phase }]);
}

#[test]
fn an_operator_step_before_or_after_all_phases_is_kept_apart() {
    let after = "\
### Operator steps

Done by hand.

#### Operator step 1: rent a room (before Phase 1)

- call the owner

#### Operator step 2: open the shop

- unlock the door

#### Operator step 3: count the money (after step 2)";
    let doc = accepted(&doc("", after));
    let steps: Vec<(&str, Place)> = doc.operator_steps.iter().map(|s| (s.title.as_str(), s.place)).collect();
    assert_eq!(
        steps,
        [
            (
                "Operator step 1: rent a room (before Phase 1)",
                Place::BeforeTheFirstPhase
            ),
            ("Operator step 2: open the shop", Place::AfterTheLastPhase),
            (
                "Operator step 3: count the money (after step 2)",
                Place::AfterTheLastPhase
            ),
        ]
    );
    assert_eq!(texts(&doc, &doc.operator_steps[1].items), ["unlock the door"]);
}

#[test]
fn an_operator_step_inside_the_last_phase_is_no_task_of_it() {
    let text = doc("", "").replace(
        "- Add up the prices",
        "- Add up the prices\n- **Operator step:** open the shop, on the author's yes\n  - with the big key",
    );
    let doc = accepted(&text);
    assert_eq!(texts(&doc, &doc.phases[1].tasks), ["Add up the prices"]);
    let step = &doc.operator_steps[0];
    assert_eq!((step.place, step.items.len()), (Place::AfterTheLastPhase, 2));
}

#[test]
fn a_doc_without_phases_is_refused() {
    for text in [
        "",
        "Add a cart to the shop",
        "# Shop\n\n## Phases\n\n**Phase 1: Add the cart**\n\n- it sells",
    ] {
        assert_eq!(refusals(text), [Refusal::NoPhase], "{text}");
    }
}

#[test]
fn a_phase_without_a_task_is_refused() {
    let phase = || SECOND.to_string();
    let text = doc("", "").replace("- Add up the prices\n", "");
    assert_eq!(refusals(&text), [Refusal::NoTask { phase: phase() }]);
    let text = doc("", "").replace(
        "- Add up the prices\n",
        "**Part:** Part 2: All that is about the money\n",
    );
    assert_eq!(refusals(&text), [Refusal::NoTask { phase: phase() }]);
}

#[test]
fn a_phase_without_a_success_criterion_is_refused() {
    let phase = || SECOND.to_string();
    let text = doc("", "").replace("- **Success criteria:** `cargo test till` passes\n", "");
    assert_eq!(refusals(&text), [Refusal::NoCriterion { phase: phase() }]);
    let text = doc("", "").replace("`cargo test till` passes\n", "\n");
    assert_eq!(refusals(&text), [Refusal::NoCriterion { phase: phase() }]);
}

#[test]
fn open_questions_are_refused() {
    let first = "Which currency?".to_string();
    let after = "## Open Questions\n\n- [ ] Which currency?\n- [ ] Which door?";
    assert_eq!(refusals(&doc("", after)), [Refusal::OpenQuestions { count: 2, first }]);
    for none in ["", "None.", "- None.", "(none)", "- [ ] none"] {
        accepted(&doc("", &format!("## Open Questions\n\n{none}")));
    }
}

#[test]
fn a_phase_that_waits_for_an_approval_is_refused() {
    let waiting = "- Order the till, on the author's yes";
    let found = refusals(&doc(waiting, ""));
    let [Refusal::NotApproved { phase, words }] = &found[..] else {
        panic!("{found:?}")
    };
    assert_eq!((phase.as_str(), words.contains("the author's yes")), (FIRST, true));
    // The name of the author stands at the top of the doc.
    let found = refusals(&doc("- Order the till with Anna's approval", ""));
    assert!(matches!(&found[..], [Refusal::NotApproved { .. }]), "{found:?}");

    let approved = format!("{waiting}\n- Approved by author: one till (2026-12-26)");
    let doc = accepted(&doc(&approved, ""));
    assert_eq!(texts(&doc, &doc.phases[0].tasks).len(), 2, "the approval is no task");
}

#[test]
fn a_phase_that_builds_nothing_is_refused() {
    let phase = FIRST.to_string();
    let words = "Zero code".to_string();
    assert_eq!(
        refusals(&doc("- Zero code. Ask three people.", "")),
        [Refusal::BuildsNothing { phase, words }]
    );

    // Marked as an operator step it is none to build.
    let marked = doc("- Zero code. Ask three people.", "").replace(FIRST, "Phase 1: Ask around (operator step)");
    let doc = accepted(&marked);
    assert_eq!(headings(&doc), [SECOND]);
    assert_eq!(doc.operator_steps[0].place, Place::BeforeTheFirstPhase);
}

#[test]
fn a_phase_for_another_repo_is_refused() {
    let named = |repo: &str| doc("", "").replace("**Model:** sonnet", &format!("**Model:** sonnet\n**Repo:** {repo}"));
    let refusal = Refusal::OtherRepo {
        phase: SECOND.to_string(),
        repo: "acme/till".to_string(),
        target: REPO.to_string(),
    };
    assert_eq!(refusals(&named("`acme/till`")), [refusal]);
    accepted(&named("`acme/shop`"));
}

#[test]
fn an_operator_step_between_two_phases_is_refused() {
    let between = |step: &str| Refusal::StepBetweenPhases {
        step: step.to_string(),
        before: FIRST.to_string(),
        after: SECOND.to_string(),
    };
    // By its place in the doc, by its words, and inside a phase.
    let text = doc("", "").replace(
        &format!("#### {SECOND}"),
        &format!("#### Operator step 1: rent a room\n\n#### {SECOND}"),
    );
    assert_eq!(refusals(&text), [between("Operator step 1: rent a room")]);
    let title = "Operator step 1: rent a room (after Phase 1)";
    assert_eq!(refusals(&doc("", &format!("#### {title}"))), [between(title)]);
    let title = "Operator step 1: rent a room (before Phase 2)";
    assert_eq!(refusals(&doc("", &format!("#### {title}"))), [between(title)]);
    assert_eq!(
        refusals(&doc("- **Operator step:** rent a room\n  - with a door", "")),
        [between("Operator step: rent a room")]
    );
    // A phase for a person is one, too.
    let text = doc("", "").replace(
        &format!("#### {SECOND}"),
        &format!("#### Phase 1b: Rent a room\n**Model:** n/a (operator)\n\n#### {SECOND}"),
    );
    assert_eq!(refusals(&text), [between("Phase 1b: Rent a room")]);
}

#[test]
fn an_operator_step_at_an_unknown_place_is_refused() {
    let step = "Operator step 1: rent a room (after Phase 7)".to_string();
    let place = "Phase 7".to_string();
    assert_eq!(
        refusals(&doc("", &format!("#### {step}"))),
        [Refusal::UnknownPlace { step, place }]
    );
    // Two steps that wait for each other have no place either.
    let found = refusals(&doc(
        "",
        "#### Operator step 1: a (after step 2)\n\n#### Operator step 2: b (after step 1)",
    ));
    assert!(
        matches!(&found[..], [Refusal::UnknownPlace { .. }, Refusal::UnknownPlace { .. }]),
        "{found:?}"
    );
}

#[test]
fn two_phases_with_the_same_heading_are_refused() {
    let text = doc("", "").replace(SECOND, FIRST);
    let line = 1 + text
        .lines()
        .collect::<Vec<_>>()
        .iter()
        .rposition(|l| l.contains(FIRST))
        .unwrap();
    let phase = FIRST.to_string();
    assert_eq!(refusals(&text), [Refusal::SameHeading { phase, line }]);
}

#[test]
fn a_heading_for_several_phases_is_refused() {
    let heading = "Phase 3 and 4: Sell more".to_string();
    let after = format!("#### {heading}\n- Sell\n- **Success criteria:** it sells more");
    assert_eq!(refusals(&doc("", &after)), [Refusal::SeveralPhases { heading }]);
}

#[test]
fn a_finished_doc_is_refused() {
    for status in ["Implemented", "Superseded by `other.md`"] {
        let text = doc("", "").replace("**Status:** Approved", &format!("**Status:** {status}"));
        let status = status.to_string();
        assert_eq!(refusals(&text), [Refusal::Finished { status }]);
    }
}

#[test]
fn a_refusal_names_every_reason_and_what_to_do() {
    let text = doc("- Zero code.", "## Open Questions\n\n- Which door?").replace("- Add up the prices\n", "");
    let message = read_doc(&text, REPO).unwrap_err().to_string();
    for part in [
        "\n- \"Phase 1: Add the cart\" says \"Zero code\", so it builds nothing.",
        "mark it as \"(operator step)\" in its heading",
        "\n- \"Phase 2: Add the till\" has no task.",
        "\n- Open Questions is not empty (1 left): \"Which door?\".",
    ] {
        assert!(message.contains(part), "{part:?} is missing in:\n{message}");
    }
}

// ---------- What the audit of 2026-12-27 found ----------

/// The first phase of an accepted doc with `inside` in it.
fn first_phase(inside: &str) -> (PlanDoc, DocPhase) {
    let doc = read_doc(&doc(inside, ""), REPO).expect(inside);
    let phase = doc.phases[0].clone();
    (doc, phase)
}

#[test]
fn an_example_or_a_quote_of_an_approval_gives_none() {
    for quoted in [
        "\n```text\nApproved by author: example (2026-12-26)\n```\n",
        "\n> Approved by author: example (2026-12-26)\n",
        "- Print `Approved by author: example (2026-12-26)`",
    ] {
        let found = refusals(&doc(&format!("- Wait for approval\n{quoted}"), ""));
        assert!(
            matches!(&found[..], [Refusal::NotApproved { .. }]),
            "{quoted}: {found:?}"
        );
    }
    let (doc, phase) = first_phase("- Print it\n  Approved by author: one print (2026-12-26)");
    assert!(
        texts(&doc, &phase.tasks)[1].starts_with("Print it"),
        "a task stays one beside its approval"
    );
}

#[test]
fn an_approval_is_asked_for_by_a_heading_or_a_lead_in_too() {
    for waiting in [
        "- Approval required before starting",
        "- Requires approval:\n  - the new till",
        "\n##### Requires approval\n",
        "\n##### Requires approval\n\n- the new till",
        "\n> Wait for approval\n",
    ] {
        let found = refusals(&doc(waiting, ""));
        assert!(
            matches!(&found[..], [Refusal::NotApproved { .. }]),
            "{waiting}: {found:?}"
        );
    }
    first_phase("- Print a dialog\n\n```text\nWaiting for approval\n```");
}

#[test]
fn an_operator_step_that_is_an_item_keeps_its_own_time() {
    let between = |step: &str| Refusal::StepBetweenPhases {
        step: step.to_string(),
        before: FIRST.to_string(),
        after: SECOND.to_string(),
    };
    for (steps, title) in [
        (
            "### Operator steps\n\n- Operator step 1: Obtain approval (after Phase 1)",
            "Operator step 1: Obtain approval (after Phase 1)",
        ),
        (
            "### Operator steps\n\n- Rent a room, after Phase 1",
            "Rent a room, after Phase 1",
        ),
        ("### Operator steps\n\n- After Phase 1:\n  - rent a room", "rent a room"),
        (
            "## Rollout\n\n- Operator step: rent a room (after Phase 1)\n  - with a door",
            "Operator step: rent a room (after Phase 1)",
        ),
        // The heading says it for an item that does not.
        (
            "### Operator steps (after Phase 1)\n\n- Operator step 1: rent a room",
            "Operator step 1: rent a room",
        ),
    ] {
        let found = refusals(&doc("", steps));
        assert!(found.contains(&between(title)), "{steps}: {found:?}");
    }

    let steps = "### Operator steps\n\n- Operator step 1: rent a room (before Phase 1)\n  - with a door\n- Operator step 2: open the shop\n- Count the money (after step 2)";
    let doc = accepted(&doc("", steps));
    let found: Vec<(Place, usize)> = doc.operator_steps.iter().map(|s| (s.place, s.items.len())).collect();
    assert_eq!(
        found[..3],
        [
            (Place::BeforeTheFirstPhase, 2),
            (Place::AfterTheLastPhase, 1),
            (Place::AfterTheLastPhase, 1)
        ]
    );
}

#[test]
fn an_operator_step_that_was_not_chosen_is_none() {
    let after = "## Alternatives Considered\n\n#### Operator step 1: rent a room (after Phase 1)\n\n- too expensive";
    assert!(accepted(&doc("", after)).operator_steps.is_empty());
}

#[test]
fn an_operator_step_with_no_place_left_is_refused() {
    let step = "Operator step 1: rent a room (after Phase 2, before Phase 1)".to_string();
    let found = refusals(&doc("", &format!("#### {step}")));
    assert_eq!(
        found,
        [Refusal::UnknownPlace {
            place: step.clone(),
            step
        }]
    );
}

#[test]
fn an_instruction_is_a_task_in_each_form() {
    let label = "**Task:** Remove secrets.";
    let (read, phase) = first_phase(&format!("\n{label}\n"));
    assert!(texts(&read, &phase.tasks).contains(&label));
    // A heading with nothing under it says all of it.
    let read = accepted(&doc("", "##### Never log secrets"));
    assert_eq!(
        texts(&read, &read.phases[1].tasks),
        ["Add up the prices", "Never log secrets"]
    );
    let (doc, phase) = first_phase("\n**Effort:** one day\n");
    assert_eq!(texts(&doc, &phase.notes), ["**Model:** opus", "**Effort:** one day"]);
}

#[test]
fn a_goal_at_the_head_of_the_doc_is_no_background() {
    let text = doc("", "").replace(
        "**Status:** Approved\n",
        "**Status:** Approved\n\n**Goal:** Never log secrets\n\n**Rule:** Ask nobody\n",
    );
    let doc = accepted(&text);
    let background: Vec<&str> = doc
        .background()
        .keys()
        .map(|n| doc.items[n - 1].text.lines().next().unwrap())
        .collect();
    assert!(background.contains(&"**Author:** Anna Smith"), "{background:?}");
    for text in ["**Goal:** Never log secrets", "**Rule:** Ask nobody"] {
        assert!(!background.contains(&text), "{background:?}");
    }
    let goal = doc.items.iter().find(|i| i.text.starts_with("**Goal:**")).unwrap();
    let (section, _) = crate::section::section_of(goal, &doc.items).expect("a goal");
    assert_eq!(section, crate::section::Section::Rules);
}

#[test]
fn a_goal_under_references_is_no_background() {
    let text = doc("", "").replace(
        "- People can buy things",
        "- People can buy things\n\n### References\n\n- Keep the old API",
    );
    let doc = accepted(&text);
    let goal = doc.items.iter().find(|i| i.text == "Keep the old API").unwrap();
    assert!(!doc.background().contains_key(&goal.number));
}

#[test]
fn criteria_without_words_are_none() {
    let phase = || SECOND.to_string();
    for empty in [
        "\n##### Success criteria\n",
        "\n##### Success criteria\n\n- None.",
        "- **Success criteria:** none",
    ] {
        let text = doc("", "").replace("- **Success criteria:** `cargo test till` passes", empty);
        assert_eq!(refusals(&text), [Refusal::NoCriterion { phase: phase() }], "{empty}");
    }
}

#[test]
fn a_criterion_right_under_a_task_is_none_of_its_words() {
    let text = doc("", "").replace(
        "- **Success criteria:** `cargo test till` passes",
        "**Success criteria:** returns 2",
    );
    let doc = accepted(&text);
    assert_eq!(texts(&doc, &doc.phases[1].tasks), ["Add up the prices"]);
    assert_eq!(
        texts(&doc, &doc.phases[1].criteria),
        ["**Success criteria:** returns 2"]
    );
}

#[test]
fn each_repo_of_a_phase_is_seen_and_no_example_of_one() {
    let with = |line: &str| doc("", "").replace("**Model:** sonnet", line);
    for line in [
        "**Repo:** shop, acme/other",
        "**Model:** opus **Repo:** acme/other",
        "**Model:** opus\n**Repo:** acme/shop\n**Repo:** acme/other",
    ] {
        let found = refusals(&with(line));
        assert!(
            matches!(&found[..], [Refusal::OtherRepo { repo, .. }] if repo == "acme/other"),
            "{line}: {found:?}"
        );
    }
    accepted(&doc("\n```markdown\n**Repo:** acme/other\n```\n", ""));
}

#[test]
fn a_phase_that_says_it_builds_nothing_is_refused() {
    let found = refusals(&doc("- This phase builds nothing.", ""));
    assert!(matches!(&found[..], [Refusal::BuildsNothing { .. }]), "{found:?}");
}

#[test]
fn a_question_is_open_whatever_stands_under_it() {
    for after in [
        "## Open Questions\n\n- Which version:\n  - None.",
        "## Open Questions\n\n### Which version\n\nNone.",
    ] {
        let found = refusals(&doc("", after));
        assert!(
            matches!(&found[..], [Refusal::OpenQuestions { count: 1, first }] if first.starts_with("Which version")),
            "{after}: {found:?}"
        );
    }
}

#[test]
fn the_only_phase_can_be_the_first_heading() {
    let text = "# Phase 1: Build\n\n- Build it\n- **Success criteria:** it is there";
    assert_eq!(headings(&accepted(text)), ["Phase 1: Build"]);
    let done = text.replace("- Build it", "**Status:** Implemented\n\n- Build it");
    assert!(matches!(&refusals(&done)[..], [Refusal::Finished { .. }]));
    // Over other phases it is the title.
    let text = doc("", "").replace("# Planning Doc: A shop", "# Phase 3: A shop");
    let doc = accepted(&text);
    assert_eq!(
        (doc.title.as_str(), headings(&doc)),
        ("Phase 3: A shop", vec![FIRST, SECOND])
    );
}
