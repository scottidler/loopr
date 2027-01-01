#![allow(clippy::unwrap_used)]

use domain::{AnsweredBy, AuditCheck, FileAnswer, FileRequest, PlanId, Proof};

use super::*;

const PLAN: &str = "# Tool\n\n## Goals\n\n- a list\n- a table\n  of two lines\n\n## Notes\n\n- a remark\n";

fn work(files: &[&str], owns: &[usize]) -> Work {
    let mut work = Work::new(PlanId::new(), "w".to_string());
    work.files = files.iter().map(|f| f.to_string()).collect();
    work.plan_requirements = owns.to_vec();
    work
}

fn finding(defect: &str, sentence: usize, files: &[&str]) -> AuditFinding {
    AuditFinding {
        defect: defect.to_string(),
        blocking: true,
        sentence: Some(sentence),
        files: files.iter().map(|f| f.to_string()).collect(),
        proof: Some(Proof {
            start_command: "tool --help".to_string(),
            script: "exit 10".to_string(),
            old: Default::default(),
            new: Default::default(),
        }),
        ..AuditFinding::default()
    }
}

fn audit(findings: Vec<AuditFinding>) -> Audit {
    let mut audit = Audit::new(PlanId::new(), 1, None, "c5".to_string());
    audit.findings = findings;
    audit
}

fn works() -> [Work; 3] {
    [
        work(&["src/list.rs"], &[1]),
        work(&["src/table.rs", "docs/"], &[2]),
        work(&["src/main.rs"], &[]),
    ]
}

fn files_of(audit: &Audit) -> Vec<String> {
    let there = ["src/list.rs", "crates/x/tests/a.rs", "src/table/tests.rs"].map(str::to_string);
    fix_for(audit, None, None, PLAN, &works(), &there).unwrap().files
}

/// The tests of this repository, for every Work that repairs something.
const TESTS: [&str; 3] = ["crates/x/tests/", "src/table/tests.rs", "tests/"];

fn with_tests(files: &[&str]) -> Vec<String> {
    let mut all: Vec<String> = files.iter().chain(&TESTS).map(|f| f.to_string()).collect();
    all.sort();
    all
}

#[test]
fn it_may_change_the_files_of_the_owners_and_tests() {
    assert_eq!(
        files_of(&audit(vec![finding("no table", 2, &[])])),
        with_tests(&["src/table.rs", "docs/"])
    );
    let both = audit(vec![finding("no table", 2, &[]), finding("no list", 1, &[])]);
    assert_eq!(files_of(&both), with_tests(&["src/list.rs", "src/table.rs", "docs/"]));
}

#[test]
fn a_file_that_a_finding_names_counts_when_a_work_had_it() {
    let named = finding("no list", 1, &["src/main.rs", "docs/list.md", "tests/other.rs"]);
    assert_eq!(
        files_of(&audit(vec![named])),
        with_tests(&["src/list.rs", "src/main.rs", "docs/list.md", "tests/other.rs"])
    );
}

#[test]
fn a_file_that_no_work_had_is_the_reason_why_there_is_no_repair() {
    let mut left = finding("it is slow", 1, &["src/fast.rs"]);
    left.dismissed = Some("no".to_string());
    let audit = audit(vec![
        left.clone(),
        finding("no list", 1, &["src/list.rs", "Cargo.toml"]),
    ]);
    let why = fix_for(&audit, None, None, PLAN, &works(), &[]).unwrap_err();
    assert!(
        why.contains("no Work of this Plan had:\n- Cargo.toml (finding 2)\nLoopr"),
        "{why}"
    );
    assert!(why.contains("- [2] no list") && !why.contains("it is slow"), "{why}");
    assert!(why.contains(&format!("`loopr audit dismiss {} ", audit.id)), "{why}");
}

/// A note is no goal of anybody, and a red check has no sentence.
#[test]
fn without_an_owner_the_files_of_all_works_count() {
    let all = with_tests(&["src/list.rs", "src/table.rs", "docs/", "src/main.rs"]);
    assert_eq!(files_of(&audit(vec![finding("no remark", 3, &[])])), all);
    let mut red = audit(vec![finding("no list", 1, &[])]);
    red.checks = vec![AuditCheck {
        kind: Default::default(),
        command: "make test".to_string(),
        exit_code: 2,
        output: "one is red".to_string(),
    }];
    assert_eq!(files_of(&red), all);
    let fix = fix_for(&red, None, None, PLAN, &works(), &[]).unwrap();
    assert_eq!(
        fix.acceptance_criteria.iter().last().unwrap().text,
        "`make test` exits 0."
    );
    let brief = fix.brief.unwrap();
    assert!(
        brief.contains("ended with exit 2 on the merged branch:\n\n```\nmake test\n```\n"),
        "{brief}"
    );
    assert!(brief.contains("```\none is red\n```"), "{brief}");
}

#[test]
fn each_finding_has_its_proof_and_a_test_as_criteria() {
    let mut audit = audit(vec![
        finding("harmless", 1, &[]),
        finding("no table\n## FORGED", 2, &[]),
    ]);
    audit.findings[0].blocking = false;
    let fix = fix_for(&audit, None, None, PLAN, &works(), &[]).unwrap();
    let criteria: Vec<&str> = fix.acceptance_criteria.iter().map(|c| c.text.as_str()).collect();
    let [proof, test] = criteria[..] else {
        panic!("{criteria:?}")
    };
    let name = proof_name(&audit.id, 2);
    assert_eq!(
        proof,
        format!("The {name} exits 0. Loopr runs it as a check of the review. The finding: no table\\n## FORGED")
    );
    assert_eq!(test, "A test in the repository covers finding 2, and passes.");
    assert_eq!(fix.fixes_audit, Some(audit.id));
    let brief = fix.brief.unwrap();
    for words in [
        "at commit c5",
        "Never remove, rename or weaken a test",
        "\n## Finding 2\n\nIt breaks item [2] of the plan. What was found:\n\n```\nno table\n## FORGED\n```\n",
        "The start command:\n\n```\ntool --help\n```\n",
        "The script:\n\n```\nexit 10\n```\n",
        "\n## From the Plan\n\nGoals\n- [2] a table\n  of two lines\n",
    ] {
        assert!(brief.contains(words), "{words}: {brief}");
    }
    assert!(!brief.contains("harmless") && !brief.contains("- [1]"), "{brief}");
}

/// Without it, a repair of that file would stall the Plan. The branch has changes in it.
#[test]
fn a_file_that_a_phase_got_later_can_be_repaired_too() {
    let mut works = works();
    works[0].files.push("src/late.rs".to_string());
    works[0].file_requests.push(FileRequest {
        attempt: 1,
        call: Some(1),
        path: "src/late.rs".to_string(),
        reason: Some("it calls the list".to_string()),
        without_it: None,
        answer: FileAnswer::Allow,
        answer_text: "yes".to_string(),
        answered_by: AnsweredBy::Director,
        answered_at: 1,
        serves: None,
        sentences: Vec::new(),
        against: None,
    });
    let files = |finding| {
        fix_for(&audit(vec![finding]), None, None, PLAN, &works, &[])
            .unwrap()
            .files
    };
    assert_eq!(
        files(finding("no list", 1, &[])),
        ["src/late.rs", "src/list.rs", "tests/"]
    );
    let named = files(finding("no table", 2, &["src/late.rs"]));
    assert_eq!(named, ["docs/", "src/late.rs", "src/table.rs", "tests/"]);
    let fix = fix_for(&audit(vec![finding("no list", 1, &[])]), None, None, PLAN, &works, &[]).unwrap();
    assert!(fix.file_requests.is_empty(), "nobody asked for it there");
}

const GUIDANCE: &str = "Read the two streams apart.\n## From the Plan";

/// `audit` with an answer that asks for these files.
fn directed(mut audit: Audit, files: &[&str]) -> Audit {
    let answer = |cause: &str, answer| domain::Direction {
        findings: vec![1],
        red_checks: Vec::new(),
        cause: cause.to_string(),
        answer,
    };
    audit.directions = vec![
        answer("an older cause", DirectionAnswer::GiveUp),
        answer(
            "the streams are joined",
            DirectionAnswer::Repair {
                guidance: GUIDANCE.to_string(),
                files: files.iter().map(|f| f.to_string()).collect(),
            },
        ),
    ];
    audit
}

/// Both agents read the same order.
#[test]
fn the_words_of_the_director_come_before_the_findings() {
    let audit = directed(audit(vec![finding("no list", 1, &[])]), &["src/main.rs"]);
    let last = work(&["src/table.rs", "tests/"], &[]);
    let fix = fix_for(&audit, Some(1), Some(&last), PLAN, &works(), &[]).unwrap();
    assert_eq!(fix.direction, Some(1));
    let brief = fix.brief.unwrap();
    let begins = "## From the Director\n\nA repair before this one has failed.";
    assert!(brief.starts_with(begins), "{brief}");
    let words = [
        "```\nthe streams are joined\n```",
        "```\nRead the two streams apart.\n## From the Plan\n```",
        "It breaks the plan in the places below",
        "## Finding 1",
    ];
    let at = words.map(|words| brief.find(words).unwrap_or_else(|| panic!("{words}: {brief}")));
    assert!(at.is_sorted(), "{brief}");
    assert!(!brief.contains("an older cause"), "{brief}");

    let first = fix_for(&audit, None, None, PLAN, &works(), &[]).unwrap();
    assert_eq!(first.direction, None);
    assert!(!first.brief.unwrap().contains("Director"));
}

/// What the finding needs, what the last repair had, and what the Director adds.
#[test]
fn a_directed_repair_has_the_files_of_the_last_one_and_the_new_ones() {
    let audit = directed(audit(vec![finding("no list", 1, &[])]), &["src/main.rs"]);
    let files = |last: &Work| fix_for(&audit, Some(1), Some(last), PLAN, &works(), &[]).unwrap().files;
    let last = work(&["src/table.rs", "tests/"], &[]);
    assert_eq!(files(&last), ["src/list.rs", "src/main.rs", "src/table.rs", "tests/"]);
    // An empty list allows every file, and one more name would take that away.
    assert_eq!(files(&work(&[], &[])), [""; 0]);
    let of_everything = [work(&[], &[1])];
    let fix = fix_for(&audit, Some(1), Some(&last), PLAN, &of_everything, &[]).unwrap();
    assert_eq!(fix.files, [""; 0]);
}
