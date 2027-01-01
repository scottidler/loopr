//! What follows a repair of the final audit that failed, in a real daemon: it is given up,
//! the Director is asked, and its answer is another repair, a question or the end. The
//! models are scripted. The proofs, the merges and the sandbox are real.

#![allow(clippy::unwrap_used)]

mod common;

use std::sync::mpsc;

use domain::{
    Audit, AuditCheck, AuditFinding, AuditOutcome, CheckKind, Direction, DirectionAnswer, FailedAttempt, FailureCause,
    FailureReason, PlanStatus, Proof, ProofRun, ProofRuns, RedCheck, ReviewerJob, Role, TargetKind, Work, WorkStatus,
};
use loopr::config::Config;
use serde_json::{Value, json};
use store::Store;

use common::audited::wait_until;
use common::repaired::*;

const CAUSE: &str = "the tool still writes where it stands";
const GUIDANCE: &str = "Keep the list, and test the call without an input too.";
const QUESTION: &str = "May the tool write a cache?";

/// A repair with one more file, which only the other Work of the Plan had.
fn repair() -> Value {
    json!({ "cause": CAUSE, "answer": "repair", "guidance": GUIDANCE, "files": ["other.txt"] })
}

fn design() -> Value {
    json!({ "cause": CAUSE, "answer": "design", "question": QUESTION })
}

/// It is right, and changes the file that the first repair could not change.
fn right() -> Attempt {
    Attempt::Proposes(vec![("tool.sh", Some(BEFORE)), ("other.txt", Some("no cache\n"))])
}

fn directions(audit: &Audit) -> usize {
    audit.directions.len()
}

/// What the questions about `audit` have cost, in millionths of a dollar.
fn cost_of_the_questions(audit: &Audit) -> u64 {
    let of_the_director = audit.reviewers.iter().filter(|r| r.job == ReviewerJob::Direction);
    of_the_director.map(|r| r.spent_micros).sum()
}

// ---------- From the first repair to the end ----------

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_merged_repair_that_broke_something_gets_another_one_with_the_words_of_the_director() {
    let Some(case) = Case::new().await else { return };
    let no_list = finding(
        LIST,
        "the list is gone",
        "bash \"$1/tool.sh\" | grep -qx list || exit 10",
    );
    let models = Models::new([
        (own(NO_FILE), vec![leaves_a_file()]),
        (REPAIR.to_string(), vec![no_list]),
    ])
    .repairing([Attempt::Proposes(vec![("tool.sh", Some("echo listless\n"))]), right()])
    .directing([repair()]);
    let daemon = case.start(&models).await;
    let ended = case.ends(&daemon, PlanStatus::Complete).await;
    models.assert_used_up();

    let [first, second] = &ended.fixes[..] else {
        panic!("{:?}", ended.fixes)
    };
    assert_eq!((first.status, first.direction), (WorkStatus::Done, None));
    assert_eq!((second.status, second.direction), (WorkStatus::Done, Some(0)));
    assert_eq!(first.files, ["tests/", "tool.sh"]);
    assert_eq!(second.files, ["other.txt", "tests/", "tool.sh"]);
    let brief = second.brief.as_deref().unwrap();
    let at = |words: &str| brief.find(words).unwrap_or_else(|| panic!("{words}: {brief}"));
    assert!(at(CAUSE) < at(GUIDANCE) && at(GUIDANCE) < at("## Finding 2"), "{brief}");
    assert!(!first.brief.as_deref().unwrap().contains("Director"));
    assert_eq!(
        (case.merged("tool.sh"), case.merged("other.txt")),
        (BEFORE.trim().to_string(), "no cache".to_string())
    );

    let asked_about: Vec<usize> = ended.audits.iter().map(directions).collect();
    assert_eq!(
        asked_about,
        [0, 1, 0],
        "only the second of three audits needs a question"
    );
    assert_eq!(cost_of_the_questions(&ended.audits[1]), DIRECTION_MICROS);
    let told = models.directed.lock().unwrap()[0].clone();
    for words in [
        "it leaves a file",
        "the list is gone",
        "+echo listless",
        "Repairs that are left: 2 of 3.",
    ] {
        assert!(told.contains(words), "{words}: {told}");
    }

    // The same answer in all that a person reads: the last round comes first.
    let shown = case.show(&daemon).await;
    let asked = &shown.audits[1].directions[0];
    assert_eq!(
        (asked.cause.as_str(), asked.guidance.as_deref()),
        (CAUSE, Some(GUIDANCE))
    );
    assert_eq!(asked.work.as_ref(), Some(&second.id));
    let summary = case.summary("plans", case.plan_id().as_ref(), GUIDANCE).await;
    assert!(summary.contains(CAUSE), "{summary}");
    let trace = timeline(&case);
    let ordered = format!("answer 1: one more repair, by the Work {}", second.id);
    for words in [
        "stage direct-repair ok",
        "answer 1: one more repair. No Work has been ordered from it yet",
        "stage order-repair ok",
        &ordered,
        &format!("cause: {CAUSE}"),
        &format!("guidance: {GUIDANCE}"),
    ] {
        assert!(trace.contains(words), "{words}: {trace}");
    }
    daemon.stop().await;
}

/// `loopr logs trace` of the daemons of this target.
fn timeline(case: &Case) -> String {
    let entries = telemetry::read_trace(&common::test_trace_path(case.repo())).unwrap();
    loopr::logs::render(&entries, false, chrono::Offset::fix(&chrono::Utc))
}

/// The branch has not changed, so nobody audits it again before the next repair.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_repair_that_is_given_up_gets_another_one_without_an_audit_in_between() {
    // Its Implementer asks for help, or the Director that runs while it is built does.
    for by_the_director in [false, true] {
        let Some(case) = Case::new().await else { return };
        let first = match by_the_director {
            true => Attempt::Proposes(vec![("tool.sh", Some("echo list\ntouch left-over\n# better\n"))]),
            false => Attempt::AsksForHelp,
        };
        let models = Models::new([(own(NO_FILE), vec![leaves_a_file()])])
            .repairing([first, right()])
            .directing([repair()]);
        if by_the_director {
            *models.needs_help.lock().unwrap() = Some("I do not know the findings".to_string());
        }
        let daemon = case.start(&models).await;
        let ended = case.ends(&daemon, PlanStatus::Complete).await;
        models.assert_used_up();
        let [first, second] = &ended.fixes[..] else {
            panic!("{:?}", ended.fixes)
        };
        assert_eq!((first.status, second.status), (WorkStatus::Abandoned, WorkStatus::Done));
        assert_eq!(first.attempt_count, 1, "no other attempt");
        let Some(FailureReason::Other(why)) = &first.failure_reason else {
            panic!("{:?}", first.failure_reason)
        };
        let words = if by_the_director {
            "I do not know the findings"
        } else {
            "its Implementer asked for help"
        };
        assert!(why.contains("gave this repair up") && why.contains(words), "{why}");
        assert_eq!(second.fixes_audit, first.fixes_audit, "both repair the same audit");
        assert_eq!(second.direction, Some(0));
        assert_eq!((ended.audits.len(), directions(&ended.audits[0])), (2, 1));
        let told = models.directed.lock().unwrap()[0].clone();
        assert!(told.contains("# The repairs that were given up"), "{told}");
        let how_it_ended = if by_the_director { "+# better" } else { "the order says nothing" };
        assert!(told.contains(how_it_ended), "{told}");

        let shown = case.show(&daemon).await;
        let audit = &shown.audits[1];
        assert_eq!(audit.repaired_by, [first.id.clone(), second.id.clone()]);
        assert_eq!(audit.directions[0].work.as_ref(), Some(&second.id));
        let both = format!(
            "[{0}](../../works/{0}/summary.md), [{1}](../../works/{1}/summary.md).",
            first.id, second.id
        );
        case.summary("plans", case.plan_id().as_ref(), &both).await;
        daemon.stop().await;
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_question_about_the_plan_waits_for_the_operator_and_is_asked_once() {
    let Some(case) = Case::new().await else { return };
    let models = Models::new([(own(NO_FILE), vec![leaves_a_file()])])
        .repairing([Attempt::AsksForHelp])
        .directing([design()]);
    let daemon = case.start(&models).await;
    let ended = case.ends(&daemon, PlanStatus::Stalled).await;
    models.assert_used_up();
    for words in [
        CAUSE,
        QUESTION,
        "- [1] it leaves a file",
        "loopr audit dismiss",
        "create a new Plan",
    ] {
        assert!(ended.reason.contains(words), "{words}: {}", ended.reason);
    }
    let shown = case.show(&daemon).await;
    let asked = &shown.audits[0].directions[0];
    assert_eq!(
        (asked.cause.as_str(), asked.question.as_deref()),
        (CAUSE, Some(QUESTION))
    );
    let summary = case
        .summary("plans", case.plan_id().as_ref(), "The question of the Director")
        .await;
    assert!(
        summary.contains(&format!("to you:\n\n```\n{QUESTION}\n```")),
        "{summary}"
    );
    assert!(timeline(&case).contains(&format!("question: {QUESTION}")));

    daemon.stop().await;
    let daemon = case.start(&models).await;
    assert_eq!(daemon.plan(case.plan_id()).await.status, PlanStatus::Stalled);
    case.revive(&daemon).await;
    let again = case.ends(&daemon, PlanStatus::Stalled).await;
    assert_eq!((&again.reason, models.questions()), (&ended.reason, 1));
    assert_eq!(again.fixes.len(), 1);

    case.dismiss(&daemon, &again.audits[0], 1).await;
    case.revive(&daemon).await;
    let ended = case.ends(&daemon, PlanStatus::Complete).await;
    assert_eq!((ended.audits.len(), models.questions()), (1, 1));
    daemon.stop().await;
}

// ---------- The limits ----------

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_plan_never_gets_a_fourth_repair() {
    let Some(case) = Case::new().await else { return };
    let models = Models::new([(own(NO_FILE), vec![leaves_a_file()])])
        .repairing([Attempt::AsksForHelp, Attempt::AsksForHelp, Attempt::AsksForHelp])
        .directing([repair(), repair()]);
    let daemon = case.start(&models).await;
    let ended = case.ends(&daemon, PlanStatus::Stalled).await;
    models.assert_used_up();
    assert!(
        ended.reason.starts_with("no repair is left: `audit.max-repairs` is 3"),
        "{}",
        ended.reason
    );
    let ordered_by: Vec<_> = ended.fixes.iter().map(|w| w.direction).collect();
    assert_eq!(ordered_by, [None, Some(0), Some(1)]);
    daemon.stop().await;
    case.target.revive().await;
    let daemon = case.start(&models).await;
    let ended = case.ends(&daemon, PlanStatus::Stalled).await;
    assert_eq!((ended.fixes.len(), ended.audits.len(), models.questions()), (3, 1, 2));
    daemon.stop().await;
}

// ---------- What an earlier daemon has left ----------

/// `leaves_a_file`, found and proven by a daemon that is gone.
fn found_before() -> AuditFinding {
    let found = leaves_a_file();
    let text = |field: &str| found[field].as_str().unwrap().to_string();
    let twice = |exit_code| ProofRuns {
        not_run: None,
        runs: vec![
            ProofRun {
                exit_code,
                output: String::new(),
            };
            2
        ],
    };
    AuditFinding {
        defect: text("defect"),
        blocking: true,
        sentence: Some(NO_FILE),
        proof: Some(Proof {
            start_command: text("start_command"),
            script: text("script"),
            old: twice(0),
            new: twice(10),
        }),
        ..AuditFinding::default()
    }
}

/// A finished audit of the tip that blocks, and the first repair, which was given up.
struct Left {
    audit: Audit,
    repairs: Vec<Work>,
}

impl Left {
    fn new(case: &Case) -> Self {
        let tip = git(case.repo(), &["rev-parse", &case.branch]);
        let base = git(case.repo(), &["rev-parse", "main"]);
        let mut audit = Audit::new(case.plan_id().clone(), 1, Some(base), tip);
        audit.outcome = Some(AuditOutcome::Reviewed);
        audit.findings = vec![found_before()];
        let first = Self::repair(&audit, None, WorkStatus::Abandoned);
        Self {
            audit,
            repairs: vec![first],
        }
    }

    fn repair(audit: &Audit, direction: Option<usize>, status: WorkStatus) -> Work {
        let mut work = Work::new(audit.plan_id.clone(), "Repair it".to_string());
        work.fixes_audit = Some(audit.id.clone());
        work.direction = direction;
        work.files = vec!["tests/".to_string(), "tool.sh".to_string()];
        work.status = status;
        work.brief = Some("Repair it.".to_string());
        work
    }

    /// The Director has said this about what is open.
    fn answered(mut self, answer: DirectionAnswer) -> Self {
        self.audit.directions.push(Direction {
            findings: self.audit.numbered_open_findings().map(|(number, _)| number).collect(),
            red_checks: self.audit.red_checks().map(RedCheck::from).collect(),
            cause: CAUSE.to_string(),
            answer,
        });
        self
    }

    fn told_to_repair(self) -> Self {
        self.answered(DirectionAnswer::Repair {
            guidance: GUIDANCE.to_string(),
            files: vec!["other.txt".to_string()],
        })
    }

    fn having_spent(mut self, micros: u64) -> Self {
        self.audit
            .reviewer("claude-opus-5-6", ReviewerJob::Sentences)
            .spent_micros = micros;
        self
    }

    async fn save(self, case: &Case) {
        let store = Store::open(case.repo()).await.unwrap();
        store.audits().create(self.audit).await.unwrap();
        for work in self.repairs {
            store.works().create(work).await.unwrap();
        }
        store.close().await.unwrap();
    }
}

/// Killed after the answer was saved, after the Work was created, and after it has ended.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_saved_answer_orders_one_repair_and_is_not_paid_for_again() {
    for killed_after in ["the answer", "the Work", "a merge"] {
        let Some(case) = Case::new().await else { return };
        let mut left = Left::new(&case).told_to_repair();
        let status = match killed_after {
            "the answer" => None,
            "the Work" => Some(WorkStatus::Pending),
            _ => Some(WorkStatus::Done),
        };
        let second = status.map(|status| Left::repair(&left.audit, Some(0), status));
        left.repairs.extend(second);
        left.save(&case).await;
        let mut attempts = vec![right()];
        if status == Some(WorkStatus::Done) {
            case.commit_by_hand(BEFORE);
            attempts.clear();
        }
        let models = Models::default().repairing(attempts);
        let daemon = case.start(&models).await;
        let ended = case.ends(&daemon, PlanStatus::Complete).await;
        models.assert_used_up();
        let ordered_by: Vec<_> = ended.fixes.iter().map(|w| w.direction).collect();
        assert_eq!(ordered_by, [None, Some(0)], "killed after {killed_after}");
        assert_eq!(models.questions(), 0, "killed after {killed_after}");
        assert_eq!(ended.audits.len(), 2);
        if status.is_none() {
            assert_eq!(ended.fixes[1].files, ["other.txt", "tests/", "tool.sh"]);
        }
        daemon.stop().await;
    }
}

/// The repair of the answer was given up as well. That is a new question.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_answer_whose_repair_was_given_up_is_followed_by_another_question() {
    let Some(case) = Case::new().await else { return };
    let mut left = Left::new(&case).told_to_repair();
    left.repairs
        .push(Left::repair(&left.audit, Some(0), WorkStatus::Abandoned));
    left.save(&case).await;
    let models = Models::default().repairing([right()]).directing([repair()]);
    let daemon = case.start(&models).await;
    let ended = case.ends(&daemon, PlanStatus::Complete).await;
    models.assert_used_up();
    assert_eq!((ended.fixes.len(), directions(&ended.audits[0])), (3, 2));
    assert_eq!(ended.fixes[2].direction, Some(1));
    let told = models.directed.lock().unwrap()[0].clone();
    assert!(
        told.contains("# Your earlier answers") && told.contains(GUIDANCE),
        "{told}"
    );
    daemon.stop().await;
}

/// The daemon ended between the end of the last attempt and the end of the repair.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_restart_gives_up_a_repair_that_is_over() {
    let Some(case) = Case::new().await else { return };
    let mut left = Left::new(&case);
    let over = &mut left.repairs[0];
    over.status = WorkStatus::Blocked;
    over.attempt_count = 3;
    over.blocked_cause = Some(FailureCause::ChangesRequested);
    over.blocked_reason = Some("the file is still there".to_string());
    over.failed_attempts.push(FailedAttempt {
        attempt: 3,
        bundle_id: None,
        implementer_run: None,
        cause: FailureCause::ChangesRequested,
        reason: "the file is still there".to_string(),
        changed_files: Default::default(),
        guidance: None,
    });
    left.save(&case).await;
    let models = Models::default().repairing([right()]).directing([repair()]);
    let daemon = case.start(&models).await;
    let ended = case.ends(&daemon, PlanStatus::Complete).await;
    models.assert_used_up();
    assert_eq!((ended.fixes[0].status, ended.fixes.len()), (WorkStatus::Abandoned, 2));
    let told = models.directed.lock().unwrap()[0].clone();
    assert!(
        told.contains("Attempt 3: changes-requested") && told.contains("the file is still there"),
        "{told}"
    );
    daemon.stop().await;
}

/// Neither a call nor a repair is begun without the money for the audit after it. A higher
/// limit uses the answer that is there.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn without_the_money_for_the_next_audit_the_plan_waits_for_a_higher_limit() {
    // With less than $3 left, and with too little above them for a question.
    for (spent, has_answer) in [(7_500_000, true), (7_500_000, false), (6_990_000, false)] {
        let Some(case) = Case::new().await else { return };
        let left = Left::new(&case).having_spent(spent);
        let left = if has_answer { left.told_to_repair() } else { left };
        left.save(&case).await;
        let models = Models::default().repairing([right()]);
        let daemon = case.start(&models).await;
        let ended = case.ends(&daemon, PlanStatus::Stalled).await;
        assert!(ended.reason.contains("`audit.max-cost-usd`"), "{}", ended.reason);
        assert!(ended.reason.contains("- [1] it leaves a file"), "{}", ended.reason);
        assert_eq!((ended.fixes.len(), models.questions()), (1, 0));
        daemon.stop().await;

        if !has_answer {
            models.directions.lock().unwrap().push_back(repair());
        }
        case.target.revive().await;
        let more = |config: &mut Config| config.audit.max_cost_usd = 20.0;
        let daemon = case.start_with(&models, more).await;
        let ended = case.ends(&daemon, PlanStatus::Complete).await;
        models.assert_used_up();
        assert_eq!((ended.fixes.len(), models.questions()), (2, usize::from(!has_answer)));
        daemon.stop().await;
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_saved_repair_waits_for_a_higher_number_of_repairs() {
    let Some(case) = Case::new().await else { return };
    Left::new(&case).told_to_repair().save(&case).await;
    let models = Models::default().repairing([right()]);
    let daemon = case.start_with(&models, one_repair).await;
    let ended = case.ends(&daemon, PlanStatus::Stalled).await;
    assert!(ended.reason.contains("`audit.max-repairs` is 1"), "{}", ended.reason);
    assert_eq!(ended.fixes.len(), 1);
    daemon.stop().await;
    case.target.revive().await;
    let daemon = case.start(&models).await;
    let ended = case.ends(&daemon, PlanStatus::Complete).await;
    models.assert_used_up();
    assert_eq!((ended.fixes.len(), models.questions()), (2, 0));
    daemon.stop().await;
}

/// An answer that orders a repair for it, and none: both cost something, and the check was
/// red by accident.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_revival_runs_a_red_check_before_it_orders_or_asks() {
    // Without a revival: the daemon has ended while the checks ran after one.
    for (has_answer, is_revived) in [(true, true), (false, true), (true, false), (false, false)] {
        let Some(case) = Case::new().await else { return };
        let mut left = Left::new(&case);
        left.audit.findings.clear();
        left.audit.checks = vec![AuditCheck {
            command: "true".to_string(),
            kind: CheckKind::Merge,
            exit_code: 3,
            output: "no space left".to_string(),
        }];
        let left = if has_answer { left.told_to_repair() } else { left };
        left.save(&case).await;
        let store = Store::open(case.repo()).await.unwrap();
        let mut plan = store.plans().get(case.plan_id()).await.unwrap();
        let version = plan.updated_at;
        if is_revived {
            plan.stall("not now".to_string(), Role::Director).unwrap();
        } else {
            plan.transition(PlanStatus::Auditing, Role::Reactor).unwrap();
        }
        let (role, kind) = (Role::Director, TargetKind::Normal);
        store.plans().update(plan, version, role, kind).await.unwrap();
        store.close().await.unwrap();
        if is_revived {
            case.target.revive().await;
        }

        let models = Models::default();
        let green = |config: &mut Config| config.integrator.validation_commands = vec!["true".to_string()];
        let daemon = case.start_with(&models, green).await;
        let ended = case.ends(&daemon, PlanStatus::Complete).await;
        assert_eq!((ended.fixes.len(), models.questions()), (1, 0));
        assert_eq!(ended.audits.len(), 1);
        assert_eq!(ended.audits[0].earlier_checks[0].exit_code, 3);
        daemon.stop().await;
    }
}

// ---------- What changes around the question ----------

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_director_sees_what_was_changed_by_hand_between_two_audits() {
    let Some(case) = Case::new().await else { return };
    Left::new(&case).save(&case).await;
    case.commit_by_hand("echo list\ntouch left-over\n# by hand\n");
    let models = Models::default().directing([json!({ "cause": CAUSE, "answer": "give-up" })]);
    let daemon = case.start(&models).await;
    let ended = case.ends(&daemon, PlanStatus::Stalled).await;
    models.assert_used_up();
    assert!(
        ended.reason.starts_with("the Director has given up"),
        "{}",
        ended.reason
    );
    let told = models.directed.lock().unwrap()[0].clone();
    assert!(
        told.contains("## From audit 1 to audit 2") && told.contains("+# by hand"),
        "{told}"
    );
    daemon.stop().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_answer_about_a_branch_that_has_moved_is_dropped_and_its_cost_is_kept() {
    let Some(case) = Case::new().await else { return };
    Left::new(&case).save(&case).await;
    let models = Models::default().directing([repair()]);
    let (repo, branch) = (case.repo().to_path_buf(), case.branch.clone());
    *models.meanwhile.lock().unwrap() = Some(Box::new(move || {
        git(&repo, &["checkout", "-q", &branch]);
        std::fs::write(repo.join("tool.sh"), BEFORE).unwrap();
        git(&repo, &["commit", "-q", "-a", "-m", "by hand"]);
    }));
    let daemon = case.start(&models).await;
    let ended = case.ends(&daemon, PlanStatus::Complete).await;
    models.assert_used_up();
    assert_eq!((ended.audits.len(), ended.fixes.len()), (2, 1));
    let first = &ended.audits[0];
    assert_eq!((directions(first), cost_of_the_questions(first)), (0, DIRECTION_MICROS));
    daemon.stop().await;
}

/// The operator decides while the Director thinks. Neither of the two writes is lost.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_dismissal_during_the_question_holds_and_its_answer_is_dropped() {
    let Some(case) = Case::new().await else { return };
    let left = Left::new(&case);
    let audit = left.audit.clone();
    left.save(&case).await;
    let models = Models::default().directing([repair()]);
    let (dismissed, go_on) = mpsc::channel::<()>();
    *models.meanwhile.lock().unwrap() = Some(Box::new(move || go_on.recv().unwrap()));
    let daemon = case.start(&models).await;
    wait_until("the Director is asked", async || models.questions() == 1).await;
    case.dismiss(&daemon, &audit, 1).await;
    dismissed.send(()).unwrap();
    let ended = case.ends(&daemon, PlanStatus::Complete).await;
    let [audit] = &ended.audits[..] else {
        panic!("{:?}", ended.audits)
    };
    assert_eq!(audit.findings[0].dismissed.as_deref(), Some("the plan allows it"));
    assert_eq!((directions(audit), cost_of_the_questions(audit)), (0, DIRECTION_MICROS));
    assert_eq!(ended.fixes.len(), 1);
    daemon.stop().await;
}

/// An answer that does not count is not asked for again when the finding is gone.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_dismissal_during_an_answer_that_does_not_count_ends_the_question() {
    let Some(case) = Case::new().await else { return };
    let left = Left::new(&case);
    let audit = left.audit.clone();
    left.save(&case).await;
    let models = Models::default().directing([design_without_a_question()]);
    let (dismissed, go_on) = mpsc::channel::<()>();
    *models.meanwhile.lock().unwrap() = Some(Box::new(move || go_on.recv().unwrap()));
    let daemon = case.start(&models).await;
    wait_until("the Director is asked", async || models.questions() == 1).await;
    case.dismiss(&daemon, &audit, 1).await;
    dismissed.send(()).unwrap();
    let ended = case.ends(&daemon, PlanStatus::Complete).await;
    assert_eq!(
        (models.questions(), cost_of_the_questions(&ended.audits[0])),
        (1, DIRECTION_MICROS)
    );
    daemon.stop().await;
}

/// The store writes its file before its index, and the second write can fail alone.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_answer_that_was_saved_halfway_is_not_paid_for_again() {
    let Some(case) = Case::new().await else { return };
    Left::new(&case).save(&case).await;
    let models = Models::default().repairing([right()]).directing([repair()]);
    // The store compares the times of its file and its index in whole seconds.
    let next_second = || std::thread::sleep(std::time::Duration::from_millis(1100));
    *models.meanwhile.lock().unwrap() = Some(Box::new(next_second));
    let index = rusqlite::Connection::open(case.repo().join(".loopr/taskstore/taskstore.db")).unwrap();
    index
        .execute_batch(
            "CREATE TRIGGER no_answers BEFORE INSERT ON records \
             WHEN NEW.collection = 'audits' AND NEW.data_json LIKE '%\"directions\":[{%' \
             BEGIN SELECT RAISE(ABORT, 'no'); END",
        )
        .unwrap();
    let daemon = case.start(&models).await;
    let ended = case.ends(&daemon, PlanStatus::Stalled).await;
    assert!(
        ended.reason.contains("could not be saved, or only halfway"),
        "{}",
        ended.reason
    );
    assert_eq!((models.questions(), directions(&ended.audits[0])), (1, 0));
    daemon.stop().await;
    index.execute_batch("DROP TRIGGER no_answers").unwrap();
    drop(index);

    case.target.revive().await;
    let daemon = case.start(&models).await;
    let ended = case.ends(&daemon, PlanStatus::Complete).await;
    assert_eq!((models.questions(), directions(&ended.audits[0])), (1, 1));
    assert_eq!(ended.fixes[1].direction, Some(0));
    daemon.stop().await;
}

/// Three answers are asked for. A revival can ask again, because none is saved.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn without_an_answer_that_counts_the_plan_stalls_and_says_why() {
    let Some(case) = Case::new().await else { return };
    Left::new(&case).save(&case).await;
    let mut of_nobody = repair();
    of_nobody["files"] = json!(["lib/files.sh"]);
    let models = Models::default().directing([json!({ "answer": "give-up" }), design_without_a_question(), of_nobody]);
    let daemon = case.start(&models).await;
    let ended = case.ends(&daemon, PlanStatus::Stalled).await;
    models.assert_used_up();
    assert!(
        ended.reason.contains("no repair may change `lib/files.sh`") && ended.reason.contains("- [1] it leaves a file"),
        "{}",
        ended.reason
    );
    let audit = &ended.audits[0];
    assert_eq!(
        (directions(audit), cost_of_the_questions(audit)),
        (0, 3 * DIRECTION_MICROS)
    );
    assert_eq!(ended.fixes.len(), 1);

    models.directions.lock().unwrap().push_back(repair());
    models.repairs.lock().unwrap().push_back(right());
    case.revive(&daemon).await;
    case.ends(&daemon, PlanStatus::Complete).await;
    models.assert_used_up();
    daemon.stop().await;
}

fn design_without_a_question() -> Value {
    json!({ "cause": CAUSE, "answer": "design" })
}

/// No answer could order a repair, so none is paid for.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_finding_that_needs_a_file_of_nobody_stalls_before_the_question() {
    let Some(case) = Case::new().await else { return };
    let mut left = Left::new(&case);
    left.audit.findings[0].files = vec!["lib/files.sh".to_string()];
    left.save(&case).await;
    let models = Models::default();
    let daemon = case.start(&models).await;
    let ended = case.ends(&daemon, PlanStatus::Stalled).await;
    assert!(
        ended
            .reason
            .contains("no Work of this Plan had:\n- lib/files.sh (finding 1)"),
        "{}",
        ended.reason
    );
    assert_eq!((ended.fixes.len(), models.questions()), (1, 0));
    daemon.stop().await;
}
