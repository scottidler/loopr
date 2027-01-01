//! The restart table of the final audit, and what cuts an audit short. A restart
//! is `startup::reconcile` on a store that an earlier daemon left behind.

#![allow(clippy::unwrap_used)]

use std::mem::discriminant;
use std::sync::Mutex;
use std::sync::atomic::{AtomicU32, Ordering};

use domain::{AmendedBy, Amendment, AppliedBy, AuditFinding, Change, TargetKind, WorkStatus};
use llm::AnthropicClient;
use tempfile::TempDir;

use super::*;
use crate::daemon::context::tests::no_audit;
use crate::daemon::context::tests::shutdown::{another_commit, ctx_for_test, git, one_commit_repo};
use crate::daemon::runner::{self, Job, decide};
use crate::daemon::startup::reconcile;
use agents::auditor::AuditConfig;

type Ctx = Arc<DaemonContext<AnthropicClient>>;

/// A Plan in its audit, with one Work that is done.
struct Left {
    dir: TempDir,
    ctx: Ctx,
    plan: Plan,
    /// The tip of its branch.
    tip: String,
}

impl Left {
    async fn new() -> Self {
        Self::with(no_audit()).await
    }

    async fn with(audit: AuditConfig) -> Self {
        let dir = TempDir::new().unwrap();
        let base = one_commit_repo(dir.path());
        let tip = another_commit(dir.path());
        let mut ctx = ctx_for_test(dir.path().to_path_buf()).await;
        Arc::get_mut(&mut ctx).unwrap().audit_config = audit;
        let mut plan = Plan::new("- build it".to_string());
        plan.branch = Some("main".to_string());
        plan.base_commit = Some(base);
        plan.status = PlanStatus::Auditing;
        ctx.store.plans().create(plan.clone()).await.unwrap();
        let mut work = Work::new(plan.id.clone(), "Build it".to_string());
        work.status = WorkStatus::Done;
        work.files = vec!["it.txt".to_string()];
        ctx.store.works().create(work).await.unwrap();
        Self { dir, ctx, plan, tip }
    }

    /// Save an audit of the tip.
    async fn audited(&self, round: u32, outcome: Option<AuditOutcome>, findings: Vec<AuditFinding>) -> Audit {
        let mut audit = Audit::new(self.plan.id.clone(), round, None, self.tip.clone());
        audit.outcome = outcome;
        audit.findings = findings;
        self.ctx.store.audits().create(audit.clone()).await.unwrap();
        audit
    }

    async fn restart(&self) {
        reconcile(&self.ctx, false).await.unwrap();
    }

    /// `loopr plan override --to active`.
    async fn revive(&self) {
        self.revive_without_a_runner().await;
        runner::resume(&self.ctx, &self.plan.id).await;
    }

    /// The same write, for a test that looks with its own reviewers.
    async fn revive_without_a_runner(&self) {
        let mut plan = self.plan().await;
        let version = plan.updated_at;
        plan.override_status(PlanStatus::Active, Role::Director).unwrap();
        let (role, kind) = (Role::Director, TargetKind::Override);
        self.ctx.store.plans().update(plan, version, role, kind).await.unwrap();
    }

    async fn stalled(&self) {
        self.changed(|plan| {
            plan.stall("not now".to_string(), Role::Director).unwrap();
        })
        .await;
    }

    /// Somebody else writes the Plan.
    async fn changed(&self, change: impl FnOnce(&mut Plan)) {
        let mut plan = self.plan().await;
        let version = plan.updated_at;
        change(&mut plan);
        let (role, kind) = (Role::Director, TargetKind::Normal);
        self.ctx.store.plans().update(plan, version, role, kind).await.unwrap();
    }

    async fn plan(&self) -> Plan {
        self.ctx.store.plans().get(&self.plan.id).await.unwrap()
    }

    async fn audits(&self) -> Vec<Audit> {
        self.ctx.store.audits().list_by_plan_id(&self.plan.id).await.unwrap()
    }

    async fn fixes(&self) -> Vec<Work> {
        let mut works = self.ctx.store.works().list_by_parent_id(&self.plan.id).await.unwrap();
        works.retain(|w| w.fixes_audit.is_some());
        works
    }

    async fn becomes(&self, status: PlanStatus) -> Plan {
        for _ in 0..500 {
            let plan = self.plan().await;
            if plan.status == status {
                return plan;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        panic!("the Plan did not become {status}: {:?}", self.plan().await);
    }

    /// Why it stalled. Then its runner has ended too.
    async fn stalls(&self) -> String {
        let reason = self.becomes(PlanStatus::Stalled).await.stalled_reason.unwrap();
        while self.ctx.director_tasks.lock().await.join_next().await.is_some() {}
        reason
    }

    async fn look_with(&self, reviewers: &impl Reviewers) -> Ended {
        let looking = audit(&self.ctx, &self.plan.id, reviewers);
        tokio::time::timeout(Duration::from_secs(10), looking).await.unwrap()
    }
}

/// New words for the only item of the Plan, by its author. `applied_at` is `None` for one that
/// waits.
fn a_change(applied_at: Option<i64>) -> Amendment {
    Amendment {
        changes: vec![Change {
            item: 1,
            was: "build it".to_string(),
            now: "build more".to_string(),
        }],
        proof: "it was too little".to_string(),
        by: AmendedBy::Author,
        audit: None,
        direction: None,
        tip: None,
        after: 0,
        protected: Vec::new(),
        checks: Vec::new(),
        applied_at,
        applied_by: applied_at.map(|_| AppliedBy::Author),
    }
}

fn blocking(defect: &str) -> AuditFinding {
    AuditFinding {
        defect: defect.to_string(),
        blocking: true,
        dismissed: None,
        proof: None,
        sentence: None,
        found_by: None,
        ..AuditFinding::default()
    }
}

// ---------- The restart table ----------

#[tokio::test]
async fn row_1_nothing_is_saved_so_it_audits() {
    let left = Left::new().await;
    left.restart().await;
    left.becomes(PlanStatus::Complete).await;
    let audits = left.audits().await;
    assert_eq!(audits.len(), 1);
    assert_eq!((audits[0].round, audits[0].outcome), (1, Some(AuditOutcome::Skipped)));
    assert_eq!(audits[0].base_commit, left.plan.base_commit);
    assert_eq!(audits[0].head_commit, left.tip);
    assert!(audits[0].interruptions.is_empty());
}

#[tokio::test]
async fn row_1_an_unfinished_audit_begins_again() {
    let left = Left::with(AuditConfig::default()).await;
    let cut_short = left.audited(1, None, Vec::new()).await;
    assert_eq!(left.look_with(&Unreliable::new(0, false)).await, Ended::Done);
    assert_eq!(left.plan().await.status, PlanStatus::Complete);
    let audits = left.audits().await;
    assert_eq!(audits.len(), 1, "the same round");
    assert_eq!((&audits[0].id, audits[0].interruptions.len()), (&cut_short.id, 1));
}

/// The limit is per Plan: one of the two restarts was in the first round. It holds
/// for what loopr does by itself, so each revival allows one more try, and a restart
/// is no revival.
#[tokio::test]
async fn row_1_the_third_kill_stalls_and_a_revival_allows_one_more_try() {
    let left = Left::with(AuditConfig::default()).await;
    let mut first = left.audited(1, Some(AuditOutcome::Reviewed), Vec::new()).await;
    first.interruptions = vec!["it panicked: round 1".to_string()];
    save(&left.ctx, &mut first).await.unwrap();
    let mut second = left.audited(2, None, Vec::new()).await;
    second.interruptions = vec!["a kill in round 2".to_string()];
    save(&left.ctx, &mut second).await.unwrap();

    left.restart().await;
    let reason = left.stalls().await;
    assert_eq!(
        reason,
        format!(
            "the audit was cut short 3 times, and it begins again at most 2 times by itself. \
             `loopr plan override {} --to active` allows one more try. Why it was cut short:\n\
             - it panicked: round 1\n- a kill in round 2\n\
             - it had no result, for example because the daemon ended",
            left.plan.id
        )
    );
    let interruptions = async || left.audits().await.iter().flat_map(|a| a.interruptions.clone()).count();

    // The daemon ends during the one more try.
    left.revive_without_a_runner().await;
    let never = Unreliable::new(u32::MAX, false);
    {
        let looking = audit(&left.ctx, &left.plan.id, &never);
        tokio::select! {
            ended = looking => panic!("it ended: {ended:?}"),
            _ = async { while never.asked.load(Ordering::SeqCst) == 0 { tokio::time::sleep(Duration::from_millis(5)).await } } => {}
        }
    }
    assert_eq!(interruptions().await, 3, "a revival is no interruption");
    left.restart().await;
    assert!(left.stalls().await.starts_with("the audit was cut short 4 times"));

    // A panic uses the next one up.
    left.revive_without_a_runner().await;
    let panics = Unreliable::new(u32::MAX, true);
    let Ended::GaveUp(reason) = left.look_with(&panics).await else {
        panic!("it did not give up")
    };
    assert!(reason.ends_with("it panicked: the test says panic"), "{reason}");
    assert_eq!(panics.asked.load(Ordering::SeqCst), 1);
    assert_eq!(interruptions().await, 5);
}

#[tokio::test]
async fn a_revival_can_complete_after_the_limit() {
    let left = Left::with(AuditConfig::default()).await;
    let mut cut_short = left.audited(1, None, Vec::new()).await;
    cut_short.interruptions = vec!["a kill".to_string(); 3];
    save(&left.ctx, &mut cut_short).await.unwrap();
    left.stalled().await;
    left.revive_without_a_runner().await;
    assert_eq!(left.look_with(&Unreliable::new(0, false)).await, Ended::Done);
    assert_eq!(left.plan().await.status, PlanStatus::Complete);
}

/// A Plan at the limit would be stuck otherwise.
#[tokio::test]
async fn without_the_audit_nothing_is_cut_short() {
    let left = Left::new().await;
    let mut cut_short = left.audited(1, None, Vec::new()).await;
    cut_short.interruptions = vec!["a kill".to_string(); 3];
    save(&left.ctx, &mut cut_short).await.unwrap();
    left.restart().await;
    left.becomes(PlanStatus::Complete).await;
    let audits = left.audits().await;
    assert_eq!(
        (audits[0].outcome, audits[0].interruptions.len()),
        (Some(AuditOutcome::Skipped), 3)
    );
}

/// The operator can switch the audit off, but not what it has found.
#[tokio::test]
async fn switching_the_audit_off_skips_no_finding_and_no_repair() {
    // Proven, and the daemon ended before anybody said that it blocks.
    let left = Left::new().await;
    let mut proven = blocking("it deletes");
    proven.blocking = false;
    left.audited(1, None, vec![proven]).await;
    let reviewers = Unreliable::new(0, false);
    left.look_with(&reviewers).await;
    assert_eq!(reviewers.asked.load(Ordering::SeqCst), 1);
    let audits = left.audits().await;
    assert_eq!(
        (audits[0].outcome, audits[0].interruptions.len()),
        (Some(AuditOutcome::Reviewed), 1)
    );

    // The round that follows a repair, or a commit after a clean audit.
    for (findings, outcome) in [
        (vec![blocking("it deletes")], AuditOutcome::Reviewed),
        (Vec::new(), AuditOutcome::Skipped),
    ] {
        let left = Left::new().await;
        let first = left.audited(1, Some(AuditOutcome::Reviewed), findings).await;
        let mut repair = Work::new(left.plan.id.clone(), "Repair it".to_string());
        repair.fixes_audit = Some(first.id);
        repair.status = WorkStatus::Done;
        left.ctx.store.works().create(repair).await.unwrap();
        another_commit(left.dir.path());
        assert_eq!(left.look_with(&Unreliable::new(0, false)).await, Ended::Done);
        assert_eq!(left.audits().await[1].outcome, Some(outcome));
    }
}

/// The change is there, and the only round before it was clean.
async fn changed_since_its_audit(config: AuditConfig) -> Left {
    let left = Left::with(config).await;
    left.audited(1, Some(AuditOutcome::Reviewed), Vec::new()).await;
    left.changed(|plan| {
        plan.goal = "- build more".to_string();
        plan.amendments.push(a_change(Some(1)));
    })
    .await;
    left
}

#[tokio::test]
async fn without_the_audit_a_plan_with_new_words_does_not_complete() {
    let left = changed_since_its_audit(no_audit()).await;
    let reviewers = Unreliable::new(0, false);
    let Ended::GaveUp(why) = left.look_with(&reviewers).await else {
        panic!("it did not stall")
    };
    assert!(
        why.contains("[1] got new words") && why.contains("`audit.enabled: true`"),
        "{why}"
    );
    assert_eq!(
        (reviewers.asked.load(Ordering::SeqCst), left.audits().await.len()),
        (0, 1)
    );

    let left = changed_since_its_audit(AuditConfig::default()).await;
    assert_eq!(left.look_with(&reviewers).await, Ended::Done);
    assert_eq!(left.plan().await.status, PlanStatus::Complete);
    let audits = left.audits().await;
    assert_eq!(
        (audits[1].outcome, audits[1].amendments),
        (Some(AuditOutcome::Reviewed), 1)
    );
}

/// `audit.dismiss` holds the registry, too.
#[tokio::test]
async fn a_finding_that_is_dismissed_meanwhile_gets_no_criterion() {
    let left = Left::new().await;
    let findings = vec![blocking("it deletes"), blocking("it hangs")];
    let mut audit = left.audited(1, Some(AuditOutcome::Reviewed), findings).await;
    let dismissing = left.ctx.runners.lock().await;
    let nobody = Unreliable::new(0, false);
    let mut looking = Box::pin(left.look_with(&nobody));
    let waits = tokio::time::timeout(Duration::from_millis(300), &mut looking).await;
    assert!(waits.is_err(), "the Work was ordered during a dismissal: {waits:?}");
    audit.findings[0].dismissed = Some("not demanded".to_string());
    let version = audit.updated_at;
    left.ctx.store.audits().update(audit, version).await.unwrap();
    drop(dismissing);
    looking.await;
    left.ctx.shutdown().request();
    let [fix] = &left.fixes().await[..] else {
        panic!("one Work is ordered")
    };
    let criteria: Vec<_> = fix.acceptance_criteria.iter().map(|c| c.text.as_str()).collect();
    assert_eq!(criteria[0], "Finding 2 is repaired: it hangs");
    assert_eq!(criteria.len(), 2);
}

/// The branch has moved, so another round begins. Its reviewers read the findings of the one
/// before, and a dismissal that was taken has to be there by then.
#[tokio::test]
async fn a_dismissal_that_is_taken_is_in_the_round_that_begins() {
    let left = Left::new().await;
    let mut first = left
        .audited(1, Some(AuditOutcome::Reviewed), vec![blocking("it deletes")])
        .await;
    another_commit(left.dir.path());
    let dismissing = left.ctx.runners.lock().await;
    let reviewers = Unreliable::new(0, false);
    let mut looking = Box::pin(left.look_with(&reviewers));
    let waits = tokio::time::timeout(Duration::from_millis(300), &mut looking).await;
    assert!(waits.is_err(), "the round began during a dismissal: {waits:?}");
    assert_eq!(left.audits().await.len(), 1, "the round began during a dismissal");
    first.findings[0].dismissed = Some("not demanded".to_string());
    let version = first.updated_at;
    left.ctx.store.audits().update(first, version).await.unwrap();
    drop(dismissing);
    assert_eq!(looking.await, Ended::Done);
    assert_eq!(left.plan().await.status, PlanStatus::Complete);
    // The dismissal was the last thing that blocked, and the audit is switched off.
    let audits = left.audits().await;
    assert_eq!((audits.len(), audits[1].outcome), (2, Some(AuditOutcome::Skipped)));
}

/// The step is decided, and then it waits for a merge. Meanwhile the operator stalls the Plan,
/// and can give it new words and revive it.
#[tokio::test]
async fn a_repair_is_not_ordered_for_a_plan_that_has_changed_since() {
    type Meanwhile = fn(&mut Plan);
    let new_words: Meanwhile = |plan| {
        plan.goal = "- build more".to_string();
        plan.amendments.push(a_change(Some(1)));
    };
    let stalls: Meanwhile = |plan| {
        plan.stall("not now".to_string(), Role::Director).unwrap();
    };
    for (meanwhile, audits, status) in [
        // Another round looks at the branch with the new words.
        (new_words, 2, PlanStatus::Complete),
        (stalls, 1, PlanStatus::Stalled),
    ] {
        let left = Left::new().await;
        left.audited(1, Some(AuditOutcome::Reviewed), vec![blocking("it deletes")])
            .await;
        let merging = left.ctx.git_lock.lock().await;
        let reviewers = Unreliable::new(0, false);
        let mut looking = Box::pin(left.look_with(&reviewers));
        let waits = tokio::time::timeout(Duration::from_millis(300), &mut looking).await;
        assert!(waits.is_err(), "the Work was ordered during a merge: {waits:?}");
        left.changed(meanwhile).await;
        drop(merging);
        assert_eq!(looking.await, Ended::Done);
        assert!(left.fixes().await.is_empty(), "a repair to the old words");
        assert_eq!((left.audits().await.len(), left.plan().await.status), (audits, status));
    }
}

#[tokio::test]
async fn row_2_findings_without_a_fix_get_one_work() {
    let left = Left::new().await;
    let mut dismissed = blocking("it is slow");
    dismissed.dismissed = Some("not demanded".to_string());
    let findings = vec![blocking("it writes outside"), dismissed, blocking("it deletes")];
    let audit = left.audited(1, Some(AuditOutcome::Reviewed), findings).await;
    left.restart().await;
    left.becomes(PlanStatus::Active).await;
    let fixes = left.fixes().await;
    left.ctx.shutdown().request();
    assert_eq!(fixes.len(), 1);
    assert_eq!(fixes[0].fixes_audit, Some(audit.id));
    assert_eq!(fixes[0].files, ["it.txt", "tests/"]);
    let criteria: Vec<_> = fixes[0].acceptance_criteria.iter().map(|c| c.text.as_str()).collect();
    assert_eq!(
        criteria,
        [
            "Finding 1 is repaired: it writes outside",
            "A test in the repository covers finding 1, and passes.",
            "Finding 3 is repaired: it deletes",
            "A test in the repository covers finding 3, and passes.",
        ]
    );
    let brief = fixes[0].brief.as_deref().unwrap();
    assert!(
        brief.contains("## Finding 1\n") && brief.contains("```\nit deletes\n```"),
        "{brief}"
    );
    assert!(!brief.contains("it is slow"), "that one is dismissed: {brief}");
    assert_eq!(left.audits().await.len(), 1);
}

#[tokio::test]
async fn row_3_a_fix_that_is_there_is_built() {
    let left = Left::new().await;
    let audit = left
        .audited(1, Some(AuditOutcome::Reviewed), vec![blocking("it deletes")])
        .await;
    let mut fix = Work::new(left.plan.id.clone(), "Fix it".to_string());
    fix.fixes_audit = Some(audit.id);
    left.ctx.store.works().create(fix.clone()).await.unwrap();
    left.restart().await;
    left.becomes(PlanStatus::Active).await;
    let mut started = false;
    for _ in 0..500 {
        started = left.ctx.store.works().get(&fix.id).await.unwrap().attempt_count == 1;
        if started {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    left.ctx.shutdown().request();
    assert!(started, "nobody started the fix");
    assert_eq!(left.fixes().await.len(), 1);
}

/// The store writes its file before its index, and only the second write fails. Another
/// Work beside the one in the file would be a second repair after the next start.
#[tokio::test]
async fn a_repair_that_was_saved_halfway_is_not_ordered_again() {
    for direction in [None, Some(0)] {
        let left = Left::new().await;
        let mut audit = left
            .audited(1, Some(AuditOutcome::Reviewed), vec![blocking("it deletes")])
            .await;
        if direction.is_some() {
            let mut failed = Work::new(left.plan.id.clone(), "Repair it".to_string());
            failed.fixes_audit = Some(audit.id.clone());
            failed.status = WorkStatus::Abandoned;
            left.ctx.store.works().create(failed).await.unwrap();
            audit.directions.push(domain::Direction {
                findings: vec![1],
                red_checks: Vec::new(),
                cause: "it was the wrong file".to_string(),
                answer: domain::DirectionAnswer::Repair {
                    guidance: "take the other one".to_string(),
                    files: Vec::new(),
                },
            });
            save(&left.ctx, &mut audit).await.unwrap();
        }
        let ordered = left.fixes().await.len();
        let index = rusqlite::Connection::open(left.dir.path().join(".loopr/taskstore/taskstore.db")).unwrap();
        index
            .execute_batch(
                "CREATE TRIGGER no_works BEFORE INSERT ON records WHEN NEW.collection = 'works' \
                 BEGIN SELECT RAISE(ABORT, 'no'); END",
            )
            .unwrap();
        let nobody = Unreliable::new(0, false);
        let ended = left.look_with(&nobody).await;
        assert!(matches!(ended, Ended::Broke(_)), "{ended:?}");
        index.execute_batch("DROP TRIGGER no_works").unwrap();
        let Ended::GaveUp(reason) = left.look_with(&nobody).await else {
            panic!("it did not stop")
        };
        assert!(
            reason.starts_with("1 Works of the Plan were saved only halfway"),
            "{reason}"
        );
        assert_eq!(left.fixes().await.len(), ordered);

        // The answer is void after a dismissal, and no other one is asked for either.
        if direction.is_some() {
            let mut audit = left.audits().await.pop().unwrap();
            audit.findings.push(blocking("it hides"));
            save(&left.ctx, &mut audit).await.unwrap();
            let Ended::GaveUp(reason) = left.look_with(&nobody).await else {
                panic!("it did not stop")
            };
            assert!(reason.contains("saved only halfway"), "{reason}");
        }
    }
}

#[tokio::test]
async fn row_4_a_finished_audit_completes_without_another() {
    let left = Left::new().await;
    let mut harmless = blocking("a typo");
    harmless.blocking = false;
    let audit = left.audited(1, Some(AuditOutcome::Reviewed), vec![harmless]).await;
    left.restart().await;
    left.becomes(PlanStatus::Complete).await;
    assert_eq!(left.audits().await, [audit]);
}

#[tokio::test]
async fn row_5_without_a_repair_it_stalls_until_its_finding_is_dismissed() {
    for moved in [false, true] {
        let left = Left::with(AuditConfig {
            max_repairs: 0,
            ..no_audit()
        })
        .await;
        let findings = vec![blocking("it deletes")];
        let mut last = left.audited(2, Some(AuditOutcome::Reviewed), findings).await;
        left.restart().await;
        let reason = left.stalls().await;
        assert!(
            reason.contains("still open:\n- [1] it deletes\n`loopr audit dismiss"),
            "{reason}"
        );
        left.revive().await;
        assert_eq!(left.stalls().await, reason);
        assert!(left.fixes().await.is_empty());

        last.findings[0].dismissed = Some("not demanded".to_string());
        save(&left.ctx, &mut last).await.unwrap();
        if moved {
            another_commit(left.dir.path());
        }
        left.revive().await;
        left.becomes(PlanStatus::Complete).await;
        let rounds: Vec<_> = left.audits().await.iter().map(|a| a.round).collect();
        assert_eq!(rounds, if moved { vec![2, 3] } else { vec![2] });
    }
}

/// It has neither its branch nor the commit that it started from.
#[tokio::test]
async fn an_old_plan_is_audited_and_completes() {
    let left = Left::new().await;
    let mut old = Plan::new("- build it".to_string());
    git(left.dir.path(), &["branch", &domain::own_plan_branch(&old.id)]);
    old.status = PlanStatus::Active;
    left.ctx.store.plans().create(old.clone()).await.unwrap();
    let mut work = Work::new(old.id.clone(), "Build it".to_string());
    work.status = WorkStatus::Done;
    left.ctx.store.works().create(work).await.unwrap();
    let left = Left { plan: old, ..left };
    left.restart().await;
    left.becomes(PlanStatus::Complete).await;
    let audits = left.audits().await;
    assert_eq!((audits.len(), &audits[0].base_commit), (1, &None));
    assert_eq!(audits[0].head_commit, left.tip);
}

// ---------- What cuts an audit short ----------

/// Panics or never answers, the first `bad` times.
struct Unreliable {
    asked: AtomicU32,
    bad: u32,
    panics: bool,
}

impl Unreliable {
    fn new(bad: u32, panics: bool) -> Self {
        Self {
            asked: AtomicU32::new(0),
            bad,
            panics,
        }
    }
}

impl Reviewers for Unreliable {
    async fn look(&self, _: &Plan, _: &[Work], _: &mut Audit) -> Seen {
        if self.asked.fetch_add(1, Ordering::SeqCst) >= self.bad {
            return Seen::Reviewed;
        }
        if self.panics {
            panic!("the test says panic");
        }
        std::future::pending().await
    }
}

fn one_second() -> AuditConfig {
    AuditConfig {
        time_limit_secs: 1,
        ..AuditConfig::default()
    }
}

#[tokio::test]
async fn a_panic_and_the_time_limit_stall_the_third_time() {
    for (panics, why) in [
        (true, "it panicked: the test says panic"),
        (false, "it took longer than `audit.time-limit-secs`, which is 1"),
    ] {
        let left = Left::with(one_second()).await;
        let reviewers = Unreliable::new(u32::MAX, panics);
        let ended = left.look_with(&reviewers).await;
        assert_eq!(reviewers.asked.load(Ordering::SeqCst), 3);
        let next = decide(
            &left.ctx,
            &left.plan.id,
            false,
            discriminant(&Job::Audit),
            ended,
            &mut 0,
        )
        .await;
        assert!(next.is_none());
        let plan = left.plan().await;
        assert_eq!(plan.status, PlanStatus::Stalled);
        let reason = plan.stalled_reason.unwrap();
        assert!(reason.ends_with(&format!(":\n- {why}\n- {why}\n- {why}")), "{reason}");
    }
}

#[tokio::test]
async fn two_interruptions_are_survived() {
    for panics in [true, false] {
        let left = Left::with(one_second()).await;
        assert_eq!(left.look_with(&Unreliable::new(2, panics)).await, Ended::Done);
        assert_eq!(left.plan().await.status, PlanStatus::Complete);
        let audits = left.audits().await;
        assert_eq!((audits.len(), audits[0].interruptions.len()), (1, 2));
    }
}

/// The next start of the daemon finds an audit without a result.
#[tokio::test]
async fn a_shutdown_ends_the_audit_at_once() {
    let left = Left::with(AuditConfig::default()).await;
    let reviewers = Unreliable::new(1, false);
    let looking = left.look_with(&reviewers);
    let shutting_down = async {
        while reviewers.asked.load(Ordering::SeqCst) == 0 {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        left.ctx.shutdown().request();
    };
    let (ended, ()) = tokio::join!(looking, shutting_down);
    assert_eq!(ended, Ended::Done);
    assert_eq!(left.plan().await.status, PlanStatus::Auditing);
    assert_eq!(left.audits().await[0].outcome, None);
}

// ---------- What changes while the reviewers look ----------

/// Does something on its first look, and finds nothing.
struct Meanwhile<F>(Mutex<Option<F>>);

impl<F: AsyncFnOnceSend> Reviewers for Meanwhile<F> {
    async fn look(&self, _: &Plan, _: &[Work], _: &mut Audit) -> Seen {
        let first = self.0.lock().unwrap().take();
        if let Some(first) = first {
            first.run().await;
        }
        Seen::Reviewed
    }
}

/// `AsyncFnOnce` cannot say that its future is `Send`.
trait AsyncFnOnceSend: Send {
    fn run(self) -> impl Future<Output = ()> + Send;
}

impl<F: FnOnce() -> R + Send, R: Future<Output = ()> + Send> AsyncFnOnceSend for F {
    async fn run(self) {
        self().await
    }
}

#[tokio::test]
async fn a_branch_that_moves_during_the_audit_is_audited_again() {
    let left = Left::with(AuditConfig::default()).await;
    let repo = left.dir.path().to_path_buf();
    let reviewers = Meanwhile(Mutex::new(Some(async move || drop(another_commit(&repo)))));
    assert_eq!(left.look_with(&reviewers).await, Ended::Done);
    assert_eq!(left.plan().await.status, PlanStatus::Complete);
    let audits = left.audits().await;
    let tip = git(left.dir.path(), &["rev-parse", "main"]);
    let heads: Vec<_> = audits.iter().map(|a| a.head_commit.clone()).collect();
    assert_eq!(heads, [left.tip.clone(), tip]);
}

/// Another Plan merges into the same branch after the last look at its tip.
#[tokio::test]
async fn a_merge_right_before_the_end_is_audited() {
    let left = Left::with(AuditConfig::default()).await;
    left.audited(1, Some(AuditOutcome::Reviewed), Vec::new()).await;
    let merging = left.ctx.git_lock.lock().await;
    let nobody = Unreliable::new(0, false);
    let mut looking = Box::pin(left.look_with(&nobody));
    let waits = tokio::time::timeout(Duration::from_millis(300), &mut looking).await;
    assert!(waits.is_err(), "the Plan ended during a merge: {waits:?}");
    let tip = another_commit(left.dir.path());
    drop(merging);
    assert_eq!(looking.await, Ended::Done);
    assert_eq!(left.plan().await.status, PlanStatus::Complete);
    let audits = left.audits().await;
    let heads: Vec<_> = audits.iter().map(|a| a.head_commit.clone()).collect();
    assert_eq!(heads, [left.tip.clone(), tip]);
}

/// The operator stalls the Plan. The audit is paid for, so its result is kept,
/// and the revival completes with it.
#[tokio::test]
async fn a_stall_during_the_audit_holds_and_keeps_the_result() {
    let left = Left::with(AuditConfig::default()).await;
    let (ctx, id) = (Arc::clone(&left.ctx), left.plan.id.clone());
    let reviewers = Meanwhile(Mutex::new(Some(async move || {
        let mut plan = ctx.store.plans().get(&id).await.unwrap();
        let version = plan.updated_at;
        plan.stall("not now".to_string(), Role::Director).unwrap();
        let (role, kind) = (Role::Director, TargetKind::Normal);
        ctx.store.plans().update(plan, version, role, kind).await.unwrap();
    })));
    assert_eq!(left.look_with(&reviewers).await, Ended::Done);
    assert_eq!(left.plan().await.stalled_reason.as_deref(), Some("not now"));

    left.revive().await;
    left.becomes(PlanStatus::Complete).await;
    let audits = left.audits().await;
    assert_eq!((audits.len(), audits[0].outcome), (1, Some(AuditOutcome::Reviewed)));
}

/// A change that only waits is a write as well.
#[tokio::test]
async fn a_change_that_was_saved_halfway_is_not_called_gone() {
    let left = Left::new().await;
    let audit = left
        .audited(1, Some(AuditOutcome::Reviewed), vec![blocking("it deletes")])
        .await;
    let (plan, audits) = (left.plan().await, [audit]);
    let decided = Decided {
        ctx: &left.ctx,
        plan: &plan,
        works: &[],
        audits: &audits,
        audit: &audits[0],
        tip: &left.tip,
    };
    let index = rusqlite::Connection::open(left.dir.path().join(".loopr/taskstore/taskstore.db")).unwrap();
    index
        .execute_batch(
            "CREATE TRIGGER no_plans BEFORE INSERT ON records WHEN NEW.collection = 'plans' \
             BEGIN SELECT RAISE(ABORT, 'no'); END",
        )
        .unwrap();
    let Ok(Some(Ended::GaveUp(why))) = decided.wait(a_change(None)).await else {
        panic!("it did not stall")
    };
    for words in [
        "could not be saved, or only halfway",
        "a restart of the daemon brings it",
        "loopr daemon stop\n",
        &format!("loopr plan override {} --to active", plan.id),
    ] {
        assert!(why.contains(words), "{words}: {why}");
    }
}
