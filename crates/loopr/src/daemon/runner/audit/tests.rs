//! The restart table of the final audit, and what cuts an audit short. A restart
//! is `startup::reconcile` on a store that an earlier daemon left behind.

#![allow(clippy::unwrap_used)]

use std::mem::discriminant;
use std::sync::Mutex;
use std::sync::atomic::{AtomicU32, Ordering};

use domain::{TargetKind, WorkStatus};
use llm::AnthropicClient;
use tempfile::TempDir;

use super::*;
use crate::config::AuditSection;
use crate::daemon::context::tests::shutdown::{another_commit, ctx_for_test, git, one_commit_repo};
use crate::daemon::runner::{self, Job, decide};
use crate::daemon::startup::reconcile;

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
        Self::with(AuditSection::default()).await
    }

    async fn with(audit: AuditSection) -> Self {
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
        let mut plan = self.plan().await;
        let version = plan.updated_at;
        plan.override_status(PlanStatus::Active, Role::Director).unwrap();
        let (role, kind) = (Role::Director, TargetKind::Override);
        self.ctx.store.plans().update(plan, version, role, kind).await.unwrap();
        runner::resume(&self.ctx, &self.plan.id).await;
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

fn blocking(defect: &str) -> AuditFinding {
    AuditFinding {
        defect: defect.to_string(),
        blocking: true,
        dismissed: None,
        proof: None,
    }
}

fn clean() -> Seen {
    Seen {
        outcome: AuditOutcome::Reviewed,
        findings: Vec::new(),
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
    let left = Left::new().await;
    let cut_short = left.audited(1, None, Vec::new()).await;
    left.restart().await;
    left.becomes(PlanStatus::Complete).await;
    let audits = left.audits().await;
    assert_eq!(audits.len(), 1, "the same round");
    assert_eq!((&audits[0].id, audits[0].interruptions.len()), (&cut_short.id, 1));
}

/// The limit is per Plan: one of the two restarts was in the first round.
#[tokio::test]
async fn row_1_the_third_kill_stalls_and_a_revival_does_not_begin_again() {
    let left = Left::new().await;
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
        "the audit was cut short 3 times, and it begins again at most 2 times per Plan:\n\
         - it panicked: round 1\n- a kill in round 2\n\
         - it had no result, for example because the daemon ended"
    );

    left.revive().await;
    assert_eq!(left.stalls().await, reason);
    let interruptions = left.audits().await.iter().flat_map(|a| a.interruptions.clone()).count();
    assert_eq!(interruptions, 3, "a revival is no interruption");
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
    assert_eq!(fixes[0].files, ["it.txt"]);
    let criteria: Vec<_> = fixes[0].acceptance_criteria.iter().map(|c| c.text.as_str()).collect();
    assert_eq!(
        criteria,
        [
            "This defect is gone: it writes outside",
            "This defect is gone: it deletes"
        ]
    );
    let brief = fixes[0].brief.as_deref().unwrap();
    assert!(brief.ends_with("\n- it writes outside\n- it deletes\n"), "{brief}");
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
async fn row_5_the_last_round_stalls_until_its_finding_is_dismissed() {
    for moved in [false, true] {
        let left = Left::new().await;
        let findings = vec![blocking("it deletes")];
        let mut last = left.audited(2, Some(AuditOutcome::Reviewed), findings).await;
        left.restart().await;
        let reason = left.stalls().await;
        assert!(reason.ends_with("still open:\n- it deletes"), "{reason}");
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
    async fn look(&self, _plan: &Plan, _audit: &Audit) -> Seen {
        if self.asked.fetch_add(1, Ordering::SeqCst) >= self.bad {
            return clean();
        }
        if self.panics {
            panic!("the test says panic");
        }
        std::future::pending().await
    }
}

fn one_second() -> AuditSection {
    AuditSection {
        time_limit_secs: 1,
        ..AuditSection::default()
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
    let left = Left::new().await;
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
    async fn look(&self, _plan: &Plan, _audit: &Audit) -> Seen {
        let first = self.0.lock().unwrap().take();
        if let Some(first) = first {
            first.run().await;
        }
        clean()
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
    let left = Left::new().await;
    let repo = left.dir.path().to_path_buf();
    let reviewers = Meanwhile(Mutex::new(Some(async move || drop(another_commit(&repo)))));
    assert_eq!(left.look_with(&reviewers).await, Ended::Done);
    assert_eq!(left.plan().await.status, PlanStatus::Complete);
    let audits = left.audits().await;
    let tip = git(left.dir.path(), &["rev-parse", "main"]);
    let heads: Vec<_> = audits.iter().map(|a| a.head_commit.clone()).collect();
    assert_eq!(heads, [left.tip.clone(), tip]);
}

/// The operator stalls the Plan. The audit is paid for, so its result is kept,
/// and the revival completes with it.
#[tokio::test]
async fn a_stall_during_the_audit_holds_and_keeps_the_result() {
    let left = Left::new().await;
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
