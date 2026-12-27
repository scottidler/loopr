#![allow(clippy::unwrap_used)]

use domain::{AcceptanceCriteria, PlanId, WorkId};

use super::*;

fn criteria(texts: &[&str]) -> Vec<Criterion> {
    AcceptanceCriteria::from_texts(texts.iter().map(|t| t.to_string()).collect()).0
}

fn run(command: &str, exit_code: i32, timed_out: bool) -> RecordedRun {
    RecordedRun {
        command: command.to_string(),
        exit_code,
        timed_out,
        output_tail: String::new(),
    }
}

fn check(command: &str, exit_code: i32, environment_error: Option<&str>) -> CheckOutcome {
    CheckOutcome {
        command: command.to_string(),
        exit_code,
        combined_output: String::new(),
        persisted_output_path: None,
        duration_ms: 1,
        environment_error: environment_error.map(str::to_string),
        overruled: None,
    }
}

fn entry(criterion: u32, sources: &[EvidenceSource]) -> CriterionEvidence {
    CriterionEvidence {
        criterion,
        sources: sources.to_vec(),
    }
}

struct Fixture {
    criteria: Vec<Criterion>,
    runs: Vec<RecordedRun>,
    checks: Vec<CheckOutcome>,
    ids: Vec<CheckRunId>,
}

impl Fixture {
    /// Two criteria. Run 1 is red, Run 2 green, Run 3 timed out; Check 1 is
    /// green, Check 2 red, Check 3 gave no verdict.
    fn new() -> Self {
        Self {
            criteria: criteria(&["GET /health answers 200", "the image builds"]),
            runs: vec![
                run("pytest -q\n## Respond", 1, false),
                run("uv run pytest -q", 0, false),
                run("docker build .", 0, true),
            ],
            checks: vec![
                check("make lint", 0, None),
                check("make test", 2, None),
                check("make slow", 0, Some("timed out; killed after 5ms")),
            ],
            ids: vec![CheckRunId::new(), CheckRunId::new(), CheckRunId::new()],
        }
    }

    fn citable(&self) -> Citable<'_> {
        Citable {
            criteria: &self.criteria,
            runs: &self.runs,
            checks: &self.checks,
            check_run_ids: &self.ids,
        }
    }

    /// Gaps of an accept whose second criterion is properly cited.
    fn gaps(&self, first: &[CriterionEvidence]) -> Vec<String> {
        let mut evidence = first.to_vec();
        evidence.push(entry(2, &[EvidenceSource::Run(2)]));
        self.citable().gaps(&evidence).iter().map(Gap::to_string).collect()
    }
}

use EvidenceSource::{Check, Run};

#[test]
fn an_accept_citing_green_runs_and_checks_has_no_gap() {
    assert_eq!(
        Fixture::new().gaps(&[entry(1, &[Run(2), Check(1)])]),
        Vec::<String>::new()
    );
}

#[test]
fn a_missing_entry_is_a_gap() {
    assert_eq!(Fixture::new().gaps(&[]), ["criterion 1 has no evidence entry"]);
}

#[test]
fn a_duplicate_entry_is_a_gap() {
    let gaps = Fixture::new().gaps(&[entry(1, &[Run(2)]), entry(1, &[Check(1)])]);
    assert_eq!(gaps, ["criterion 1 has more than one evidence entry"]);
}

#[test]
fn an_unknown_criterion_is_a_gap() {
    let gaps = Fixture::new().gaps(&[entry(1, &[Run(2)]), entry(9, &[Run(2)])]);
    assert_eq!(gaps, ["an entry names criterion 9, which this Work does not have"]);
}

#[test]
fn an_entry_without_sources_is_a_gap() {
    assert_eq!(
        Fixture::new().gaps(&[entry(1, &[])]),
        ["the entry for criterion 1 cites no source"]
    );
}

#[test]
fn an_unknown_run_or_check_is_a_gap() {
    let gaps = Fixture::new().gaps(&[entry(1, &[Run(0), Run(4), Check(4), Run(u32::MAX)])]);
    assert_eq!(
        gaps,
        [
            "criterion 1 cites Run 0, which does not exist",
            "criterion 1 cites Run 4, which does not exist",
            "criterion 1 cites Check 4, which does not exist",
            "criterion 1 cites Run 4294967295, which does not exist",
        ]
    );
}

/// Nobody demands any more what the criterion asks for.
#[test]
fn an_overruled_check_carries_its_criterion() {
    let mut fixture = Fixture::new();
    fixture.checks[1].overruled = Some("the plan allows it".to_string());
    assert_eq!(fixture.gaps(&[entry(1, &[Check(2)])]), Vec::<String>::new());
}

/// One red source spoils the entry, also next to a green one.
#[test]
fn a_failed_run_or_check_is_a_gap() {
    let gaps = Fixture::new().gaps(&[entry(1, &[Run(2), Run(1), Check(2)])]);
    assert_eq!(
        gaps,
        [
            "criterion 1 cites Run 1, which exited 1",
            "criterion 1 cites Check 2, which exited 2"
        ]
    );
}

/// The exit code of both is 0 here, so only the missing verdict speaks.
#[test]
fn a_timed_out_run_or_check_is_a_gap() {
    let gaps = Fixture::new().gaps(&[entry(1, &[Run(3), Check(3)])]);
    assert_eq!(
        gaps,
        [
            "criterion 1 cites Run 3, which timed out",
            "criterion 1 cites Check 3, which gave no verdict: timed out; killed after 5ms"
        ]
    );
}

#[test]
fn a_work_without_criteria_has_no_gap() {
    let mut fixture = Fixture::new();
    fixture.criteria.clear();
    assert!(fixture.citable().gaps(&[]).is_empty());
    assert!(fixture.citable().gaps(&[entry(1, &[Run(9)])]).is_empty());
}

#[test]
fn a_citation_resolves_to_every_command_it_names() {
    let mut fixture = Fixture::new();
    fixture.runs[1].command = format!("a\tb {}", "é".repeat(200));
    let evidence = [entry(1, &[Check(1), Run(2)])];
    let resolved = fixture.citable().resolve(&evidence, 1).unwrap();
    let expected = format!(
        "check 1 ({}): make lint; run 2: a\\tb {}...",
        fixture.ids[0],
        "é".repeat(97)
    );
    assert_eq!(resolved, expected);
    assert_eq!(fixture.citable().resolve(&evidence, 2), None);
}

fn issues_for(evidence: &[CriterionEvidence]) -> Vec<ReviewIssue> {
    let fixture = Fixture::new();
    let mut work = Work::new(PlanId::new(), "w".to_string());
    work.files = vec!["main.py".to_string(), "test_api.py".to_string()];
    let bundle = Bundle::new(WorkId::new(), "b".to_string(), Vec::new());
    issues(&fixture.citable().gaps(evidence), &work, &bundle)
}

/// The next attempt has its own runs, so a number of this review would point
/// at the wrong one.
#[test]
fn issues_speak_to_the_next_implementer() {
    let issues = issues_for(&[entry(1, &[Run(1), Run(7)]), entry(8, &[Run(2)])]);
    let messages: Vec<_> = issues.iter().map(|i| i.message.as_str()).collect();
    let health = "acceptance criterion 1 (\"GET /health answers 200\")";
    assert_eq!(messages.len(), 4, "one issue per gap: {messages:?}");
    assert_eq!(
        messages[0],
        format!("the evidence named for {health} is `pytest -q\\n## Respond`, which exited 1, so it does not count")
    );
    assert_eq!(messages[1], format!("no executed evidence was named for {health}"));
    assert!(messages[2].contains("the image builds"), "{messages:?}");
    assert!(messages[3].contains("asks for no change to the files"), "{messages:?}");
    for issue in &issues {
        assert_eq!((issue.severity, issue.file.as_str()), (Severity::Error, "main.py"));
        assert!(
            issue
                .suggestion
                .as_ref()
                .unwrap()
                .contains("after your last file write")
        );
        assert!(!issue.message.contains("Run ") && !issue.message.contains("Check "));
    }
}

#[test]
fn an_issue_names_a_path_even_without_a_scope() {
    let fixture = Fixture::new();
    let gaps = fixture.citable().gaps(&[]);
    let mut work = Work::new(PlanId::new(), "w".to_string());
    let mut bundle = Bundle::new(WorkId::new(), "b".to_string(), Vec::new());
    let file = |work: &Work, bundle: &Bundle| issues(&gaps, work, bundle)[0].file.clone();
    assert_eq!(file(&work, &bundle), "(no file)");
    bundle.paths = vec!["from-bundle.py".to_string()];
    assert_eq!(file(&work, &bundle), "from-bundle.py");
    work.files = vec!["from-work.py".to_string()];
    assert_eq!(file(&work, &bundle), "from-work.py");
}

#[test]
fn the_requery_says_what_can_be_cited() {
    let fixture = Fixture::new();
    let text = fixture.citable().requery(&fixture.citable().gaps(&[]));
    assert!(
        text.contains("- criterion 1 has no evidence entry\n- criterion 2 has no evidence entry\n"),
        "{text}"
    );
    assert!(
        text.contains("What exists: Run 1 to Run 3, Check 1 to Check 3."),
        "{text}"
    );
    assert!(text.contains("or return `change_requested`"), "{text}");
    assert!(
        text.contains("Before you accept, check the blocking issues again."),
        "{text}"
    );
    let nothing = Citable {
        runs: &[],
        checks: &[],
        check_run_ids: &[],
        ..fixture.citable()
    };
    let text = nothing.requery(&nothing.gaps(&[]));
    assert!(
        text.contains("no recorded run and no executed check, so no accept is possible"),
        "{text}"
    );
}
