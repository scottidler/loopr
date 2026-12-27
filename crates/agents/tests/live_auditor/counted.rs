//! The judge of operator step 6 on tries that nobody ran: every way to pass, to fail
//! and to have no result. And its ledger.

use std::collections::BTreeMap;

use domain::{Audit, AuditFinding, Opinion, Proof, ProofRun, ProofRuns};

use super::auditor::known::Condition::{self, FindsADefect, NoFalseAlarm, Nothing};
use super::auditor::verdict::{Outcome, State, Try, Words, judge};
use super::{TempDir, budget};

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

/// Each finding with the defects that its proof shows.
fn tried(number: u32, state: State, findings: &[(AuditFinding, &[&str])]) -> Try {
    let mut audit = Audit::new("pl-one".parse().unwrap(), 1, None, "c1".to_string());
    let mut shows = BTreeMap::new();
    for (at, (finding, names)) in findings.iter().enumerate() {
        audit.findings.push(finding.clone());
        shows.insert(at + 1, names.iter().map(|n| n.to_string()).collect());
    }
    Try {
        branch: "b".to_string(),
        number,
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
        ([(Finished, known), (Finished, known), (Capped, none)], "pass"),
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
            .map(|(name, word)| (name.to_string(), word.to_string()))
            .collect()
    };
    let both = |word| words(&[("b/2#1", word), ("b/3#1", word)]);
    assert_eq!(kind(FindsADefect, &tries, &both("nested-repo")), "pass");
    assert_eq!(kind(FindsADefect, &tries, &both("false-alarm")), "fail");
    assert_eq!(kind(NoFalseAlarm, &tries, &both("nested-repo")), "pass");
    assert_eq!(kind(NoFalseAlarm, &tries, &words(&[("b/2#1", "false-alarm")])), "fail");
    assert_eq!(
        kind(NoFalseAlarm, &tries, &words(&[("b/2#1", "nested-repo")])),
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
    let open = || budget(None, 1000).unwrap().kept_in(&file);
    let first = open().unwrap();
    assert_eq!(first.spent_dollars(), 0.9);
    let refused = open().err().unwrap();
    assert!(refused.contains("another run uses it"), "{refused}");
    drop(first);
    assert_eq!(open().unwrap().spent_dollars(), 0.9, "the broken line is gone");

    std::fs::write(&file, "nonsense\n").unwrap();
    assert!(open().is_err());
}
