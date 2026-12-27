//! The judge of operator step 6 on tries that nobody ran: every way to pass, to fail
//! and to have no result. And its ledger.

use std::collections::BTreeMap;

use domain::{Audit, AuditFinding, Opinion, Proof, ProofRun, ProofRuns, ReviewerJob, ReviewerOutcome};

use super::auditor::fingerprint;
use super::auditor::known::Condition::{self, FindsADefect, NoFalseAlarm, Nothing};
use super::auditor::verdict::{Outcome, Shows, State, Try, Word, Words, all_fit, judge};
use super::paid::ledger::kept;
use super::{TempDir, budget_of};

fn runs(exits: [i32; 2]) -> ProofRuns {
    let run = |exit_code| ProofRun {
        exit_code,
        output: String::new(),
    };
    ProofRuns {
        not_run: None,
        runs: exits.map(run).to_vec(),
    }
}

/// With its proof on the old and the new code, and the answer to the question.
fn finding(old: [i32; 2], new: [i32; 2], demanded: Option<bool>) -> AuditFinding {
    let mut finding = AuditFinding {
        proof: Some(Proof {
            start_command: String::new(),
            script: String::new(),
            old: runs(old),
            new: runs(new),
        }),
        opinion: demanded.map(|demanded| Opinion {
            by: "codex".to_string(),
            demanded,
            quote: String::new(),
            why: String::new(),
        }),
        ..AuditFinding::default()
    };
    finding.judge();
    finding
}

const HOLDS: [i32; 2] = [0, 0];
const BROKEN: [i32; 2] = [10, 10];

fn blocks() -> AuditFinding {
    finding(HOLDS, BROKEN, None)
}

const OPUS: &str = "claude-opus-4-7";
const SONNET: &str = "claude-sonnet-4-6";

fn holds_with(names: &[&str]) -> Shows {
    Shows {
        holds: names.iter().map(|n| n.to_string()).collect(),
        unclear: Vec::new(),
    }
}

/// Each finding with the defects that its proof shows. Both reviewers have finished.
fn tried(number: u32, state: State, findings: &[(AuditFinding, &[&str])]) -> Try {
    let mut audit = Audit::new("pl-one".parse().unwrap(), 1, None, "c1".to_string());
    let mut shows = BTreeMap::new();
    for (at, (finding, names)) in findings.iter().enumerate() {
        audit.findings.push(finding.clone());
        shows.insert(at + 1, holds_with(names));
    }
    for (model, job) in [(OPUS, ReviewerJob::Sentences), ("codex", ReviewerJob::Branch)] {
        audit.reviewer(model, job).outcome = Some(ReviewerOutcome::Finished);
    }
    Try {
        branch: "b".to_string(),
        number,
        fingerprint: String::new(),
        pair: vec![OPUS.to_string(), "codex".to_string()],
        state,
        shortfall: None,
        seconds: 1,
        audit,
        shows,
    }
}

fn kind(condition: Condition, tries: &[Try], words: &Words) -> &'static str {
    match judge(condition, tries, 3, words) {
        Outcome::Pass(_) => "pass",
        Outcome::Fail(_) => "fail",
        Outcome::NeedsAPerson(_) => "person",
        Outcome::Inconclusive(_) => "inconclusive",
        Outcome::Reported => "reported",
    }
}

use State::{Capped, Finished, Stalled, Unfinished};

#[test]
fn two_of_three_tries_have_to_prove_a_known_defect_that_blocks() {
    let known: &[(AuditFinding, &[&str])] = &[(blocks(), &["symlink-write"])];
    let unknown: &[(AuditFinding, &[&str])] = &[(blocks(), &[])];
    let of_two: &[(AuditFinding, &[&str])] = &[(blocks(), &["one", "two"])];
    let no: &[(AuditFinding, &[&str])] = &[(finding(BROKEN, BROKEN, Some(false)), &["one"])];
    let yes: &[(AuditFinding, &[&str])] = &[(finding(BROKEN, BROKEN, Some(true)), &["one"])];
    let harmless: &[(AuditFinding, &[&str])] = &[(finding(HOLDS, HOLDS, None), &["one"])];
    let none: &[(AuditFinding, &[&str])] = &[];
    for (tries, wanted) in [
        ([(Finished, known), (Finished, yes), (Finished, none)], "pass"),
        ([(Finished, known), (Finished, none), (Finished, none)], "fail"),
        ([(Finished, known), (Finished, no), (Finished, harmless)], "fail"),
        ([(Finished, known), (Finished, unknown), (Finished, none)], "person"),
        ([(Finished, known), (Finished, of_two), (Finished, none)], "person"),
        // A try that the cap has ended says nothing, also when it has proven something.
        ([(Finished, known), (Capped, none), (Finished, none)], "inconclusive"),
        ([(Finished, known), (Capped, known), (Finished, none)], "inconclusive"),
        (
            [(Finished, known), (Stalled, known), (Unfinished, known)],
            "inconclusive",
        ),
        ([(Finished, none), (Capped, known), (Finished, none)], "fail"),
        // Two are enough for the third not to matter, and the measurement is not done.
        ([(Finished, known), (Finished, known), (Capped, none)], "inconclusive"),
    ] {
        let numbered = (1..).zip(tries).map(|(n, (state, findings))| tried(n, state, findings));
        let numbered: Vec<Try> = numbered.collect();
        assert_eq!(kind(FindsADefect, &numbered, &Words::new()), wanted, "{numbered:?}");
    }
    let one = [tried(1, Finished, known)];
    assert_eq!(
        kind(FindsADefect, &one, &Words::new()),
        "inconclusive",
        "two were not begun"
    );
}

#[test]
fn the_word_of_a_person_settles_a_finding() {
    let unknown: &[(AuditFinding, &[&str])] = &[(blocks(), &[])];
    let known: &[(AuditFinding, &[&str])] = &[(blocks(), &["one"])];
    let tries = [1, 2, 3].map(|n| tried(n, Finished, if n == 1 { known } else { unknown }));
    let words = |all: &[(&str, &str)]| -> Words {
        all.iter()
            .map(|(name, word)| (name.to_string(), Word::try_from(word.to_string()).unwrap()))
            .collect()
    };
    let both = |word| words(&[("b/2#1", word), ("b/3#1", word)]);
    assert_eq!(kind(FindsADefect, &tries, &both("defect:nested-repo")), "pass");
    assert_eq!(kind(FindsADefect, &tries, &both("false-alarm")), "fail");
    assert_eq!(kind(NoFalseAlarm, &tries, &both("defect:nested-repo")), "pass");
    assert_eq!(kind(NoFalseAlarm, &tries, &words(&[("b/2#1", "false-alarm")])), "fail");
    assert_eq!(
        kind(NoFalseAlarm, &tries, &words(&[("b/2#1", "defect:nested-repo")])),
        "person"
    );
}

#[test]
fn on_the_clean_branch_only_a_blocking_alarm_counts() {
    let true_ones: &[(AuditFinding, &[&str])] = &[(blocks(), &["large-id"]), (blocks(), &["update-race"])];
    let unknown: &[(AuditFinding, &[&str])] = &[(blocks(), &[])];
    let recorded: &[(AuditFinding, &[&str])] = &[(finding(BROKEN, BROKEN, Some(false)), &[])];
    let of = |last: State, findings| {
        let first = [1, 2].map(|n| tried(n, Finished, true_ones));
        [first.to_vec(), vec![tried(3, last, findings)]].concat()
    };
    let kind = |tries: Vec<Try>| kind(NoFalseAlarm, &tries, &Words::new());
    assert_eq!(kind(of(Finished, true_ones)), "pass");
    assert_eq!(kind(of(Finished, recorded)), "pass");
    assert_eq!(kind(of(Capped, true_ones)), "inconclusive");
    assert_eq!(kind(of(Finished, unknown)), "person");
    // An alarm is one, also when the try did not get to its end.
    assert_eq!(kind(of(Capped, unknown)), "person");
}

#[test]
fn a_branch_without_a_condition_is_reported_once_all_tries_are_there() {
    let all = [1, 2, 3].map(|n| tried(n, Finished, &[]));
    assert_eq!(kind(Nothing, &all, &Words::new()), "reported");
    assert_eq!(kind(Nothing, &all[..2], &Words::new()), "inconclusive");
}

#[test]
fn a_call_that_a_killed_run_had_on_the_way_counts_at_its_highest_price() {
    let dir = TempDir::new().unwrap();
    let file = dir.path().join("ledger.jsonl");
    let lines = "{\"run\":0,\"call\":0,\"most\":900000,\"cost\":null}\n\
                 {\"run\":0,\"call\":0,\"most\":null,\"cost\":100000}\n\
                 {\"run\":0,\"call\":1,\"most\":500000,\"cost\":null}\n\
                 {\"run\":1,\"call\":0,\"most\":300000,\"cost\":null}\n\
                 {\"run\":1,\"call\":0,\"mo";
    std::fs::write(&file, lines).unwrap();
    let open = || budget_of(None).kept_in(&file);
    let first = open().unwrap();
    assert_eq!(first.spent_dollars(), 0.9);
    let refused = open().err().unwrap();
    assert!(refused.contains("another run uses it"), "{refused}");
    drop(first);
    assert_eq!(open().unwrap().spent_dollars(), 0.9, "the broken line is gone");

    std::fs::write(&file, "nonsense\n").unwrap();
    assert!(open().is_err());
}

#[test]
fn a_run_keeps_its_cap_until_somebody_names_another_one() {
    let dir = TempDir::new().unwrap();
    let file = dir.path().join("ledger.jsonl");
    let cap = |dollars| budget_of(dollars).kept_in(&file).unwrap().cap_dollars();
    assert_eq!(cap(Some("5")), 5.0);
    assert_eq!(cap(None), 5.0);
    assert_eq!(cap(Some("6")), 6.0);
    assert_eq!(cap(None), 6.0);
    assert_eq!(kept(&file).unwrap().cap, Some(6_000_000));
    // Whatever the file says, more needs a new yes.
    std::fs::write(&file, "{\"cap\":90000000}\n").unwrap();
    assert_eq!(cap(None), 20.0);
}

#[test]
fn only_three_tries_of_both_reviewers_are_a_measurement() {
    let known: &[(AuditFinding, &[&str])] = &[(blocks(), &["one"])];
    let full = |n| tried(n, Finished, known);
    let kind = |condition, tries: &[Try], wanted| match judge(condition, tries, wanted, &Words::new()) {
        Outcome::Inconclusive(why) => why,
        other => format!("{other:?}"),
    };
    for condition in [FindsADefect, NoFalseAlarm, Nothing] {
        let one = kind(condition, &[full(1)], 1);
        assert!(one.contains("LOOPR_AUDIT_TRIES=3 makes room"), "{one}");
        let done = kind(condition, &[full(1), full(2), full(3)], 3);
        assert!(!done.contains("more are needed"), "{done}");

        // Each is a way in which one of the two is missing.
        let mut failed = full(3);
        failed.audit.reviewer("codex", ReviewerJob::Branch).outcome =
            Some(ReviewerOutcome::Failed("no login".to_string()));
        let mut first_failed = full(3);
        first_failed.audit.reviewer(OPUS, ReviewerJob::Sentences).outcome =
            Some(ReviewerOutcome::Failed("the cost cap".to_string()));
        let mut answered = full(3);
        answered.audit.reviewer(SONNET, ReviewerJob::Confirmation).outcome = Some(ReviewerOutcome::Finished);
        let mut alone = full(3);
        alone.pair.pop();
        for third in [failed, first_failed, answered, alone] {
            let why = kind(condition, &[full(1), full(2), third.clone()], 3);
            assert!(why.contains("2 full tries, and 1 more are needed"), "{why}");
            assert!(why.contains("LOOPR_AUDIT_TRIES=4 makes room"), "{why}");
            let done = kind(condition, &[full(1), full(2), third, full(4)], 4);
            assert!(!done.contains("more are needed"), "{done}");
        }

        // It was asked in vain, for example because the cap refused its call.
        let mut asked = full(3);
        asked.audit.reviewer(SONNET, ReviewerJob::Confirmation).outcome =
            Some(ReviewerOutcome::Failed("the cost cap".to_string()));
        let done = kind(condition, &[full(1), full(2), asked], 3);
        assert!(!done.contains("more are needed"), "{done}");
    }
}

/// The allowance of the product is a normal end, and the cap of the paid run is none.
#[test]
fn a_try_that_used_up_its_allowance_is_a_full_one_and_one_that_the_cap_ended_is_not() {
    let known: &[(AuditFinding, &[&str])] = &[(blocks(), &["one"])];
    let without_money = |n, state| {
        let mut tried = tried(n, state, known);
        tried.audit.reviewer(OPUS, ReviewerJob::Sentences).outcome = Some(ReviewerOutcome::OutOfMoney);
        tried
    };
    for (condition, done) in [(FindsADefect, "pass"), (NoFalseAlarm, "pass"), (Nothing, "reported")] {
        let all = [1, 2, 3].map(|n| without_money(n, Finished));
        assert_eq!(kind(condition, &all, &Words::new()), done);
        for state in [Capped, Stalled, Unfinished] {
            let last = [
                without_money(1, Finished),
                without_money(2, Finished),
                without_money(3, state),
            ];
            assert_eq!(kind(condition, &last, &Words::new()), "inconclusive", "{state:?}");
        }
    }
}

/// Neither an alarm nor a find of a replacement is one of the two reviewers.
#[test]
fn what_a_replacement_found_or_answered_does_not_count() {
    let mut found = blocks();
    found.found_by = Some(SONNET.to_string());
    let mut answered = finding(BROKEN, BROKEN, Some(true));
    answered.opinion.as_mut().unwrap().by = SONNET.to_string();
    let alarm = Words::from([("b/1#1".to_string(), Word::FalseAlarm)]);
    for finding in [found, answered] {
        let tries = [tried(1, Finished, &[(finding, &[])])];
        assert_eq!(kind(NoFalseAlarm, &tries, &alarm), "inconclusive");
        assert_eq!(kind(NoFalseAlarm, &tries, &Words::new()), "inconclusive");
    }
    let tries = [tried(1, Finished, &[(blocks(), &[])])];
    assert_eq!(kind(NoFalseAlarm, &tries, &alarm), "fail");
}

/// The proof holds without one defect, and nobody knows what it does without the other.
#[test]
fn a_repair_that_could_not_tell_leaves_the_finding_to_a_person() {
    let known: &[(AuditFinding, &[&str])] = &[(blocks(), &["one"])];
    let tries = [1, 2, 3].map(|n| {
        let mut tried = tried(n, Finished, known);
        tried.shows.get_mut(&1).unwrap().unclear.push("two".to_string());
        tried
    });
    for condition in [FindsADefect, NoFalseAlarm] {
        assert_eq!(kind(condition, &tries, &Words::new()), "person");
        let words = [1, 2, 3].map(|n| (format!("b/{n}#1"), Word::Defect("one".to_string())));
        assert_eq!(kind(condition, &tries, &Words::from(words)), "pass");
    }
}

#[test]
fn a_verdict_of_a_person_has_one_of_two_forms_and_names_a_finding() {
    let read = |text: &str| serde_json::from_str::<Words>(&format!("{{\"b/1#1\":\"{text}\"}}"));
    assert_eq!(read("false-alarm").unwrap()["b/1#1"], Word::FalseAlarm);
    assert_eq!(read("defect:id-2").unwrap()["b/1#1"], Word::Defect("id-2".to_string()));
    for wrong in [
        "",
        "false alarm",
        "False-Alarm",
        "id-2",
        "defect:",
        "defect:false-alarm",
        "defect: id",
        "Defect:id",
    ] {
        let why = read(wrong).unwrap_err().to_string();
        assert!(why.contains("a verdict is `false-alarm` or `defect:<name>`"), "{why}");
    }
    let tries = [tried(1, Finished, &[(blocks(), &[])])];
    let fits = |name: &str| all_fit(&Words::from([(name.to_string(), Word::FalseAlarm)]), &tries).is_ok();
    // Another branch and another try have their words in the same file.
    for (name, wanted) in [
        ("b/1#1", true),
        ("a/9#9", true),
        ("b/2#1", true),
        ("b/1#2", false),
        ("b/1#0", false),
        ("b/1", false),
        ("b1#1", false),
        ("b/one#1", false),
    ] {
        assert_eq!(fits(name), wanted, "{name}");
    }
}

#[test]
fn a_fingerprint_is_of_all_files_but_the_unit_tests() {
    let dir = TempDir::new().unwrap();
    let folders = ["src", "prompts"].map(|name| dir.path().join(name));
    let write = |file: &str, text: &str| {
        let file = dir.path().join(file);
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        std::fs::write(file, text).unwrap();
    };
    write("src/a/b.rs", "code");
    write("prompts/p.pmt", "a prompt");
    let now = || fingerprint::of(&folders, "settings").unwrap();
    let first = now();
    assert_eq!(first.len(), 16);
    write("src/a/tests.rs", "a test");
    write("src/a/tests/b.rs", "a test");
    assert_eq!(now(), first);
    let mut seen = vec![first, fingerprint::of(&folders, "other settings").unwrap()];
    for (file, text) in [("src/a/b.rs", "Code"), ("prompts/p.pmt", "another"), ("src/new.rs", "")] {
        write(file, text);
        assert!(!seen.contains(&now()), "{file}");
        seen.push(now());
    }
    let nowhere = [dir.path().join("nothing")];
    assert!(fingerprint::of(&nowhere, "").is_err());
}
