#![allow(clippy::unwrap_used)]

use super::*;
use crate::attempt::{ChangedFile, ChangedFiles, FileState};
use crate::id::PlanId;

fn edited(own_edit: bool) -> ChangedFiles {
    ChangedFiles::Known {
        files: vec![ChangedFile {
            path: "a".to_string(),
            added: Some(1),
            removed: None,
            state: FileState::Content("1".to_string()),
            own_edit,
        }],
        more: 0,
    }
}

fn failed(cause: FailureCause, changed_files: ChangedFiles) -> FailedAttempt {
    FailedAttempt {
        attempt: 0,
        bundle_id: None,
        implementer_run: None,
        cause,
        reason: String::new(),
        changed_files,
        guidance: None,
    }
}

fn idle(cause: FailureCause) -> FailedAttempt {
    failed(cause, ChangedFiles::none())
}

/// A Work after these attempts, numbered from 1.
fn after(entries: Vec<FailedAttempt>) -> Work {
    let mut work = Work::new(PlanId::new(), "w".to_string());
    work.attempt_count = entries.len() as u32;
    work.blocked_cause = entries.last().map(|e| e.cause.clone());
    work.failed_attempts = entries;
    for (entry, number) in work.failed_attempts.iter_mut().zip(1..) {
        entry.attempt = number;
    }
    work
}

fn same(first: u32, second: u32) -> Option<NoRetry> {
    Some(NoRetry::SameFailure { first, second })
}

fn tool(name: &str) -> String {
    name.to_string()
}

/// The ways to end without an edit, each with one that differs in its limit or
/// tool, or in its cause.
fn without_an_edit() -> Vec<(FailureCause, FailureCause)> {
    use FailureCause::*;
    vec![
        (AskedForHelp, NoToolUsed),
        (RoundsUsedUp { limit: 20 }, RoundsUsedUp { limit: 100 }),
        (NoToolUsed, ModelRefused),
        (
            ActionRepeated { tool: tool("read") },
            ActionRepeated { tool: tool("bash") },
        ),
        (
            RepliesCutOff {
                limit: tool("llm.max-tokens 20000"),
            },
            RepliesCutOff {
                limit: tool("llm.max-tokens 40000"),
            },
        ),
        (ToolsFailed { tool: tool("read") }, ToolsFailed { tool: tool("bash") }),
        (ModelRefused, NothingToPropose),
        (NothingToPropose, AskedForHelp),
    ]
}

#[test]
fn an_end_without_an_edit_twice_is_the_same_failure() {
    for (cause, other) in without_an_edit() {
        let twice = after(vec![idle(cause.clone()), idle(cause.clone())]);
        assert_eq!(twice.no_retry(), same(1, 2), "{cause:?}");
        let differs = after(vec![idle(cause.clone()), idle(other)]);
        assert_eq!(differs.no_retry(), None, "{cause:?}");
    }
}

/// Code that was only carried into an attempt is no edit of its own.
#[test]
fn an_edit_or_an_unknown_one_is_a_difference() {
    for (cause, _) in without_an_edit() {
        let with = |first, second| after(vec![failed(cause.clone(), first), failed(cause.clone(), second)]).no_retry();
        assert_eq!(with(edited(false), edited(false)), same(1, 2), "{cause:?}");
        for progress in [edited(true), ChangedFiles::Unknown] {
            assert_eq!(with(progress.clone(), ChangedFiles::none()), None, "{cause:?}");
            assert_eq!(with(ChangedFiles::none(), progress), None, "{cause:?}");
        }
    }
}

fn integration(kind: Option<&str>, validated: Option<bool>) -> FailedAttempt {
    let kind = kind.map(str::to_string);
    failed(FailureCause::IntegrationFailed { kind, validated }, edited(true))
}

#[test]
fn an_integration_that_failed_before_the_validation_compares_by_its_kind() {
    let dirty = || integration(Some("dirty-working-tree"), Some(false));
    assert_eq!(after(vec![dirty(), dirty()]).no_retry(), same(1, 2));

    let branch = integration(Some("branch-moved"), Some(false));
    assert_eq!(after(vec![dirty(), branch]).no_retry(), None);
}

#[test]
fn an_integration_with_a_validation_or_an_unknown_kind_is_not_known_to_be_the_same() {
    for (kind, validated) in [
        (Some("validation-failed"), Some(true)),
        (Some("git"), None),
        (None, Some(false)),
    ] {
        let twice = after(vec![integration(kind, validated), integration(kind, validated)]);
        assert_eq!(twice.no_retry(), None, "{kind:?} {validated:?}");
    }
}

#[test]
fn a_check_that_could_not_run_compares_by_its_name() {
    let check = |name: &str| failed(FailureCause::environment(name), edited(true));
    assert_eq!(after(vec![check("make"), check("make")]).no_retry(), same(1, 2));
    assert_eq!(after(vec![check("make"), check("cargo test")]).no_retry(), None);
}

#[test]
fn the_other_causes_are_left_to_the_director() {
    use FailureCause::*;
    for cause in [
        ChangesRequested,
        Rejected,
        ReviewerGaveUp,
        OutOfScope,
        CostCap,
        LlmError,
        GitError,
        Crashed,
        Interrupted,
    ] {
        let twice = after(vec![idle(cause.clone()), idle(cause.clone())]);
        assert_eq!(twice.no_retry(), None, "{cause:?}");
    }
}

#[test]
fn only_the_last_two_attempts_count_and_interrupted_ones_do_not() {
    use FailureCause::*;
    let ended = |causes: &[FailureCause]| after(causes.iter().cloned().map(idle).collect()).no_retry();
    assert_eq!(ended(&[AskedForHelp]), None);
    assert_eq!(ended(&[AskedForHelp, AskedForHelp, Rejected]), None);
    assert_eq!(ended(&[Rejected, AskedForHelp, AskedForHelp]), same(2, 3));
    assert_eq!(ended(&[AskedForHelp, Interrupted, AskedForHelp]), same(1, 3));
    assert_eq!(ended(&[AskedForHelp, Interrupted]), None);
}

#[test]
fn a_work_that_was_stopped_from_outside_gets_no_attempt() {
    let mut work = after(vec![idle(FailureCause::Rejected)]);
    work.blocked_cause = Some(FailureCause::OperatorAbort);
    assert_eq!(work.no_retry(), Some(NoRetry::OperatorAbort));

    let mut unstarted = after(Vec::new());
    assert_eq!(unstarted.no_retry(), None);
    unstarted.blocked_cause = Some(FailureCause::DependencyGaveUp);
    assert_eq!(unstarted.no_retry(), Some(NoRetry::DependencyGaveUp));
}

// ---------- Giving up a repair ----------

const MAX: u32 = 3;

/// The repair of an audit, Blocked after these attempts.
fn repair(entries: Vec<FailedAttempt>) -> Work {
    let mut work = after(entries);
    work.status = WorkStatus::Blocked;
    work.fixes_audit = Some(crate::id::AuditId::new());
    work
}

fn rejected() -> FailedAttempt {
    failed(FailureCause::ChangesRequested, edited(true))
}

fn environment() -> FailedAttempt {
    idle(FailureCause::environment("cargo test"))
}

#[test]
fn a_repair_whose_attempts_are_used_up_is_given_up() {
    assert_eq!(repair(vec![rejected(), rejected()]).given_up(MAX), None);
    let used_up = repair(vec![rejected(), rejected(), rejected()]);
    assert_eq!(used_up.given_up(MAX), Some(GivenUp::AttemptsUsedUp(3)));
    let mut of_the_plan = used_up.clone();
    of_the_plan.fixes_audit = None;
    assert_eq!(of_the_plan.given_up(MAX), None, "the operator decides about that one");
    for status in [WorkStatus::InProgress, WorkStatus::InReview, WorkStatus::Abandoned] {
        let mut moved_on = used_up.clone();
        moved_on.status = status;
        assert_eq!(moved_on.given_up(MAX), None, "{status}");
    }
}

#[test]
fn a_repair_that_failed_twice_the_same_way_is_given_up() {
    let twice = repair(vec![idle(FailureCause::NoToolUsed), idle(FailureCause::NoToolUsed)]);
    assert_eq!(twice.given_up(MAX), Some(GivenUp::SameFailure { first: 1, second: 2 }));
}

#[test]
fn a_repair_whose_implementer_asked_for_help_is_given_up() {
    let asked = repair(vec![failed(FailureCause::AskedForHelp, edited(true))]);
    assert_eq!(asked.given_up(MAX), Some(GivenUp::ImplementerAskedForHelp));
}

/// Only for the last open Work, and only while nobody works on it.
#[test]
fn a_repair_is_given_up_when_the_running_director_asks_for_help() {
    let blocked = repair(vec![rejected()]);
    let mut done = Work::new(PlanId::new(), "done".to_string());
    done.status = WorkStatus::Done;
    let of = |works: &[Work]| GivenUp::by_the_director(works, "no idea");
    let (given_up, why) = of(&[done.clone(), blocked.clone()]).unwrap();
    assert_eq!(given_up.id, blocked.id);
    assert!(
        why.to_string().ends_with("the Director asked for help: no idea"),
        "{why}"
    );

    let open = Work::new(PlanId::new(), "open".to_string());
    assert_eq!(of(&[blocked.clone(), open]).map(|(work, _)| work.id), None);
    let mut running = blocked;
    running.status = WorkStatus::InProgress;
    assert_eq!(of(&[done.clone(), running]).map(|(work, _)| work.id), None);
    assert_eq!(of(&[done, repair(vec![environment()])]).map(|(work, _)| work.id), None);
}

/// Asked before everything else: two failures of the environment are also the same failure
/// twice.
#[test]
fn a_failure_that_says_nothing_about_the_repair_gives_nothing_up() {
    let twice = repair(vec![environment(), environment()]);
    assert_eq!(twice.no_retry(), same(1, 2));
    assert_eq!(twice.given_up(MAX), None);
    let on_the_last_attempt = repair(vec![rejected(), rejected(), environment()]);
    assert_eq!(on_the_last_attempt.given_up(MAX), None);

    let integration = |kind: &str| FailureCause::IntegrationFailed {
        kind: Some(kind.to_string()),
        validated: Some(false),
    };
    for cause in [
        FailureCause::LlmError,
        FailureCause::GitError,
        FailureCause::CostCap,
        FailureCause::ModelRefused,
        FailureCause::Crashed,
        FailureCause::Interrupted,
        FailureCause::OperatorAbort,
        integration("git"),
        integration("io"),
        integration("store"),
        integration("update"),
        integration("dirty-working-tree"),
        FailureCause::IntegrationFailed {
            kind: None,
            validated: None,
        },
    ] {
        let last = repair(vec![rejected(), rejected(), idle(cause.clone())]);
        assert_eq!(last.given_up(MAX), None, "{cause:?}");
    }
    let conflict = idle(integration("conflict-structural"));
    assert!(repair(vec![rejected(), rejected(), conflict]).given_up(MAX).is_some());
}
