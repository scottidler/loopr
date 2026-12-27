#![allow(clippy::unwrap_used)]

use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Arc;

use tempfile::TempDir;

use domain::{Plan, RetryStart, ReviewIssue, Severity, WorkId, WorkStatus};

use super::*;
use crate::daemon::context::tests::shutdown::ctx_for_test;

const BASE: &str = "1111111111111111111111111111111111111111";
const HEAD: &str = "2222222222222222222222222222222222222222";

fn bundle(status: BundleStatus) -> Bundle {
    let mut b = Bundle::new(WorkId::new(), "loopr/wk-wk-abcde-1".to_string(), Vec::new());
    b.status = status;
    b.base_commit = Some(BASE.to_string());
    b.head_commit = Some(HEAD.to_string());
    b
}

fn review(bundle: &Bundle, round: u32, verdict: Verdict) -> Review {
    let (summary, reasons) = match &verdict {
        Verdict::Accept { summary, .. } => (summary.clone(), Vec::new()),
        Verdict::ChangeRequested { summary, reasons } => (summary.clone(), reasons.clone()),
        Verdict::Reject { reason } => (reason.clone(), Vec::new()),
    };
    Review::new(
        bundle.id.clone(),
        round,
        verdict,
        summary,
        reasons,
        Vec::new(),
        "m".to_string(),
    )
}

fn change_requested() -> Verdict {
    Verdict::ChangeRequested {
        summary: "nearly right".to_string(),
        reasons: vec![ReviewIssue {
            severity: Severity::Error,
            file: "pyproject.toml".to_string(),
            line: None,
            message: "no evidence".to_string(),
            suggestion: None,
        }],
    }
}

fn check_run(bundle: &Bundle, executor: Role, exit_code: i32, excerpt: &str) -> CheckRun {
    CheckRun::new(
        bundle.id.clone(),
        bundle.work_id.clone(),
        "cargo test".to_string(),
        exit_code,
        String::new(),
        excerpt.to_string(),
        executor,
        1,
    )
}

fn carries(plan: &RetryPlan) -> bool {
    plan.carry
        == CarryPlan::Carry {
            base: BASE.to_string(),
            head: HEAD.to_string(),
        }
}

fn reason_of(plan: &RetryPlan) -> &'static str {
    match plan.carry {
        CarryPlan::StartClean { reason } => reason,
        _ => panic!("{plan:?}"),
    }
}

#[test]
fn change_requested_carries_with_the_review_issues() {
    let b = bundle(BundleStatus::Rejected);
    let plan = plan_from_bundle(&b, &[review(&b, 1, change_requested())], &[]);
    assert!(carries(&plan), "{plan:?}");
    let feedback = plan.feedback.unwrap();
    assert!(
        feedback.contains("nearly right") && feedback.contains("no evidence"),
        "{feedback}"
    );
}

#[test]
fn the_latest_review_round_decides() {
    let b = bundle(BundleStatus::Rejected);
    let reject = Verdict::Reject {
        reason: "wrong approach".to_string(),
    };
    let reviews = [review(&b, 2, reject), review(&b, 1, change_requested())];
    let plan = plan_from_bundle(&b, &reviews, &[]);
    assert!(!carries(&plan));
    let feedback = plan.feedback.unwrap();
    assert!(
        feedback.contains("rejected this approach (round 2): wrong approach"),
        "{feedback}"
    );
}

#[test]
fn unjudged_work_is_carried_and_said_to_be_unjudged() {
    for status in [BundleStatus::Triaged, BundleStatus::Superseded] {
        let plan = plan_from_bundle(&bundle(status), &[], &[]);
        assert!(carries(&plan), "{status:?}");
        assert!(plan.feedback.unwrap().contains("never judged"));
    }
}

#[test]
fn a_rejected_bundle_without_its_review_starts_clean() {
    let mut b = bundle(BundleStatus::Rejected);
    b.verification = "Rejected: wrong approach".to_string();
    let plan = plan_from_bundle(&b, &[], &[]);
    assert!(!carries(&plan), "{plan:?}");
    assert_eq!(plan.feedback.as_deref(), Some("Rejected: wrong approach"));
}

#[test]
fn accepted_but_not_integrated_is_carried() {
    let b = bundle(BundleStatus::Integrating);
    let accept = Verdict::Accept {
        summary: "fine".to_string(),
        evidence: Vec::new(),
    };
    let plan = plan_from_bundle(&b, &[review(&b, 1, accept)], &[]);
    assert!(carries(&plan));
    assert!(
        plan.feedback
            .unwrap()
            .contains("accepted this work, but it was not integrated")
    );
}

#[test]
fn integration_failure_reports_the_failed_validation() {
    let b = bundle(BundleStatus::IntegrationFailed);
    let runs = [
        check_run(&b, Role::Reviewer, 7, "reviewer output"),
        check_run(&b, Role::Integrator, 0, "green output"),
        check_run(&b, Role::Integrator, 101, "## Respond\nassertion failed"),
    ];
    let plan = plan_from_bundle(&b, &[review(&b, 1, change_requested())], &runs);
    assert!(!carries(&plan));
    let feedback = plan.feedback.unwrap();
    assert!(feedback.contains("`cargo test` exited 101"), "{feedback}");
    assert!(
        feedback.contains("\n    ## Respond\n    assertion failed"),
        "output must be indented: {feedback}"
    );
    for other in ["reviewer output", "green output", "nearly right"] {
        assert!(!feedback.contains(other), "{feedback}");
    }
}

#[test]
fn integration_failure_without_a_validation_run_gives_the_recorded_reason() {
    let mut b = bundle(BundleStatus::IntegrationFailed);
    // The reviewer's words; they do not explain an integration failure.
    b.verification = "Reviewer approved: fine".to_string();
    let plan = plan_from_bundle(&b, &[], &[]);
    assert_eq!(
        plan.feedback.as_deref(),
        Some("Integration failed. No reason was recorded.")
    );

    b.failure_reason = Some(FailureReason::Other("merge conflict in a.py".to_string()));
    let plan = plan_from_bundle(&b, &[], &[]);
    assert_eq!(
        plan.feedback.as_deref(),
        Some("Integration failed:\n    merge conflict in a.py")
    );
}

#[test]
fn a_bundle_without_a_commit_is_not_carried() {
    let mut b = bundle(BundleStatus::Rejected);
    b.head_commit = None;
    let plan = plan_from_bundle(&b, &[review(&b, 1, change_requested())], &[]);
    assert!(matches!(plan.carry, CarryPlan::StartClean { .. }));
    assert!(plan.feedback.unwrap().contains("nearly right"));
}

#[test]
fn newest_is_the_highest_attempt_not_the_latest_write() {
    let at = |seq: u32, updated_at: i64| {
        let mut b = bundle(BundleStatus::Rejected);
        b.branch_name = format!("loopr/wk-wk-abcde-{seq}");
        b.updated_at = updated_at;
        b
    };
    let picked = newest_bundle(vec![at(2, 900), at(10, 100), at(9, 500)]).unwrap();
    assert_eq!(picked.branch_name, "loopr/wk-wk-abcde-10");
    assert!(newest_bundle(Vec::new()).is_none());
}

fn unfinished(last: u32, changes: Option<(u32, Option<&str>)>) -> UnfinishedAttempt {
    let branch = |seq| format!("loopr/wk-wk-abcde-{seq}");
    UnfinishedAttempt {
        branch_name: branch(last),
        reason: format!("attempt {last} ended"),
        changes: changes.map(|(seq, head)| UnfinishedChanges {
            branch_name: branch(seq),
            base_commit: BASE.to_string(),
            head_commit: head.map(str::to_string),
        }),
    }
}

/// The Bundle of attempt 9, and what came around it. The numbers of attempts
/// are compared as numbers, and the last attempt never lends its own number to
/// changes that are older.
#[test]
fn unfinished_attempt_and_bundle_are_compared_by_attempt_number() {
    let mut b = bundle(BundleStatus::Rejected);
    b.branch_name = "loopr/wk-wk-abcde-9".to_string();
    b.head_commit = None;
    let reviews = [review(&b, 1, change_requested())];
    let of_bundle = || plan_from_bundle(&b, &reviews, &[]);
    let no_commit = of_bundle().carry;
    let carry = CarryPlan::Carry {
        base: BASE.to_string(),
        head: HEAD.to_string(),
    };
    let bundle_source = PriorWorkSource::Bundle(b.id.to_string());
    let last = |seq| PriorWorkSource::LastAttempt(format!("loopr/wk-wk-abcde-{seq}"));
    let earlier = |seq| PriorWorkSource::EarlierAttempt(format!("loopr/wk-wk-abcde-{seq}"));
    let undone = CarryPlan::StartClean { reason: UNDONE };
    // The record, whose changes and how, and whether its reason is told.
    let cases = [
        (unfinished(8, Some((8, Some(HEAD)))), &bundle_source, &no_commit, false),
        (unfinished(10, Some((8, Some(HEAD)))), &bundle_source, &no_commit, true),
        (unfinished(10, None), &bundle_source, &no_commit, true),
        (unfinished(10, Some((10, Some(HEAD)))), &last(10), &carry, true),
        (unfinished(11, Some((10, Some(HEAD)))), &earlier(10), &carry, true),
        (unfinished(10, Some((10, None))), &last(10), &undone, true),
    ];
    for (record, source, carry, told) in cases {
        let plan = plan_retry(Some((Some(9), of_bundle())), Some(&record), 0).unwrap();
        assert_eq!((&plan.source, &plan.carry), (source, carry), "{record:?}");
        let feedback = plan.feedback.unwrap();
        assert!(feedback.contains("nearly right"), "{feedback}");
        assert_eq!(
            feedback.ends_with(&format!("\n\n{}", record.reason)),
            told,
            "{feedback}"
        );
    }

    let plan = plan_retry(Some((Some(9), of_bundle())), None, 0).unwrap();
    assert_eq!(plan, of_bundle());
}

/// The number that counts is the one of the attempt that made the changes. The
/// last attempt can be a later one that made none.
#[test]
fn a_clean_start_discards_the_changes_up_to_its_attempt() {
    let mut b = bundle(BundleStatus::Rejected);
    b.branch_name = "loopr/wk-wk-abcde-2".to_string();
    let of_bundle = || Some((Some(2), plan_from_bundle(&b, &[review(&b, 1, change_requested())], &[])));
    let head = Some(HEAD);
    let cases = [
        (of_bundle(), None, 1, true),
        (of_bundle(), None, 2, false),
        (of_bundle(), Some(unfinished(5, None)), 3, false),
        (of_bundle(), Some(unfinished(5, Some((4, head)))), 3, true),
        (of_bundle(), Some(unfinished(5, Some((4, head)))), 4, false),
        (None, Some(unfinished(5, Some((4, head)))), 4, false),
        (None, Some(unfinished(5, Some((4, head)))), 3, true),
        (None, Some(unfinished(5, Some((4, head)))), 0, true),
    ];
    for (judged, record, carry_after, kept) in cases {
        let as_told = plan_retry(judged.clone(), record.as_ref(), 0).unwrap();
        let plan = plan_retry(judged, record.as_ref(), carry_after).unwrap();
        assert_eq!(carries(&plan), kept, "{carry_after}: {plan:?}");
        assert_eq!((plan.source, plan.feedback), (as_told.source, as_told.feedback));
        if !kept {
            assert_eq!(plan.carry, CarryPlan::StartClean { reason: DISCARDED });
        }
    }
}

/// `continue` does not lift it, and `clean` does not hide the reason.
#[test]
fn a_forced_clean_start_keeps_its_reason() {
    let b = bundle(BundleStatus::Rejected);
    let reject = Verdict::Reject {
        reason: "wrong approach".to_string(),
    };
    for carry_after in [0, 1] {
        let judged = plan_from_bundle(&b, &[review(&b, 1, reject.clone())], &[]);
        let forced = reason_of(&judged);
        let plan = plan_retry(Some((Some(1), judged)), None, carry_after).unwrap();
        assert!(!carries(&plan));
        assert_eq!(reason_of(&plan), forced);
    }
}

fn blocked(attempt_count: u32) -> Work {
    let mut work = Work::new(Plan::new("p".to_string()).id, "w".to_string());
    (work.status, work.attempt_count) = (WorkStatus::Blocked, attempt_count);
    work
}

fn guidance(start: RetryStart, text: &str) -> Guidance {
    Guidance {
        start,
        text: text.to_string(),
    }
}

/// The target is no git repo, so a started attempt ends `Blocked` again.
#[tokio::test]
async fn an_order_for_another_plan_or_for_an_attempt_that_is_over_is_refused() {
    let td = TempDir::new().unwrap();
    let ctx = ctx_for_test(td.path().to_path_buf()).await;
    let work = blocked(2);
    ctx.store.works().create(work.clone()).await.unwrap();
    for (plan_id, attempt) in [
        (work.parent_id.clone(), 1),
        (work.parent_id.clone(), 3),
        (domain::PlanId::new(), 2),
    ] {
        let order = guidance(RetryStart::Clean, "x");
        ctx.order_retry(&plan_id, &work.id, attempt, order).await;
        let after = ctx.store.works().get(&work.id).await.unwrap();
        assert_eq!((after.status, after.attempt_count), (WorkStatus::Blocked, 2));
        assert_eq!((after.guidance, after.carry_after), (None, 0));
    }
    let order = guidance(RetryStart::Clean, "x");
    ctx.order_retry(&work.parent_id, &work.id, 2, order).await;
    let after = ctx.store.works().get(&work.id).await.unwrap();
    assert_eq!((after.attempt_count, after.carry_after), (3, 2));
}

#[tokio::test]
async fn an_order_replaces_the_guidance_and_only_an_own_retry_clears_it() {
    let td = TempDir::new().unwrap();
    let ctx = ctx_for_test(td.path().to_path_buf()).await;
    let (sink, snapshot) = (&*ctx.summary_fanout, &ctx.snapshot);
    let mut work = blocked(1);
    ctx.store.works().create(work.clone()).await.unwrap();

    let long = format!(" {}\n", "é".repeat(1500));
    let order = guidance(RetryStart::Continue, &long);
    retry_and_persist_work(sink, &mut work, order, snapshot).await.unwrap();
    let saved = ctx.store.works().get(&work.id).await.unwrap();
    assert_eq!((saved.status, saved.attempt_count), (WorkStatus::Ready, 2));
    let told = saved.guidance.clone().unwrap();
    assert!(told.text.len() <= 2000 && told.text.starts_with('é'), "{}", told.text);
    assert!(
        told.text.ends_with("[cut: the whole guidance has 3000 bytes]"),
        "{}",
        told.text
    );

    // A restart repeats the attempt, and what was said for it still holds.
    let to = async |work: &mut Work, status, role| {
        let moved = crate::daemon::context::transition_and_persist_work(sink, work, status, role, true, snapshot);
        moved.await.unwrap();
    };
    to(&mut work, WorkStatus::InProgress, Role::Reactor).await;
    to(&mut work, WorkStatus::Ready, Role::Reactor).await;
    assert_eq!(work.guidance, Some(told));

    let stopped = Failure::new(FailureCause::OperatorAbort, "stop");
    let block = crate::daemon::context::block_and_persist_work;
    block(sink, &mut work, &stopped, None, Role::Reactor, snapshot)
        .await
        .unwrap();
    to(&mut work, WorkStatus::Ready, Role::Director).await;
    let saved = ctx.store.works().get(&work.id).await.unwrap();
    assert_eq!((saved.guidance, saved.attempt_count), (None, 4));
}

#[test]
fn unfinished_attempt_without_a_bundle_gets_a_plan_of_its_own() {
    let plan = plan_retry(None, Some(&unfinished(1, None)), 0).unwrap();
    assert_eq!(plan.feedback.as_deref(), Some("attempt 1 ended"));
    assert_eq!(plan.carry, CarryPlan::Nothing);
    let plan = plan_retry(None, Some(&unfinished(2, Some((1, Some(HEAD))))), 0).unwrap();
    assert_eq!(plan.feedback.as_deref(), Some("attempt 2 ended"));
    assert!(carries(&plan));
    assert_eq!(plan_retry(None, None, 5), None);
}

#[test]
fn validation_output_is_cut_from_the_front_on_a_char_boundary() {
    let long = format!("start{}end", "é".repeat(VALIDATION_TAIL_BYTES));
    let kept = tail(&long, VALIDATION_TAIL_BYTES);
    assert!(kept.len() <= VALIDATION_TAIL_BYTES && kept.ends_with("end") && !kept.contains("start"));
    assert!(head(&long, 10).len() <= 10 && head(&long, 10).starts_with("start"));
}

#[test]
fn every_carry_outcome_has_its_own_fact() {
    let reason = |outcome| match prior_work_state(outcome).unwrap() {
        PriorWorkState::NotCarried { reason } => reason,
        other => panic!("expected NotCarried, got {other:?}"),
    };
    assert_eq!(
        prior_work_state(Ok(CarryOutcome::Carried {
            paths: vec!["a.py".to_string()]
        })),
        Ok(PriorWorkState::Carried {
            paths: vec!["a.py".to_string()]
        })
    );
    let conflict = reason(Ok(CarryOutcome::Conflict {
        paths: vec!["a.py".to_string()],
    }));
    assert!(conflict.contains("conflict") && conflict.contains("a.py"), "{conflict}");
    assert_eq!(
        prior_work_state(Ok(CarryOutcome::AlreadyOnBase)),
        Ok(PriorWorkState::AlreadyOnBase)
    );
    assert!(reason(Ok(CarryOutcome::BaseRolledBack)).contains("undone"));
    assert!(reason(Err(WorktreeError::GitCommand("boom".to_string()))).contains("could not be restored"));

    let unusable = prior_work_state(Err(WorktreeError::NotClean {
        path: PathBuf::from("/wt"),
        detail: "?? debris.txt".to_string(),
    }));
    assert!(unusable.unwrap_err().contains("?? debris.txt"));
}

fn git(repo: &Path, args: &[&str]) -> String {
    let out = Command::new("git").arg("-C").arg(repo).args(args).output().unwrap();
    assert!(
        out.status.success(),
        "git {args:?}: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8_lossy(&out.stdout).trim().to_string()
}

/// A checkout hook dirties every new worktree, so a carry that has nothing to
/// apply finds a tree that is not its base. The implementer must not start: the
/// test context's LLM is unreachable, and its error would be another reason.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_worktree_that_cannot_be_cleaned_blocks_the_work() {
    let td = TempDir::new().unwrap();
    let target = td.path().to_path_buf();
    git(&target, &["init", "-q", "-b", "main"]);
    git(&target, &["config", "user.email", "t@example.com"]);
    git(&target, &["config", "user.name", "t"]);
    git(&target, &["config", "commit.gpgsign", "false"]);
    git(&target, &["commit", "--allow-empty", "-q", "-m", "initial"]);
    let hooks = td.path().join("hooks");
    std::fs::create_dir(&hooks).unwrap();
    let hook = hooks.join("post-checkout");
    std::fs::write(&hook, "#!/bin/sh\necho x > debris.txt\n").unwrap();
    std::fs::set_permissions(&hook, std::fs::Permissions::from_mode(0o755)).unwrap();
    git(&target, &["config", "core.hooksPath", hooks.to_str().unwrap()]);

    let ctx = ctx_for_test(target.clone()).await;
    let mut plan = Plan::new("unusable worktree".to_string());
    plan.branch = Some("main".to_string());
    ctx.store.plans().create(plan.clone()).await.unwrap();
    let mut work = Work::new(plan.id.clone(), "w".to_string());
    (work.status, work.attempt_count) = (WorkStatus::Ready, 2);
    ctx.store.works().create(work.clone()).await.unwrap();
    let sha = git(&target, &["rev-parse", "HEAD"]);
    let mut b = Bundle::new(work.id.clone(), format!("loopr/wk-{}-1", work.id), Vec::new());
    b.status = BundleStatus::Triaged;
    b.base_commit = Some(sha.clone());
    b.head_commit = Some(sha);
    ctx.store.bundles().create(b).await.unwrap();

    tokio::spawn(Arc::clone(&ctx).spawn_implementer_for_work(work.clone()))
        .await
        .unwrap();

    let after = ctx.store.works().get(&work.id).await.unwrap();
    assert_eq!(after.status, WorkStatus::Blocked);
    check_unstarted(&after, FailureCause::GitError);
    let reason = after.blocked_reason.unwrap();
    assert!(reason.contains("debris.txt"), "{reason}");
    let left = worktree::list(&target, &target.join(".loopr").join("worktrees")).unwrap();
    assert!(left.is_empty(), "the unusable worktree is removed");
}

/// The attempt counts, and it certainly made no edit.
fn check_unstarted(work: &Work, cause: FailureCause) {
    let [entry] = work.failed_attempts.as_slice() else {
        panic!("{:?}", work.failed_attempts);
    };
    assert_eq!((entry.attempt, &entry.cause), (2, &cause));
    assert_eq!(entry.changed_files, domain::ChangedFiles::none());
    assert_eq!(work.blocked_cause, Some(cause));
}

/// A Bundle row that does not decode makes the lookup fail. The retry must not
/// pass for a first attempt.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_retry_whose_bundles_cannot_be_read_blocks_the_work() {
    let td = TempDir::new().unwrap();
    let target = td.path().to_path_buf();
    git(&target, &["init", "-q", "-b", "main"]);
    git(&target, &["config", "user.email", "t@example.com"]);
    git(&target, &["config", "user.name", "t"]);
    git(&target, &["config", "commit.gpgsign", "false"]);
    git(&target, &["commit", "--allow-empty", "-q", "-m", "initial"]);
    let mut plan = Plan::new("unreadable bundle".to_string());
    plan.branch = Some("main".to_string());
    let mut work = Work::new(plan.id.clone(), "w".to_string());
    (work.status, work.attempt_count) = (WorkStatus::Ready, 2);
    let prior = Bundle::new(work.id.clone(), format!("loopr/wk-{}-1", work.id), Vec::new());
    // The first write registers the `work_id` index that the lookup uses.
    let first_run = ctx_for_test(target.clone()).await;
    first_run.store.bundles().create(prior.clone()).await.unwrap();
    drop(first_run);
    let mut row = serde_json::to_value(prior).unwrap();
    row["paths"] = serde_json::json!("not a list");
    let rows = target.join(".loopr").join("taskstore").join("bundles.jsonl");
    std::fs::write(rows, format!("{row}\n")).unwrap();
    let ctx = ctx_for_test(target.clone()).await;
    assert!(ctx.store.bundles().list_by_work_id(&work.id).await.is_err());
    ctx.store.plans().create(plan).await.unwrap();
    ctx.store.works().create(work.clone()).await.unwrap();

    tokio::spawn(Arc::clone(&ctx).spawn_implementer_for_work(work.clone()))
        .await
        .unwrap();

    let after = ctx.store.works().get(&work.id).await.unwrap();
    assert_eq!(after.status, WorkStatus::Blocked);
    check_unstarted(&after, FailureCause::environment("the store"));
    let reason = after.blocked_reason.unwrap();
    assert!(reason.contains("prior Bundles"), "{reason}");
    let left = worktree::list(&target, &target.join(".loopr").join("worktrees")).unwrap();
    assert!(left.is_empty(), "the unused worktree is removed");
}

/// An accepted Bundle that was superseded before its merge is carried on. While its
/// review cannot be read, nobody knows that, and the attempt does not start. After
/// a failed integration it starts clean, whatever the review says.
#[tokio::test]
async fn a_review_that_cannot_be_read_is_no_clean_start() {
    let td = TempDir::new().unwrap();
    let first_run = ctx_for_test(td.path().to_path_buf()).await;
    let mut broken_rows = String::new();
    let mut works = Vec::new();
    for status in [BundleStatus::Superseded, BundleStatus::IntegrationFailed] {
        let work = blocked(2);
        let mut accepted = bundle(status);
        accepted.work_id = work.id.clone();
        let verdict = Verdict::Accept {
            summary: "fine".to_string(),
            evidence: Vec::new(),
        };
        let accept = review(&accepted, 1, verdict);
        first_run.store.bundles().create(accepted).await.unwrap();
        first_run.store.reviews().create(accept.clone()).await.unwrap();
        let mut row = serde_json::to_value(accept).unwrap();
        row["reasons"] = serde_json::json!("not a list");
        broken_rows += &format!("{row}\n");
        works.push(work);
    }
    assert!(carries(&first_run.retry_plan(&works[0]).await.unwrap().unwrap()));
    drop(first_run);
    std::fs::write(td.path().join(".loopr/taskstore/reviews.jsonl"), broken_rows).unwrap();

    let ctx = ctx_for_test(td.path().to_path_buf()).await;
    let failure = ctx.retry_plan(&works[0]).await.unwrap_err();
    assert_eq!(failure.cause, FailureCause::environment("the store"));
    assert!(failure.reason.contains("cannot read the review"), "{}", failure.reason);
    assert!(!carries(&ctx.retry_plan(&works[1]).await.unwrap().unwrap()));
}

#[tokio::test]
async fn integration_failure_reason_is_recorded_only_on_a_failed_bundle() {
    let td = TempDir::new().unwrap();
    let ctx = ctx_for_test(td.path().to_path_buf()).await;
    let failed = bundle(BundleStatus::IntegrationFailed);
    let integrating = bundle(BundleStatus::Integrating);
    for b in [&failed, &integrating] {
        ctx.store.bundles().create(b.clone()).await.unwrap();
        let cause = FailureCause::IntegrationFailed {
            kind: Some("conflict-retryable".to_string()),
            validated: Some(false),
        };
        ctx.record_integration_failure(&b.id, "merge conflict", &cause).await;
    }
    let recorded = ctx.store.bundles().get(&failed.id).await.unwrap();
    assert_eq!(
        recorded.failure_reason,
        Some(FailureReason::Other("merge conflict".to_string()))
    );
    let cause = recorded.failure_cause.unwrap();
    assert_eq!(cause.to_string(), "integration-failed");
    let untouched = ctx.store.bundles().get(&integrating.id).await.unwrap();
    assert_eq!((untouched.failure_reason, untouched.failure_cause), (None, None));
}
