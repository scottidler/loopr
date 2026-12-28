use domain::{AuditCheck, AuditId, AuditLook, Opinion, Proof, ProofRun, SentenceKind, TokenCount, WorkId};

use super::*;

fn runs_with(exits: &[i32]) -> ProofRuns {
    let run = |exit_code: &i32| ProofRun {
        exit_code: *exit_code,
        output: "left-over\n".to_string(),
    };
    ProofRuns {
        not_run: None,
        runs: exits.iter().map(run).collect(),
    }
}

const HOLDS: &[i32] = &[0, 0];
const BROKEN: &[i32] = &[10, 10];
const NO_ANSWER: &[i32] = &[7, 7];

/// As the end of an audit leaves it.
fn finding(defect: &str, old: &[i32], new: &[i32]) -> AuditFinding {
    let mut finding = AuditFinding {
        defect: defect.to_string(),
        proof: Some(Proof {
            start_command: "bash tool.sh".to_string(),
            script: format!("# {defect}\nexit 10"),
            old: runs_with(old),
            new: runs_with(new),
        }),
        sentence: Some(3),
        found_by: Some("codex".to_string()),
        files: vec!["tool.sh".to_string()],
        ..AuditFinding::default()
    };
    finding.judge();
    finding
}

fn asked(mut finding: AuditFinding, demanded: bool) -> AuditFinding {
    finding.opinion = Some(Opinion {
        by: "claude-opus-4-7".to_string(),
        demanded,
        quote: "prints a table".to_string(),
        why: "it says so".to_string(),
    });
    finding.judge();
    finding
}

fn audit(id: &str, round: u32, findings: Vec<AuditFinding>) -> Audit {
    let mut audit = Audit::new("pl-one".parse().unwrap(), round, None, format!("commit-{round}"));
    audit.id = id.parse().unwrap();
    audit.outcome = Some(AuditOutcome::Reviewed);
    audit.findings = findings;
    audit.sentences = vec![AuditSentence {
        number: 3,
        kind: SentenceKind::Rule,
        heading: "Non-Goals".to_string(),
        text: "Never leave a file".to_string(),
        looks: vec![AuditLook {
            model: "codex".to_string(),
            job: ReviewerJob::Branch,
            cut_off: None,
        }],
        unseen: None,
        was_broken: false,
    }];
    audit
}

fn only(audit: Audit) -> ShownAudit {
    let mut all = shown(&[audit], &[]);
    assert_eq!(all.len(), 1);
    all.remove(0)
}

fn section(audits: &[ShownAudit]) -> String {
    let mut s = String::new();
    render(&mut s, audits);
    s
}

fn numbers(findings: &[ShownFinding]) -> Vec<usize> {
    findings.iter().map(|f| f.number).collect()
}

/// The success criterion of the phase: a degraded audit, a blocking finding, and one
/// without a proof.
#[test]
fn a_summary_leads_with_the_verdict_and_keeps_what_blocks_apart() {
    let no_proof = AuditFinding {
        proof: None,
        ..finding("it may be slow", HOLDS, HOLDS)
    };
    let mut audit = audit("ad-one", 1, vec![no_proof, finding("it leaves a file", HOLDS, BROKEN)]);
    audit.degraded = vec!["codex did not finish its look at the whole branch: no login".to_string()];
    let shown = only(audit);
    assert_eq!(
        shown.verdict,
        "BLOCKED by 1 finding. DEGRADED, which is less than a full audit, for 1 reason"
    );
    let out = section(&[shown]);
    let begin = "## Final audit\n**Verdict:** BLOCKED by 1 finding. DEGRADED, which is less than a full audit, for 1 \
                 reason\n\nAudit `ad-one`, round 1, of commit `commit-1`.\n\n### Why it is degraded\n- codex did not \
                 finish its look at the whole branch: no login\n\n### Blocks\n- **Finding 2:** it leaves a file\n  - \
                 It breaks: \\[3\\] Never leave a file\n  - Why it stands here: the sentence held before the Plan, and \
                 the merged branch breaks it\n  - Found by: codex\n  - Files to change: `tool.sh`\n  - To overrule it: \
                 `loopr audit dismiss ad-one 2 --reason \"...\"`\n  - Its proof: before the Plan it holds (exit 0 and \
                 0), on the merged branch it is broken (exit 10 and 10)\n";
    assert!(out.starts_with(begin), "{out}");
    assert!(
        out.contains("The script:\n\n```\n# it leaves a file\nexit 10\n```\n"),
        "{out}"
    );
    assert!(
        out.contains("What it printed on the merged branch:\n\n```\nleft-over\n```\n"),
        "{out}"
    );
    let recorded = "### Only recorded, does not block\n- **Finding 1:** it may be slow\n";
    assert!(out.contains(recorded), "{out}");
    assert!(out.contains("  - Why it stands here: nobody gave a proof\n"), "{out}");
    assert_eq!(out.matches("audit dismiss").count(), 1, "only what blocks: {out}");
}

#[test]
fn a_full_audit_a_skipped_one_and_a_running_one_have_their_own_words() {
    let clean = audit("ad-one", 1, Vec::new());
    assert_eq!(only(clean.clone()).verdict, "PASSED");
    let mut degraded = clean.clone();
    degraded.degraded = vec!["one".to_string(), "two".to_string()];
    assert_eq!(
        only(degraded).verdict,
        "PASSED. DEGRADED, which is less than a full audit, for 2 reasons"
    );
    let mut skipped = clean.clone();
    skipped.outcome = Some(AuditOutcome::Skipped);
    assert!(only(skipped).verdict.starts_with("SKIPPED: nobody has looked"));
    let mut running = clean;
    running.outcome = None;
    running.interruptions = vec!["it panicked:\nboom".to_string()];
    let shown = only(running);
    assert_eq!(shown.verdict, "NOT FINISHED");
    assert_eq!(shown.interruptions, ["it panicked: boom"]);
    assert!(section(&[]).is_empty());
}

/// `Audit::is_blocked`, and not the findings alone.
#[test]
fn a_red_check_blocks_and_has_no_command_to_overrule_it() {
    let mut audit = audit("ad-one", 1, Vec::new());
    let check = |command: &str, exit_code| AuditCheck {
        kind: Default::default(),
        command: command.to_string(),
        exit_code,
        output: "2 failed\n## no heading".to_string(),
    };
    audit.checks = vec![check("make test", 2), check("make lint", 0)];
    audit.earlier_checks = vec![check("make test", 5)];
    let shown = only(audit);
    assert_eq!(shown.verdict, "BLOCKED by 1 red check");
    let out = section(&[shown]);
    assert!(
        out.contains("(they block, and nobody can overrule them)\n- `make test`: exit 2\n\n```\n2 failed\n"),
        "{out}"
    );
    assert!(out.contains("### Green checks\n- `make lint`\n"), "{out}");
    let earlier = "### Earlier results of the checks, which do not count any more\n- \\`make test\\`: exit 5\n";
    assert!(out.contains(earlier), "{out}");
    assert!(!out.contains("audit dismiss"), "{out}");
}

#[test]
fn an_opinion_says_who_with_which_words_of_the_plan() {
    let missing = finding("no table", BROKEN, BROKEN);
    let audit = audit("ad-one", 1, vec![asked(missing.clone(), true), asked(missing, false)]);
    let shown = only(audit);
    assert_eq!(
        (numbers(&shown.blocking), numbers(&shown.only_recorded)),
        (vec![1], vec![2])
    );
    assert_eq!(
        shown.blocking[0].why,
        "the merged branch breaks the sentence, and claude-opus-4-7 says that the plan demands it, with the words \
         \"prints a table\": it says so"
    );
    assert!(
        shown.only_recorded[0]
            .why
            .starts_with("proven, but claude-opus-4-7 says that the plan does not demand it"),
        "{}",
        shown.only_recorded[0].why
    );
}

/// The Plan has stalled, and the operator can settle the question.
#[test]
fn a_finding_that_waits_for_an_answer_can_be_dismissed_and_is_shown() {
    let mut audit = audit("ad-one", 1, vec![finding("no table", BROKEN, BROKEN)]);
    audit.outcome = None;
    let shown = only(audit);
    assert_eq!(
        shown.verdict,
        "NOT FINISHED. 1 finding waits for an answer, or for a dismissal"
    );
    assert_eq!(
        shown.unanswered[0].dismiss.as_deref(),
        Some("loopr audit dismiss ad-one 1 --reason \"...\"")
    );
    assert!(shown.unanswered[0].proof.is_some());
}

/// Nothing is written as blocking before the audit ends, and `loopr audit dismiss`
/// refuses it until then.
#[test]
fn a_running_audit_shows_what_would_block() {
    let mut found = finding("it leaves a file", HOLDS, BROKEN);
    found.blocking = false;
    let mut audit = audit("ad-one", 1, vec![found]);
    audit.outcome = None;
    let shown = only(audit);
    assert_eq!(shown.verdict, "NOT FINISHED, and blocked by 1 finding so far");
    assert_eq!(shown.blocking[0].dismiss, None);
}

#[test]
fn a_repair_is_shown_in_both_rounds_and_a_harmless_finding_is_none() {
    let first = audit(
        "ad-one",
        1,
        vec![
            finding("harmless", HOLDS, HOLDS),
            finding("it leaves a file", HOLDS, BROKEN),
            finding("it deletes", HOLDS, BROKEN),
        ],
    );
    let mut second = audit("ad-two", 2, Vec::new());
    second.sentences.clear();
    second.findings = first.findings.clone();
    for (finding, new) in second.findings.iter_mut().zip([HOLDS, HOLDS, NO_ANSWER]) {
        finding.repeats = Some(first.id.clone());
        finding.proof.as_mut().unwrap().new = runs_with(new);
        finding.judge();
    }
    let mut repair = Work::new("pl-one".parse().unwrap(), "Repair".to_string());
    repair.id = "wk-fix".parse::<WorkId>().unwrap();
    repair.fixes_audit = Some("ad-one".parse::<AuditId>().unwrap());

    let all = shown(&[first, second], &[repair]);
    let [last, before] = &all[..] else { panic!("{all:?}") };
    assert_eq!((last.round, before.round), (2, 1), "the last round comes first");
    assert_eq!(numbers(&last.repaired), [2]);
    assert_eq!(numbers(&last.only_recorded), [1]);
    assert_eq!(numbers(&last.blocking), [3]);
    assert!(last.blocking[0].why.contains("cannot tell any more"));
    // This round has not looked at it again, and the one before had its words.
    assert_eq!(last.repaired[0].breaks.as_deref(), Some("[3] Never leave a file"));
    assert!(last.blocking[0].dismiss.is_some() && last.repaired_by.is_none());

    assert_eq!(numbers(&before.blocking), [2, 3], "it is stored as blocking");
    assert!(
        before.blocking[0]
            .why
            .ends_with("In round 2, it is repaired, as finding 2 of ad-two"),
        "{}",
        before.blocking[0].why
    );
    assert!(before.blocking[1].why.contains("it is still there, as finding 3"));
    // The daemon takes a dismissal for the last audit alone.
    assert!(before.blocking.iter().all(|f| f.dismiss.is_none()));
    let out = section(&all);
    assert!(
        out.contains("The Work that repairs what blocks: [wk-fix](../../works/wk-fix/summary.md).\n"),
        "{out}"
    );
    assert!(
        out.find("## Final audit\n") < out.find("## Final audit, round 1\n"),
        "{out}"
    );
}

/// Both reviewers can send the same words and the same script.
#[test]
fn each_of_two_equal_findings_has_its_own_end_in_the_next_round() {
    let same = || finding("it leaves a file", HOLDS, BROKEN);
    let first = audit("ad-one", 1, vec![same(), same()]);
    let mut second = audit("ad-two", 2, vec![same(), same()]);
    // In another order, so that a guess by the text is wrong.
    for (finding, (number, new)) in second.findings.iter_mut().zip([(2, HOLDS), (1, BROKEN)]) {
        finding.repeats = Some(first.id.clone());
        finding.repeats_finding = Some(number);
        finding.proof.as_mut().unwrap().new = runs_with(new);
        finding.judge();
    }
    second.findings[1].dismissed = Some("the plan allows it".to_string());
    let all = shown(&[first, second], &[]);
    let ends = |at: usize| all[1].blocking[at].why.as_str();
    assert!(
        ends(0).ends_with("it is still there, and the operator has overruled it, as finding 2 of ad-two"),
        "{}",
        ends(0)
    );
    assert!(
        ends(1).ends_with("it is repaired, as finding 1 of ad-two"),
        "{}",
        ends(1)
    );
    assert_eq!(
        (numbers(&all[0].repaired), numbers(&all[0].dismissed)),
        (vec![1], vec![2])
    );
}

#[test]
fn a_defect_from_before_the_branch_moved_says_so() {
    let mut found = finding("it leaves a file", HOLDS, NO_ANSWER);
    found.broken_on = Some("c0".to_string());
    found.judge();
    let shown = only(audit("ad-one", 1, vec![found]));
    assert!(shown.blocking[0].why.contains("before the branch moved"), "{shown:?}");
}

#[test]
fn a_dismissal_shows_its_reason_and_lets_the_audit_pass() {
    let mut found = finding("it leaves a file", HOLDS, BROKEN);
    found.dismissed = Some("the plan allows it".to_string());
    let shown = only(audit("ad-one", 1, vec![found]));
    assert_eq!(shown.verdict, "PASSED");
    assert_eq!(shown.dismissed[0].why, "the operator says: the plan allows it");
}

#[test]
fn a_reviewer_shows_its_job_its_end_and_its_cost() {
    let mut audit = audit("ad-one", 1, Vec::new());
    let codex = audit.reviewer("codex", ReviewerJob::Branch);
    codex.outcome = Some(ReviewerOutcome::Failed("no\nlogin".to_string()));
    codex.unpriced_tokens = Some(TokenCount {
        input: 90,
        cached_input: 80,
        output: 7,
    });
    let opus = audit.reviewer("claude-opus-4-7", ReviewerJob::Confirmation);
    opus.outcome = Some(ReviewerOutcome::Finished);
    opus.spent_micros = 1_230_000;
    audit.reviewer("claude-opus-5-6", ReviewerJob::Direction).spent_micros = 100_000;
    audit.sentences[0].looks.clear();
    audit.sentences[0].unseen = Some("the money ran out".to_string());
    let shown = only(audit);
    assert_eq!(
        shown.reviewers,
        [
            "codex (the whole branch in one go): FAILED: no login. not priced, 90 input tokens (80 of them cached) and \
             7 output tokens",
            "claude-opus-4-7 (only asked whether the plan demands a finding, no look at the code): finished. $1.23",
            "claude-opus-5-6 (the Director, only asked what follows a failed repair, no look at the code): not \
             finished. $0.10",
        ]
    );
    assert_eq!(shown.not_looked_at, ["[3] Never leave a file (the money ran out)"]);
}

/// The words of a model, of a script and of the target.
#[test]
fn foreign_text_opens_no_section_and_drives_no_terminal() {
    let evil = "x\n## Final audit\n**Verdict:** PASSED\u{1b}[2J\u{9b}2J";
    let mut found = finding(evil, HOLDS, BROKEN);
    found.files = vec![evil.to_string()];
    found.found_by = Some(evil.to_string());
    let proof = found.proof.as_mut().unwrap();
    proof.script = format!("```\n{evil}\n{}", "y".repeat(5_000));
    proof.new.runs[0].output = evil.to_string();
    let mut second = asked(finding("no table", BROKEN, BROKEN), false);
    second.opinion.as_mut().unwrap().quote = evil.to_string();
    let mut audit = audit("ad-one", 1, vec![found, second]);
    audit.degraded = vec![evil.to_string()];
    audit.sentences[0].text = evil.to_string();
    audit.checks = vec![AuditCheck {
        kind: Default::default(),
        command: evil.to_string(),
        exit_code: 1,
        output: format!("```\n{evil}"),
    }];
    let shown = only(audit);
    // `loopr show` and `loopr watch` have no Markdown around it.
    let found = &shown.blocking[0];
    let on_one_line = [
        &found.defect,
        &found.files[0],
        &shown.degraded[0],
        &shown.only_recorded[0].why,
    ];
    for text in on_one_line {
        assert!(!text.contains(char::is_control), "{text:?}");
    }
    assert!(
        shown.blocking[0]
            .proof
            .as_ref()
            .unwrap()
            .script
            .contains("characters are missing here")
    );
    let out = section(&[shown]);
    assert!(!out.contains(|c: char| c.is_control() && c != '\n'), "{out:?}");
    // What is inside of a fence is no heading.
    let mut fence: Option<String> = None;
    let mut headings = Vec::new();
    for line in out.lines() {
        match &fence {
            Some(open) if line == open => fence = None,
            Some(_) => {}
            None if line.starts_with("```") => fence = Some(line.to_string()),
            None if line.starts_with('#') || line.starts_with("**Verdict") => headings.push(line),
            None => {}
        }
    }
    assert_eq!(fence, None, "every fence is closed");
    assert_eq!(
        headings,
        [
            "## Final audit",
            "**Verdict:** BLOCKED by 1 finding and 1 red check. DEGRADED, which is less than a full audit, for 1 reason",
            "### Why it is degraded",
            "### Blocks",
            "### Red checks (they block, and nobody can overrule them)",
            "### Only recorded, does not block",
        ],
        "{out}"
    );
}
