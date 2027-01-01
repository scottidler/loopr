#![allow(clippy::unwrap_used)]

use std::collections::BTreeSet;

use domain::{Proof, ProofRun};

use super::*;

fn finding(sentence: usize) -> Value {
    json!({ "sentence": sentence, "defect": "it loses one", "start_command": "true", "script": "exit 10" })
}

#[test]
fn a_finding_on_an_intent_item_is_refused() {
    let input = json!({ "findings": [finding(1), finding(2), finding(3)] });
    let intent = BTreeSet::from([2]);
    let read = super::read_report(&input, 3, &intent, ReviewerJob::Sentences).unwrap();
    let kept: Vec<usize> = read.findings.iter().map(|f| f.sentence).collect();
    assert_eq!(kept, [1, 3]);
    assert_eq!(read.wrong.len(), 1);
    let wrong = &read.wrong[0];
    assert!(
        wrong.starts_with("finding 2 names item 2, which is in the Intent"),
        "{wrong}"
    );
}

#[test]
fn what_cannot_be_read_takes_nothing_else_with_it() {
    let read_report = |input: &Value, items| super::read_report(input, items, &BTreeSet::new(), ReviewerJob::Sentences);
    assert!(read_report(&json!({ "findings": [] }), 3).unwrap().is_empty());
    let read = read_report(&json!({ "findings": [finding(1), finding(3)] }), 3).unwrap();
    assert!(read.wrong.is_empty());
    let read = read.findings;
    assert_eq!(read.iter().map(|f| f.sentence).collect::<Vec<_>>(), [1, 3]);
    assert_eq!(
        (read[0].defect.as_str(), read[0].script.as_str()),
        ("it loses one", "exit 10")
    );

    let mut blank = finding(1);
    blank["start_command"] = json!(" \n");
    let mut lacks = finding(1);
    lacks.as_object_mut().unwrap().remove("defect");
    for (one, wrong) in [
        (json!("text"), "finding 2 does not fit"),
        (blank, "finding 2 has a `script` and an empty `start_command`"),
        (lacks, "missing field `defect`"),
        (finding(0), "finding 2 names item 0"),
        (
            finding(4),
            "finding 2 names item 4, and the items of the plan go from 1 to 3",
        ),
    ] {
        let read = read_report(&json!({ "findings": [finding(1), one, finding(3)] }), 3).unwrap();
        assert_eq!(read.findings.iter().map(|f| f.sentence).collect::<Vec<_>>(), [1, 3]);
        assert!(
            read.wrong.len() == 1 && read.wrong[0].contains(wrong),
            "{:?}",
            read.wrong
        );
    }
    for (findings, wrong) in [
        (json!("[]"), "`findings` is not a list"),
        (json!(vec![finding(1); 11]), "it has 11 findings"),
    ] {
        let refused = read_report(&json!({ "findings": findings }), 3).unwrap_err();
        assert!(refused.contains(wrong), "{refused}");
    }
    for input in [json!({}), json!("{\"findings\": []"), json!(null)] {
        assert!(read_report(&input, 3).is_err(), "{input}");
    }
}

/// A reviewer sees the code at two places, and neither is in the repository.
#[test]
fn the_files_of_a_finding_are_named_as_in_the_repository() {
    let files = |files: Value| {
        let mut finding = finding(1);
        finding["files"] = files;
        let read = read_report(
            &json!({ "findings": [finding] }),
            3,
            &BTreeSet::new(),
            ReviewerJob::Sentences,
        );
        read.map(|read| read.findings.first().map(|f| f.files.clone()))
    };
    let named = json!([
        "src/a.rs",
        "./src//b.rs",
        "/work/checkout/src/c.rs",
        " /work/other/d.rs",
        "",
        "/work/checkout"
    ]);
    let expected = ["src/a.rs", "src/b.rs", "src/c.rs", "d.rs"].map(str::to_string);
    assert_eq!(files(named).unwrap(), Some(expected.to_vec()));
    assert_eq!(files(json!([])).unwrap(), Some(Vec::new()));
    assert_eq!(files(json!("src/a.rs")).unwrap(), None);
}

/// Codex proved up to 11 defects of one branch.
#[test]
fn a_look_at_the_whole_branch_may_report_more() {
    let read = |count| {
        let input = json!({ "findings": vec![finding(1); count] });
        read_report(&input, 3, &BTreeSet::new(), ReviewerJob::Branch).map(|read| read.findings.len())
    };
    assert_eq!(read(20), Ok(20));
    assert!(read(21).unwrap_err().contains("at most 20 are read"));
}

#[test]
fn a_command_needs_its_version() {
    let read = |input: Value| read_command(&input).map(|(version, command)| (version, command.to_string()));
    let ls = || "ls".to_string();
    assert_eq!(
        read(json!({"version": "old", "command": "ls"})),
        Ok((Version::Old, ls()))
    );
    assert_eq!(
        read(json!({"version": "new", "command": "ls"})),
        Ok((Version::New, ls()))
    );
    assert!(read(json!({"command": "ls"})).unwrap_err().contains("version"));
    assert!(
        read(json!({"version": "new", "command": " "}))
            .unwrap_err()
            .contains("command")
    );
    assert!(read(json!("ls")).is_err());
}

fn proven(old: ProofRuns, new: ProofRuns) -> AuditFinding {
    AuditFinding {
        defect: "it loses one\n## FORGED".to_string(),
        blocking: false,
        dismissed: None,
        proof: Some(Proof {
            start_command: "true".to_string(),
            script: "exit 1".to_string(),
            old,
            new,
        }),
        sentence: Some(4),
        found_by: None,
        ..AuditFinding::default()
    }
}

fn ended(exits: [i32; 2], output: &str) -> ProofRuns {
    let run = |exit_code| ProofRun {
        exit_code,
        output: output.to_string(),
    };
    ProofRuns {
        not_run: None,
        runs: exits.map(run).to_vec(),
    }
}

#[test]
fn only_a_script_that_failed_goes_back() {
    let does_not_build = || ProofRuns {
        not_run: Some("no compiler".to_string()),
        runs: Vec::new(),
    };
    assert_eq!(give_back(&[]), None);
    assert!(!could_not_tell(&AuditFinding::default()), "there is no proof to repair");
    assert!(!could_not_tell(&proven(ended([0, 0], ""), ended([10, 10], ""))));
    assert!(!could_not_tell(&proven(does_not_build(), ended([10, 10], ""))));

    let undecided = [
        proven(ended([0, 10], "```\n## FORGED"), ended([1, 1], " ")),
        proven(does_not_build(), ended([97, 97], "no such file")),
    ];
    assert!(undecided.iter().all(could_not_tell));
    let text = give_back(&[(2, &undecided[0]), (5, &undecided[1])]).unwrap();
    assert!(
        text.contains("## Finding 2, about item 4\n") && text.contains("## Finding 5, about item 4\n"),
        "{text}"
    );
    assert!(text.contains("On the old code the proof could not tell (exit 0 and 10). The output of the first run:\n\n````\n```\n## FORGED\n````\n"));
    assert!(text.contains("On the new code the proof could not tell (exit 1 and 1). It printed nothing.\n"));
    assert!(
        text.contains(
            "On the old code the proof could not tell (it did not run). The reason:\n\n```\nno compiler\n```\n"
        )
    );
    assert!(text.contains("```\nit loses one\n## FORGED\n```\n"));
}
