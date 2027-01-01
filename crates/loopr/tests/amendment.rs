//! A change to the text of a Plan whose plan is the cause, in a real daemon: who is asked,
//! when it is applied, and the round after it. The models are scripted. The proofs, the
//! merges and the sandbox are real.

#![allow(clippy::unwrap_used)]

mod common;

use std::process::Stdio;
use std::time::Duration;

use domain::{
    AmendedBy, Amendment, AmendmentCheck, AppliedBy, Audit, AuditDue, AuditFinding, AuditLook, AuditOutcome, Change,
    Direction, DirectionAnswer, Opinion, Plan, PlanStatus, Proof, ProofRun, ProofRuns, ReviewerJob, ReviewerOutcome,
    Role, SentenceKind, TargetKind, Work, WorkStatus,
};
use ipc::{DaemonEvent, MethodName, PlanAmendResult, ShownPlan};
use loopr::config::Config;
use serde_json::{Value, json};
use store::Store;

use tokio::io::{AsyncBufReadExt, BufReader};

use common::audited::Daemon;
use common::command::{Sentinel, command};
use common::repaired::*;

const REPO: &str = "acme/tool";

/// `[1]` to `[3]` are as in `PLAN`, but for a docs whose Design says something too.
const DOC: &str = "\
# Planning Doc: A tool

## Goals

- tool.sh prints a list
- tool.sh prints one column

## Non-Goals

- tool.sh never leaves a file behind

## Design

| call | prints |
|---|---|
| tool.sh | a list and a table |

## Implementation Plan

### Phase 1: The list
- Write the list
- **Success criteria:** `bash tool.sh` prints list

### Phase 2: The words
- Write the words
- **Success criteria:** `bash tool.sh` ends

### Phase 3: The table
- Print a table behind the list
- **Success criteria:** `bash tool.sh` exits 0

### Phase 4: The rest
- Write the rest
- **Success criteria:** `bash tool.sh` is quick
";

const GOAL: usize = 1;
const DESIGN: usize = 4;
/// The task of Phase 3.
const TASK: usize = 9;

const NEW_TASK: &str = "Print no table, because one column has no room for it";
const NEW_DESIGN: &str = "| call | prints |\n|---|---|\n| tool.sh | a list |";

/// The Plan from `DOC`, with one finished Work per phase.
async fn case() -> Option<Case> {
    let items = decomposer::plan_items(DOC);
    assert_eq!(items[TASK - 1].text, "Print a table behind the list", "{items:#?}");
    let mut plan = Plan::new(DOC.to_string());
    plan.doc = Some(decomposer::read_doc(DOC, REPO).unwrap().source(REPO));
    plan.background = Some(Vec::new());
    let mut works: Vec<Work> = Vec::new();
    for phase in &plan.doc.as_ref().unwrap().phases {
        let mut work = Work::new(plan.id.clone(), phase.heading.clone());
        work.files = vec!["tool.sh".to_string()];
        work.dependencies = works.last().map(|before| before.id.clone()).into_iter().collect();
        works.push(work);
    }
    Case::of(plan, works).await
}

fn runs(exit_code: i32) -> ProofRuns {
    let run = ProofRun {
        exit_code,
        output: String::new(),
    };
    ProofRuns {
        not_run: None,
        runs: vec![run; 2],
    }
}

/// A finding about `item` that blocks. Its script finds `words` missing in the output.
fn misses(item: usize, words: &str) -> AuditFinding {
    AuditFinding {
        defect: format!("there is no {words}"),
        blocking: true,
        sentence: Some(item),
        proof: Some(Proof {
            start_command: "bash tool.sh".to_string(),
            script: format!("bash \"$1/tool.sh\" | grep -q '{words}' || exit 10"),
            old: runs(0),
            new: runs(10),
        }),
        ..AuditFinding::default()
    }
}

fn blocked(case: &Case, findings: Vec<AuditFinding>) -> Audit {
    let commit = |branch: &str| git(case.repo(), &["rev-parse", branch]);
    let mut audit = Audit::new(case.plan_id().clone(), 1, Some(commit("main")), commit(&case.branch));
    audit.outcome = Some(AuditOutcome::Reviewed);
    audit.findings = findings;
    audit
}

/// The repair of `audit`, which was given up. So the Director is asked next.
fn given_up(audit: &Audit) -> Work {
    let mut work = Work::new(audit.plan_id.clone(), "Repair it".to_string());
    work.fixes_audit = Some(audit.id.clone());
    work.files = vec!["tests/".to_string(), "tool.sh".to_string()];
    work.status = WorkStatus::Abandoned;
    work
}

async fn save(case: &Case, audits: &[&Audit], works: &[Work]) {
    let store = Store::open(case.repo()).await.unwrap();
    for audit in audits {
        store.audits().create((*audit).clone()).await.unwrap();
    }
    for work in works {
        store.works().create(work.clone()).await.unwrap();
    }
    store.close().await.unwrap();
}

/// The Plan as an earlier daemon has left it.
async fn leave(case: &Case, change: impl FnOnce(&mut Plan)) {
    let store = Store::open(case.repo()).await.unwrap();
    let mut plan = store.plans().get(case.plan_id()).await.unwrap();
    let version = plan.updated_at;
    change(&mut plan);
    let (role, kind) = (Role::Director, TargetKind::Normal);
    store.plans().update(plan, version, role, kind).await.unwrap();
    store.close().await.unwrap();
}

/// A first round with this finding, whose repair was given up.
async fn after_a_failed_repair(findings: Vec<AuditFinding>) -> Option<(Case, Audit)> {
    let case = case().await?;
    let audit = blocked(&case, findings);
    save(&case, &[&audit], &[given_up(&audit)]).await;
    Some((case, audit))
}

fn design(item: usize, text: &str) -> Value {
    json!({ "cause": "one column has no room for a table", "answer": "design", "question": "May there be none?",
            "changes": [{ "item": item, "text": text }], "proof": "finding 1" })
}

fn keeps() -> Value {
    json!({ "answer": "keeps", "items": [] })
}

fn objects() -> Value {
    json!({ "answer": "changes", "items": [{ "item": GOAL, "why": "it lists less" }] })
}

/// An applied change that says nothing about who asked for it.
fn applied(item: usize, now: &str, by: AppliedBy) -> Amendment {
    let was = decomposer::plan_items(DOC)[item - 1].text.clone();
    Amendment {
        changes: vec![Change {
            item,
            was,
            now: now.to_string(),
        }],
        proof: "finding 1".to_string(),
        by: AmendedBy::Author,
        audit: None,
        direction: None,
        tip: None,
        after: 0,
        protected: Vec::new(),
        checks: Vec::new(),
        applied_at: Some(1),
        applied_by: Some(by),
    }
}

fn change_the_text(plan: &mut Plan, item: usize, now: &str, by: AppliedBy) {
    let amendment = applied(item, now, by);
    plan.goal = plan.goal.replace(&amendment.changes[0].was, now);
    plan.amendments.push(amendment);
}

fn limit(max: u32) -> impl FnOnce(&mut Config) {
    move |config| config.audit.max_amendments = Some(max)
}

/// The events of this name so far.
fn named(events: &mut tokio::sync::broadcast::Receiver<DaemonEvent>, name: &str) -> Vec<Value> {
    let mut all = Vec::new();
    while let Ok(event) = events.try_recv() {
        all.extend((event.event == name).then_some(event.data));
    }
    all
}

async fn plan_of(case: &Case, daemon: &Daemon<Models>) -> Plan {
    daemon.plan(case.plan_id()).await
}

async fn works_of(case: &Case, daemon: &Daemon<Models>) -> Vec<(String, WorkStatus)> {
    let works = daemon
        .ctx
        .store
        .works()
        .list_by_parent_id(case.plan_id())
        .await
        .unwrap();
    let phases = works.into_iter().filter(|w| w.fixes_audit.is_none());
    let mut phases: Vec<_> = phases.map(|w| (w.id.to_string(), w.status)).collect();
    phases.sort_by(|a, b| a.0.cmp(&b.0));
    phases
}

/// Stalled again after a revival, with the same words.
async fn stalls_again(case: &Case, daemon: &Daemon<Models>, reason: &str) {
    case.revive(daemon).await;
    let again = case.ends(daemon, PlanStatus::Stalled).await;
    assert_eq!(again.reason, reason);
}

// ---------- The whole way ----------

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_task_that_is_the_cause_gets_new_words_and_the_plan_completes() {
    let Some((case, first)) = after_a_failed_repair(vec![misses(TASK, "table")]).await else {
        return;
    };
    let models = Models::default()
        .directing([design(TASK, NEW_TASK)])
        .checking([keeps()]);
    let daemon = case.start_with(&models, limit(1)).await;
    let mut events = daemon.ctx.events.subscribe();
    let before = works_of(&case, &daemon).await;
    let ended = case.ends(&daemon, PlanStatus::Complete).await;
    models.assert_used_up();

    let plan = plan_of(&case, &daemon).await;
    assert_eq!(plan.goal, DOC.replace("Print a table behind the list", NEW_TASK));
    let [amendment] = &plan.amendments[..] else {
        panic!("{:?}", plan.amendments)
    };
    assert_eq!(
        (amendment.items(), amendment.applied_by),
        (vec![TASK], Some(AppliedBy::Loopr))
    );
    assert!(amendment.is_from(&first.id, 0) && amendment.applied_at.is_some());
    assert_eq!(amendment.checks.len(), 1);
    assert_eq!(amendment.checks[0].check, AmendmentCheck::Keeps);
    let told = models.checked.lock().unwrap()[0].clone();
    assert!(
        told.contains("Print a table behind the list") && told.contains(NEW_TASK),
        "{told}"
    );

    // No phase is built again.
    assert_eq!(works_of(&case, &daemon).await, before);
    assert!(before.len() == 4 && before.iter().all(|(_, status)| *status == WorkStatus::Done));
    assert_eq!(ended.fixes.len(), 1);

    let [_, second] = &ended.audits[..] else {
        panic!("{:?}", ended.audits)
    };
    assert_eq!((second.amendments, second.due), (1, Some(AuditDue::All)));
    assert_eq!(second.follows.as_ref(), Some(&first.head_commit));
    assert_eq!(second.head_commit, first.head_commit);
    assert!(second.findings.is_empty(), "the change has closed the finding");
    let jobs: Vec<_> = second.reviewers.iter().map(|r| r.job).collect();
    assert_eq!(jobs, [ReviewerJob::Branch, ReviewerJob::Sentences]);
    assert!(second.sentences.iter().all(|s| s.was_audited_alone()));
    let amended = second.sentences.iter().find(|s| s.number == TASK).unwrap();
    assert_eq!((amended.kind, amended.text.as_str()), (SentenceKind::Amended, NEW_TASK));
    assert!(second.degraded.is_empty(), "{:?}", second.degraded);

    // What a person sees.
    let applied = named(&mut events, "plan.amendment.applied");
    assert_eq!(
        (applied.len(), &applied[0]["items"], &applied[0]["by"]),
        (1, &json!([TASK]), &json!("director"))
    );
    let shown: ShownPlan = case.show(&daemon).await;
    assert!(
        shown.amendments[0].state.starts_with("applied by loopr"),
        "{:?}",
        shown.amendments
    );
    assert!(
        shown.audits[1].blocking[0].why.contains("other words for its item"),
        "{:?}",
        shown.audits[1]
    );
    let summary = case
        .summary("plans", case.plan_id().as_ref(), "**Status:** Complete")
        .await;
    assert!(
        summary.contains(&format!("  -Print a table behind the list\n  +{NEW_TASK}\n")),
        "{summary}"
    );
    daemon.stop().await;
    let entries = telemetry::read_trace(&common::test_trace_path(case.repo())).unwrap();
    let trace = loopr::logs::render(&entries, false, chrono::Offset::fix(&chrono::Utc));
    let at = |words: &str| trace.find(words).unwrap_or_else(|| panic!("{words}: {trace}"));
    assert!(at("stage amend-plan started") < at("stage amend-plan ok"), "{trace}");
    assert!(
        at("stage direct-repair ok") < at("change 1 by the Director: applied by loopr"),
        "{trace}"
    );
}

// ---------- What waits for the author ----------

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn with_a_limit_of_0_and_for_a_goal_the_plan_stalls_and_nobody_is_asked() {
    for (max, item, text, why) in [
        (0, TASK, NEW_TASK, "`audit.max-amendments` allows loopr no other change"),
        (1, GOAL, "tool.sh prints nothing", "only you can change [1]"),
    ] {
        let Some((case, _)) = after_a_failed_repair(vec![misses(TASK, "table")]).await else {
            return;
        };
        let models = Models::default().directing([design(item, text)]);
        let daemon = case.start_with(&models, limit(max)).await;
        let mut events = daemon.ctx.events.subscribe();
        let ended = case.ends(&daemon, PlanStatus::Stalled).await;
        models.assert_used_up();
        assert!(models.checked.lock().unwrap().is_empty());
        for words in [why, "May there be none?", text, "finding 1", "--accept 1`"] {
            assert!(ended.reason.contains(words), "{words}: {}", ended.reason);
        }
        let plan = plan_of(&case, &daemon).await;
        assert_eq!(plan.goal, DOC);
        assert!(plan.amendments.len() == 1 && plan.amendments[0].applied_at.is_none());
        assert_eq!(ended.audits.len(), 1);
        let waiting = named(&mut events, "plan.amendment.waiting");
        assert_eq!((waiting.len(), &waiting[0]["items"]), (1, &json!([item])));
        let shown = case.show(&daemon).await;
        let first = &shown.amendments[0];
        assert!(
            first.number == 1 && first.state.starts_with("waits for you"),
            "{first:?}"
        );
        let summary = case.summary("plans", case.plan_id().as_ref(), "### Change 1, by").await;
        assert!(summary.contains("**State:** waits for you"), "{summary}");

        stalls_again(&case, &daemon, &ended.reason).await;
        assert_eq!(
            (models.questions(), plan_of(&case, &daemon).await.amendments.len()),
            (1, 1)
        );
        // A repair by hand makes it void, and `show` says so at once.
        case.commit_by_hand(BEFORE);
        let shown = case.show(&daemon).await;
        assert_eq!(shown.amendments[0].state, "void: the branch has changed");
        daemon.stop().await;
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_objection_stays_and_a_missing_answer_is_asked_for_after_a_revival() {
    let Some((case, _)) = after_a_failed_repair(vec![misses(TASK, "table")]).await else {
        return;
    };
    let models = Models::default()
        .directing([design(TASK, NEW_TASK)])
        .checking([objects()]);
    let daemon = case.start_with(&models, limit(1)).await;
    let ended = case.ends(&daemon, PlanStatus::Stalled).await;
    assert!(
        ended.reason.contains("the plan does not keep [1]: [1] it lists less"),
        "{}",
        ended.reason
    );
    stalls_again(&case, &daemon, &ended.reason).await;
    models.assert_used_up();
    assert_eq!(plan_of(&case, &daemon).await.goal, DOC);
    daemon.stop().await;

    let Some((case, _)) = after_a_failed_repair(vec![misses(TASK, "table")]).await else {
        return;
    };
    let unreadable = json!({ "answer": "perhaps", "items": [] });
    let models = Models::default()
        .directing([design(TASK, NEW_TASK)])
        .checking([unreadable.clone(), unreadable]);
    let daemon = case.start_with(&models, limit(1)).await;
    let ended = case.ends(&daemon, PlanStatus::Stalled).await;
    models.assert_used_up();
    assert!(
        ended.reason.contains("claude-sonnet-5-6: no answer that counts"),
        "{}",
        ended.reason
    );
    assert!(
        ended.reason.contains("A revival of the Plan asks again"),
        "{}",
        ended.reason
    );
    models.checks.lock().unwrap().push_back(keeps());
    case.revive(&daemon).await;
    case.ends(&daemon, PlanStatus::Complete).await;
    models.assert_used_up();
    let plan = plan_of(&case, &daemon).await;
    assert_eq!(
        (models.questions(), plan.amendments.len()),
        (1, 1),
        "the same answer, and the same entry"
    );
    assert!(plan.goal.contains(NEW_TASK));
    daemon.stop().await;
}

/// Everything of `from`, as a daemon leaves it that is killed now.
fn killed_now(case: Case) -> Case {
    let dir = tempfile::TempDir::new().unwrap();
    let copied = std::process::Command::new("cp")
        .arg("-a")
        .arg(format!("{}/.", case.repo().display()))
        .arg(dir.path())
        .status();
    assert!(copied.unwrap().success());
    for file in ["taskstore.db", "taskstore.db-wal", "taskstore.db-shm"] {
        let _ = std::fs::remove_file(dir.path().join(".loopr/taskstore").join(file));
    }
    Case {
        target: common::audited::Target {
            dir,
            plan_id: case.plan_id().clone(),
        },
        branch: case.branch.clone(),
    }
}

/// A merge holds the lock for longer than the check takes, and the daemon is killed before the
/// objection could be written into the Plan.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_objection_survives_a_restart_and_nobody_is_asked_again() {
    let Some((case, _)) = after_a_failed_repair(vec![misses(TASK, "table")]).await else {
        return;
    };
    let models = Models::default()
        .directing([design(TASK, NEW_TASK)])
        .checking([objects()]);
    *models.check_tokens.lock().unwrap() = 1_000;
    let (merging, go_on) = std::sync::mpsc::channel::<()>();
    *models.during_the_check.lock().unwrap() = Some(Box::new(move || go_on.recv().unwrap()));
    let daemon = case.start_with(&models, limit(1)).await;
    common::audited::wait_until("the change is checked", async || {
        !models.checked.lock().unwrap().is_empty()
    })
    .await;
    let merge = std::sync::Arc::clone(&daemon.ctx.git_lock).lock_owned().await;
    merging.send(()).unwrap();
    let plan_id = case.plan_id().clone();
    common::audited::wait_until("the answer is paid and saved", async || {
        let audits = daemon.ctx.store.audits().list_by_plan_id(&plan_id).await.unwrap();
        let mut asked = audits[0].reviewers.iter().filter(|r| r.job == ReviewerJob::Amendment);
        asked.any(|r| r.outcome == Some(ReviewerOutcome::Finished))
    })
    .await;
    assert!(plan_of(&case, &daemon).await.amendments.is_empty(), "the merge goes on");
    let restarted = killed_now(case);
    drop(merge);
    daemon.stop().await;

    // A second question would find no answer in the script.
    let daemon = restarted.start_with(&models, limit(1)).await;
    let ended = restarted.ends(&daemon, PlanStatus::Stalled).await;
    assert!(
        ended.reason.contains("the plan does not keep [1]: [1] it lists less"),
        "{}",
        ended.reason
    );
    assert_eq!(models.checked.lock().unwrap().len(), 1);
    let plan = plan_of(&restarted, &daemon).await;
    assert!(plan.goal == DOC && plan.amendments[0].has_an_objection());
    daemon.stop().await;
}

/// The answer costs more than anybody could know before it. It is a yes, and the money for the
/// next round is not there any more.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_keeps_that_leaves_too_little_for_the_next_round_applies_nothing() {
    let Some(case) = case().await else { return };
    let mut audit = blocked(&case, vec![misses(TASK, "table")]);
    // $3 of $10 have to stay. The Director takes $0.08 of what is above that, and the check $0.20.
    audit.reviewer("claude-opus-5-6", ReviewerJob::Sentences).spent_micros = 6_750_000;
    save(&case, &[&audit], &[given_up(&audit)]).await;
    let models = Models::default()
        .directing([design(TASK, NEW_TASK)])
        .checking([keeps()]);
    *models.check_tokens.lock().unwrap() = 20_000;
    let daemon = case.start_with(&models, limit(1)).await;
    let ended = case.ends(&daemon, PlanStatus::Stalled).await;
    models.assert_used_up();
    for words in [
        "less than `audit.next-round-cost-usd` is left",
        "- claude-sonnet-5-6: the plan keeps its promises",
        "--accept 1`",
    ] {
        assert!(ended.reason.contains(words), "{words}: {}", ended.reason);
    }
    let plan = plan_of(&case, &daemon).await;
    assert_eq!(plan.goal, DOC);
    assert!(plan.amendments[0].applied_at.is_none());
    assert_eq!(plan.amendments[0].checks[0].check, AmendmentCheck::Keeps);
    // The same limit, the same end, and nobody is asked again.
    stalls_again(&case, &daemon, &ended.reason).await;
    daemon.stop().await;

    case.target.revive().await;
    let more = |config: &mut Config| {
        config.audit.max_cost_usd = 20.0;
        config.audit.max_amendments = Some(1);
    };
    let daemon = case.start_with(&models, more).await;
    case.ends(&daemon, PlanStatus::Complete).await;
    assert_eq!(models.checked.lock().unwrap().len(), 1);
    assert!(plan_of(&case, &daemon).await.goal.contains(NEW_TASK));
    daemon.stop().await;
}

/// `apply` is asked inside the three tries of the Director.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_change_that_the_plan_cannot_take_goes_back_to_the_director() {
    let Some((case, _)) = after_a_failed_repair(vec![misses(TASK, "table")]).await else {
        return;
    };
    let two_items = design(TASK, "Print a list\n- and no table");
    let models = Models::default()
        .directing([two_items.clone(), design(TASK, NEW_TASK)])
        .checking([keeps()]);
    let daemon = case.start_with(&models, limit(1)).await;
    case.ends(&daemon, PlanStatus::Complete).await;
    models.assert_used_up();
    let told = models.directed.lock().unwrap()[1].clone();
    let fault = "- the plan cannot take `changes`: The plan would have";
    assert!(told.contains(fault), "{told}");
    daemon.stop().await;

    let Some((case, _)) = after_a_failed_repair(vec![misses(TASK, "table")]).await else {
        return;
    };
    // A fault of its own each time.
    let models = Models::default().directing([
        two_items,
        design(TASK, "**Goal:** print no table"),
        design(TASK, "Print no table\n==="),
    ]);
    let daemon = case.start_with(&models, limit(1)).await;
    let ended = case.ends(&daemon, PlanStatus::Stalled).await;
    models.assert_used_up();
    let told = models.directed.lock().unwrap()[2].clone();
    assert!(told.contains("[9] would be something else"), "{told}");
    let last = "the plan cannot take `changes`: The new text of [9] underlines a line";
    assert!(ended.reason.contains(last), "{}", ended.reason);
    for earlier in ["The plan would have", "[9] would be something else"] {
        assert!(!ended.reason.contains(earlier), "{earlier}: {}", ended.reason);
    }
    assert!(plan_of(&case, &daemon).await.amendments.is_empty());
    daemon.stop().await;
}

/// Stall, `plan amend --accept 1`, `plan override --to active`, another round.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_author_accepts_the_change_that_waits_and_the_plan_completes() {
    let Some((case, first)) = after_a_failed_repair(vec![misses(TASK, "table")]).await else {
        return;
    };
    let models = Models::default().directing([design(TASK, NEW_TASK)]);
    let daemon = case.start_with(&models, limit(0)).await;
    let before = works_of(&case, &daemon).await;
    case.ends(&daemon, PlanStatus::Stalled).await;
    let mut events = daemon.ctx.events.subscribe();

    let params = json!({ "plan": case.plan_id().to_string(), "accept": 1, "doc": null, "reason": null });
    let answer = case.ask(&daemon, MethodName::PlanAmend, params).await.unwrap();
    let said: PlanAmendResult = serde_json::from_value(answer).unwrap();
    assert_eq!((said.items, said.changed), (vec![TASK], true));
    let plan = plan_of(&case, &daemon).await;
    assert_eq!(plan.status, PlanStatus::Stalled, "it starts nothing");
    assert_eq!(plan.goal, DOC.replace("Print a table behind the list", NEW_TASK));
    let applied = named(&mut events, "plan.amendment.applied");
    assert_eq!((applied.len(), &applied[0]["applied_by"]), (1, &json!("author")));

    case.revive(&daemon).await;
    let ended = case.ends(&daemon, PlanStatus::Complete).await;
    models.assert_used_up();
    assert!(
        models.checked.lock().unwrap().is_empty(),
        "nobody is asked about his change"
    );
    let [_, second] = &ended.audits[..] else {
        panic!("{:?}", ended.audits)
    };
    assert_eq!((second.amendments, second.due()), (1, AuditDue::All));
    assert_eq!(second.head_commit, first.head_commit);
    // No Work for a phase.
    assert_eq!(works_of(&case, &daemon).await, before);
    assert_eq!(ended.fixes.len(), 1);
    let summary = case
        .summary("plans", case.plan_id().as_ref(), "**Status:** Complete")
        .await;
    assert!(summary.contains("applied by the author"), "{summary}");
    daemon.stop().await;
}

/// A stalled Plan with a change that waits, a daemon that answers the command, and somebody
/// who holds the lock of a merge for longer than the command waits for any other answer.
struct DuringAMerge {
    case: Case,
    daemon: Daemon<Models>,
    merge: tokio::sync::OwnedMutexGuard<()>,
    sentinel: Sentinel,
}

impl DuringAMerge {
    async fn new() -> Option<Self> {
        let (case, _) = after_a_failed_repair(vec![misses(TASK, "table")]).await?;
        let models = Models::default().directing([design(TASK, NEW_TASK)]);
        let daemon = case.start_with(&models, limit(0)).await;
        case.ends(&daemon, PlanStatus::Stalled).await;
        let config = case.repo().join(".loopr/config.yml");
        std::fs::write(config, "transport:\n  client-request-secs: 1\n").unwrap();
        let sentinel = Sentinel::new(case.repo());
        let merge = std::sync::Arc::clone(&daemon.ctx.git_lock).lock_owned().await;
        Some(Self {
            case,
            daemon,
            merge,
            sentinel,
        })
    }

    /// `loopr plan amend --accept 1`, once it has said that it waits.
    async fn accept(&self) -> tokio::process::Child {
        let id = self.case.plan_id().to_string();
        let mut command = command(self.case.repo(), &["-o", "json", "plan", "amend", &id, "--accept", "1"]);
        command.stdout(Stdio::piped()).stderr(Stdio::piped());
        let mut child = tokio::process::Command::from(command).spawn().unwrap();
        let mut told = BufReader::new(child.stderr.as_mut().unwrap()).lines();
        let first = tokio::time::timeout(Duration::from_secs(20), told.next_line()).await;
        let first = first.expect("it says that it waits").unwrap().unwrap();
        assert!(first.starts_with("waiting for loopr: "), "{first}");
        child
    }
}

async fn ended(child: tokio::process::Child) -> (bool, String, String) {
    let output = tokio::time::timeout(Duration::from_secs(20), child.wait_with_output()).await;
    let output = output.expect("the command ends").unwrap();
    let text = |bytes: &[u8]| String::from_utf8_lossy(bytes).into_owned();
    (output.status.success(), text(&output.stdout), text(&output.stderr))
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_command_waits_for_a_merge_and_then_has_the_result() {
    let Some(during) = DuringAMerge::new().await else {
        return;
    };
    let mut child = during.accept().await;
    // More than `client-request-secs`, from the moment when it began to wait.
    let more = tokio::time::timeout(Duration::from_millis(1500), child.wait()).await;
    assert!(more.is_err(), "it has given up: {more:?}");
    assert_eq!(plan_of(&during.case, &during.daemon).await.goal, DOC);
    drop(during.merge);
    let (is_done, said, told) = ended(child).await;
    assert!(is_done, "{told}");
    let said: PlanAmendResult = serde_json::from_str(&said).unwrap();
    assert_eq!((said.items, said.changed), (vec![TASK], true));
    assert!(plan_of(&during.case, &during.daemon).await.goal.contains(NEW_TASK));

    // Every other command keeps its limit.
    let runners = during.daemon.ctx.runners.lock().await;
    let id = during.case.plan_id().to_string();
    let other = command(during.case.repo(), &["plan", "override", &id, "--to", "abandoned"]);
    let other = tokio::process::Command::from(other).output().await.unwrap();
    let told = String::from_utf8_lossy(&other.stderr);
    assert!(
        !other.status.success() && told.contains("request timed out after 1s"),
        "{told}"
    );
    drop(runners);
    drop(during.sentinel);
    during.daemon.stop().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn after_ctrl_c_the_command_says_that_the_change_may_still_be_applied() {
    let Some(during) = DuringAMerge::new().await else {
        return;
    };
    let child = during.accept().await;
    let pid = child.id().unwrap().try_into().unwrap();
    assert_eq!(unsafe { libc::kill(pid, libc::SIGINT) }, 0);
    let (is_done, _, told) = ended(child).await;
    assert!(!is_done && told.contains("the change may still be applied"), "{told}");
    assert_eq!(plan_of(&during.case, &during.daemon).await.goal, DOC);
    // And it is.
    drop(during.merge);
    common::audited::wait_until("the change is applied", async || {
        plan_of(&during.case, &during.daemon).await.goal.contains(NEW_TASK)
    })
    .await;
    drop(during.sentinel);
    during.daemon.stop().await;
}

/// It is told at once, and not after the drain of the connections.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_daemon_that_ends_says_so_to_a_command_that_waits() {
    let Some(during) = DuringAMerge::new().await else {
        return;
    };
    let child = during.accept().await;
    let begun = std::time::Instant::now();
    let (_, (is_done, _, told)) = tokio::join!(during.daemon.stop(), ended(child));
    assert!(
        !is_done && told.contains("the daemon ends, and the plan was not changed"),
        "{told}"
    );
    assert!(begun.elapsed() < Duration::from_secs(5), "{:?}", begun.elapsed());
    let store = Store::open(during.case.repo()).await.unwrap();
    let plan = store.plans().get(during.case.plan_id()).await.unwrap();
    assert!(plan.goal == DOC && plan.amendments[0].applied_at.is_none());
    store.close().await.unwrap();
    drop((during.sentinel, during.merge));
}

// ---------- What changes around it ----------

/// The operator dismisses the finding while the change is checked. The `keeps` is about a
/// question that nobody has any more.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_change_is_dropped_when_its_finding_is_dismissed_during_the_check() {
    let Some((case, audit)) = after_a_failed_repair(vec![misses(TASK, "table")]).await else {
        return;
    };
    let models = Models::default()
        .directing([design(TASK, NEW_TASK)])
        .checking([keeps()]);
    let (dismissed, go_on) = std::sync::mpsc::channel::<()>();
    *models.during_the_check.lock().unwrap() = Some(Box::new(move || go_on.recv().unwrap()));
    let daemon = case.start_with(&models, limit(1)).await;
    common::audited::wait_until("the change is checked", async || {
        !models.checked.lock().unwrap().is_empty()
    })
    .await;
    case.dismiss(&daemon, &audit, 1).await;
    dismissed.send(()).unwrap();
    let ended = case.ends(&daemon, PlanStatus::Complete).await;
    let plan = plan_of(&case, &daemon).await;
    assert_eq!(
        (plan.goal.as_str(), plan.amendments.len(), ended.audits.len()),
        (DOC, 0, 1)
    );
    daemon.stop().await;
}

/// The change comes first, with both commands of the author. After the dismissal the audit
/// allows completion, and it is about the old words.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_change_of_the_author_and_then_a_dismissal_lead_to_another_round() {
    let Some((case, audit)) = after_a_failed_repair(vec![misses(GOAL, "table")]).await else {
        return;
    };
    let give_up = json!({ "cause": "it", "answer": "give-up" });
    let models = Models::default().directing([give_up]);
    let daemon = case.start_with(&models, limit(1)).await;
    case.ends(&daemon, PlanStatus::Stalled).await;
    let doc = DOC.replace(
        "| call | prints |\n|---|---|\n| tool.sh | a list and a table |",
        NEW_DESIGN,
    );
    let params = json!({ "plan": case.plan_id().to_string(), "accept": null, "doc": doc, "reason": "one column" });
    let answer = case.ask(&daemon, MethodName::PlanAmend, params).await.unwrap();
    let said: PlanAmendResult = serde_json::from_value(answer).unwrap();
    assert_eq!((said.items, said.changed), (vec![DESIGN], true));
    case.dismiss(&daemon, &audit, 1).await;
    case.revive(&daemon).await;
    let ended = case.ends(&daemon, PlanStatus::Complete).await;
    let [_, second] = &ended.audits[..] else {
        panic!("{:?}", ended.audits)
    };
    assert_eq!((second.amendments, second.due()), (1, AuditDue::All));
    assert!(
        second
            .sentences
            .iter()
            .any(|s| s.number == DESIGN && s.was_audited_alone())
    );
    // That item has its old words, so the dismissal still holds.
    assert!(second.findings[0].dismissed.is_some());
    daemon.stop().await;
}

// ---------- The round after a change ----------

/// A daemon that is gone had begun it: the branch was looked at, and the first goal.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_restart_goes_on_with_all_that_is_due_and_with_the_proofs_of_the_round_before() {
    let Some(case) = case().await else { return };
    // Finding 1 is about the changed table, and finding 2 about a goal.
    let first = blocked(&case, vec![misses(DESIGN, "a table"), misses(GOAL, "no such words")]);
    let mut second = Audit::new(
        case.plan_id().clone(),
        2,
        first.base_commit.clone(),
        first.head_commit.clone(),
    );
    second.follows = Some(first.head_commit.clone());
    second.due = Some(AuditDue::All);
    second.amendments = 1;
    let new_doc = DOC.replace(
        "| call | prints |\n|---|---|\n| tool.sh | a list and a table |",
        NEW_DESIGN,
    );
    second.sentences = decomposer::amended_sentences(&new_doc, &[], &[DESIGN]);
    let look = |model: &str, job| AuditLook {
        model: model.to_string(),
        job,
        cut_off: None,
    };
    for sentence in &mut second.sentences {
        sentence.looks = vec![look("claude-sonnet-5-6", ReviewerJob::Branch)];
        sentence.was_broken = [GOAL, DESIGN].contains(&sentence.number);
    }
    assert_eq!(second.sentences[0].number, GOAL);
    second.sentences[0]
        .looks
        .push(look("claude-opus-5-6", ReviewerJob::Sentences));
    second.reviewer("claude-sonnet-5-6", ReviewerJob::Branch).outcome = Some(ReviewerOutcome::Finished);
    save(&case, &[&first, &second], &[given_up(&first)]).await;
    leave(&case, |plan| {
        change_the_text(plan, DESIGN, NEW_DESIGN, AppliedBy::Loopr)
    })
    .await;
    let give_up = json!({ "cause": "it", "answer": "give-up" });
    let models = Models::default().directing([give_up]);
    let daemon = case.start_with(&models, limit(1)).await;
    let ended = case.ends(&daemon, PlanStatus::Stalled).await;
    models.assert_used_up();
    // Nobody looks again at what was seen: one conversation for each sentence that was left.
    let shown = models.shown.lock().unwrap().clone();
    assert!(
        shown.iter().all(|first| first.contains("\n## [")),
        "the branch was looked at again"
    );
    assert!(
        shown.iter().all(|first| !first.contains("\n## [1]")),
        "the first goal was looked at again"
    );
    assert_eq!(shown.len(), 3, "{shown:#?}");

    let [_, second] = &ended.audits[..] else {
        panic!("{:?}", ended.audits)
    };
    assert_eq!((second.due, second.interruptions.len()), (Some(AuditDue::All), 1));
    let due: Vec<_> = second.sentences.iter().map(|s| (s.number, s.kind)).collect();
    use SentenceKind::{Amended, Rule};
    assert_eq!(due, [(GOAL, Rule), (2, Rule), (3, Rule), (DESIGN, Amended)]);
    assert!(
        second.sentences.iter().all(|s| s.was_audited_alone()),
        "{:?}",
        second.sentences
    );
    // The proof about the old table did not run. The other one did, and shows the defect.
    let [again] = &second.findings[..] else {
        panic!("{:?}", second.findings)
    };
    assert_eq!(
        (again.sentence, again.repeats_finding, again.blocking),
        (Some(GOAL), Some(2), true)
    );
    daemon.stop().await;
}

/// Another reviewer has released a proven defect with words of the plan. They are gone now, and
/// the quote does not say which item it was from.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_finding_that_was_released_is_asked_about_again_after_a_change() {
    let Some(case) = case().await else { return };
    let mut released = misses(GOAL, "no such words");
    released.proof.as_mut().unwrap().old = runs(10);
    released.found_by = Some("claude-opus-5-6".to_string());
    released.opinion = Some(Opinion {
        by: "claude-sonnet-5-6".to_string(),
        demanded: false,
        quote: "a list and a table".to_string(),
        why: "the table says what it prints".to_string(),
    });
    released.judge();
    assert!(!released.blocking);
    let mut overruled = misses(GOAL, "no other words");
    overruled.dismissed = Some("I do not want them".to_string());
    let first = blocked(&case, vec![released, overruled]);
    save(&case, &[&first], &[given_up(&first)]).await;
    leave(&case, |plan| {
        change_the_text(plan, DESIGN, NEW_DESIGN, AppliedBy::Author)
    })
    .await;
    let models = Models::default()
        .answering([answer(1, "yes", "tool.sh prints a list")])
        .directing([json!({ "cause": "it", "answer": "give-up" })]);
    let daemon = case.start_with(&models, limit(1)).await;
    let ended = case.ends(&daemon, PlanStatus::Stalled).await;
    models.assert_used_up();
    assert_eq!(*models.asked.lock().unwrap(), ["claude-sonnet-5-6"]);
    let [again, still_overruled] = &ended.audits[1].findings[..] else {
        panic!("{:?}", ended.audits[1].findings)
    };
    assert!(again.blocking && again.opinion.as_ref().unwrap().demanded);
    assert_eq!(
        again.proof.as_ref().unwrap().script,
        first.findings[0].proof.as_ref().unwrap().script
    );
    // The word of the author holds: its item has the words that he read.
    assert_eq!(still_overruled.dismissed, first.findings[1].dismissed);
    daemon.stop().await;
}

/// The look at the branch is the one of the model that said `keeps`. It is not enough for a
/// goal, and not for the table that the finding was about.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn without_a_look_of_its_own_at_each_goal_and_at_the_changed_table_the_plan_stalls() {
    let Some((case, _)) = after_a_failed_repair(vec![misses(DESIGN, "table")]).await else {
        return;
    };
    let models = Models::default()
        .directing([design(DESIGN, NEW_DESIGN)])
        .checking([keeps()]);
    // The report of the look at the branch uses up what is left.
    *models.report_tokens.lock().unwrap() = 2_000_000;
    let daemon = case.start_with(&models, limit(1)).await;
    let ended = case.ends(&daemon, PlanStatus::Stalled).await;
    let [_, second] = &ended.audits[..] else {
        panic!("{:?}", ended.audits)
    };
    assert_eq!(second.outcome, None);
    let looked_at_once = |look: &AuditLook| look.job == ReviewerJob::Branch && look.cut_off.is_none();
    assert!(second.sentences.iter().all(|s| s.looks.iter().any(looked_at_once)));
    for words in [
        "nobody has looked at these by themselves:\n- [1] tool.sh prints a list",
        "\n- [4] | call | prints |",
    ] {
        assert!(ended.reason.contains(words), "{words}: {}", ended.reason);
    }
    daemon.stop().await;

    case.target.revive().await;
    let more = |config: &mut Config| {
        config.audit.max_cost_usd = 100.0;
        config.audit.max_amendments = Some(1);
    };
    let daemon = case.start_with(&models, more).await;
    let ended = case.ends(&daemon, PlanStatus::Complete).await;
    assert_eq!(ended.audits.len(), 2);
    assert!(ended.audits[1].sentences.iter().all(|s| s.was_audited_alone()));
    daemon.stop().await;
}

/// The rounds before have spent all that a Plan without a change may cost. The round after the
/// change and the question to the Director about it are paid all the same.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_change_brings_the_money_for_its_round_and_for_what_follows() {
    let Some(case) = case().await else { return };
    let mut first = blocked(&case, vec![misses(DESIGN, "table"), misses(GOAL, "no such words")]);
    first.reviewer("claude-opus-5-6", ReviewerJob::Sentences).spent_micros = 10_000_000;
    save(&case, &[&first], &[given_up(&first)]).await;
    leave(&case, |plan| {
        change_the_text(plan, DESIGN, NEW_DESIGN, AppliedBy::Author)
    })
    .await;
    let give_up = json!({ "cause": "it", "answer": "give-up" });
    let models = Models::default().directing([give_up]);
    let daemon = case.start_with(&models, limit(1)).await;
    let ended = case.ends(&daemon, PlanStatus::Stalled).await;
    models.assert_used_up();
    let [_, second] = &ended.audits[..] else {
        panic!("{:?}", ended.audits)
    };
    assert_eq!((second.outcome, second.amendments), (Some(AuditOutcome::Reviewed), 1));
    assert!(second.sentences.iter().all(|s| s.was_audited_alone()));
    assert!(
        ended.reason.starts_with("the Director has given up"),
        "{}",
        ended.reason
    );
    daemon.stop().await;
}

/// An old test holds the code to the words that the plan does not have any more. No repair
/// may remove it, so somebody has to know.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_repair_after_a_change_cannot_remove_a_test_and_the_stall_names_both() {
    let Some(case) = case().await else { return };
    let first = blocked(&case, vec![misses(DESIGN, "table")]);
    let mut second = blocked(&case, vec![misses(GOAL, "the list")]);
    second.round = 2;
    second.follows = Some(first.head_commit.clone());
    second.due = Some(AuditDue::All);
    second.amendments = 1;
    second.directions = vec![Direction {
        findings: vec![1],
        red_checks: Vec::new(),
        cause: "the list has no name".to_string(),
        answer: DirectionAnswer::Repair {
            guidance: "Name it".to_string(),
            files: Vec::new(),
        },
    }];
    save(&case, &[&first, &second], &[given_up(&first)]).await;
    leave(&case, |plan| {
        change_the_text(plan, DESIGN, NEW_DESIGN, AppliedBy::Loopr)
    })
    .await;
    let models = Models::default().repairing([
        Attempt::Proposes(vec![("tool.sh", Some("echo the list\n")), ("tests/old.rs", None)]),
        Attempt::AsksForHelp,
    ]);
    let two_repairs = |config: &mut Config| {
        config.audit.max_repairs = 2;
        config.audit.max_amendments = Some(1);
    };
    let daemon = case.start_with(&models, two_repairs).await;
    let ended = case.ends(&daemon, PlanStatus::Stalled).await;
    models.assert_used_up();
    let repair = ended.fixes.last().unwrap();
    assert_eq!(
        (repair.status, repair.failed_attempts.len()),
        (WorkStatus::Abandoned, 2)
    );
    assert!(
        repair.failed_attempts[0]
            .reason
            .contains("gone: tests/old.rs: it_prints_a_list"),
        "{}",
        repair.failed_attempts[0].reason
    );
    for words in [
        "no repair is left",
        "- tests/old.rs: it_prints_a_list\n",
        "[4] was:\n    | call | prints |\n    |---|---|\n    | tool.sh | a list and a table |\n[4] is now:\n",
        "remove them on the branch of the Plan yourself",
    ] {
        assert!(ended.reason.contains(words), "{words}: {}", ended.reason);
    }
    daemon.stop().await;
}
