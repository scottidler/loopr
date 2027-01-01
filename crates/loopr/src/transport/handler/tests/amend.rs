//! `plan.amend`: the author's answer to a stalled Plan.

use decomposer::amendment::{apply, protected};
use domain::{
    AmendedBy, Amendment, AppliedBy, Audit, AuditFinding, AuditOutcome, Direction, DirectionAnswer, Plan, PlanStatus,
    ProposedChange, Work, WorkStatus,
};
use ipc::PlanAmendResult;
use serde_json::json;

use super::*;

const REPO: &str = "acme/tool";

const DOC: &str = "\
# Planning Doc: A tool

## Goals

- tool.sh prints a list

## Non-Goals

- tool.sh never leaves a file behind

## Implementation Plan

### Phase 1: The list
- Write the list
- Print a table behind it
- **Success criteria:** `bash tool.sh` prints list
";

const TASK: &str = "Print a table behind it";

type Ctx = Arc<DaemonContext<AnthropicClient>>;

fn number_of(text: &str) -> usize {
    let items = decomposer::plan_items(DOC);
    items.iter().find(|item| item.text == text).unwrap().number
}

/// A stalled Plan from `DOC` with its finished Work and one finished audit, whose Director
/// has given the task new words that wait for the author.
struct Stalled {
    plan: Plan,
    audit: Audit,
    work: Work,
}

fn stalled() -> Stalled {
    let mut plan = Plan::new(DOC.to_string());
    plan.status = PlanStatus::Stalled;
    plan.branch = Some("main".to_string());
    plan.doc = Some(decomposer::read_doc(DOC, REPO).unwrap().source(REPO));
    let mut work = Work::new(plan.id.clone(), "Phase 1: The list".to_string());
    work.status = WorkStatus::Done;
    let audit = Audit::new(plan.id.clone(), 1, None, String::new());
    Stalled { plan, audit, work }
}

fn head(repo: &std::path::Path) -> String {
    let mut git = std::process::Command::new("git");
    let out = git.arg("-C").arg(repo).args(["rev-parse", "HEAD"]).output().unwrap();
    String::from_utf8(out.stdout).unwrap().trim().to_string()
}

/// Give the audit the head of the branch, and the Plan the change that waits.
fn ready(ctx: &Ctx, records: &mut Stalled) {
    let tip = head(&ctx.target);
    let proposed = vec![ProposedChange {
        item: number_of(TASK),
        text: "Print no table".to_string(),
    }];
    let applied = apply(DOC, REPO, &proposed).unwrap();
    let audit = &mut records.audit;
    audit.head_commit = tip.clone();
    audit.outcome = Some(AuditOutcome::Reviewed);
    audit.findings = vec![AuditFinding {
        defect: "there is no table".to_string(),
        blocking: true,
        sentence: Some(number_of(TASK)),
        ..AuditFinding::default()
    }];
    audit.directions = vec![Direction {
        findings: vec![1],
        red_checks: Vec::new(),
        cause: "one column".to_string(),
        answer: DirectionAnswer::Design {
            question: "May there be none?".to_string(),
            changes: proposed,
            proof: "finding 1".to_string(),
        },
    }];
    records.plan.amendments = vec![Amendment {
        changes: applied.changes,
        proof: "finding 1".to_string(),
        by: AmendedBy::Director,
        audit: Some(audit.id.clone()),
        direction: Some(0),
        tip: Some(tip),
        after: 0,
        protected: Vec::new(),
        checks: Vec::new(),
        applied_at: None,
        applied_by: None,
    }];
}

async fn store(ctx: &Ctx, records: &Stalled) {
    ctx.store.plans().create(records.plan.clone()).await.unwrap();
    ctx.store.works().create(records.work.clone()).await.unwrap();
    ctx.store.audits().create(records.audit.clone()).await.unwrap();
}

/// What `stalled` and `ready` make, changed by `change` before it is stored.
async fn case(change: impl FnOnce(&mut Stalled)) -> (TempDir, Ctx, Stalled) {
    let (dir, ctx) = stub_ctx().await;
    let mut records = stalled();
    ready(&ctx, &mut records);
    change(&mut records);
    store(&ctx, &records).await;
    (dir, ctx, records)
}

async fn send(ctx: &Ctx, params: serde_json::Value) -> Result<PlanAmendResult, String> {
    let request = DaemonRequest {
        id: 1,
        method: "plan.amend".into(),
        params,
    };
    let answer = dispatch(&request, &mut HandshakeState::Complete, ctx).await;
    match answer.error {
        Some(e) => Err(e.message()),
        None => Ok(serde_json::from_value(answer.result.unwrap()).unwrap()),
    }
}

/// The first change is the one of the Director in `ready`.
async fn accept(ctx: &Ctx, plan: &Plan) -> Result<PlanAmendResult, String> {
    accept_number(ctx, plan, 1).await
}

async fn accept_number(ctx: &Ctx, plan: &Plan, number: usize) -> Result<PlanAmendResult, String> {
    let params = json!({ "plan": plan.id.to_string(), "accept": number, "doc": null, "reason": null });
    send(ctx, params).await
}

async fn own_words(ctx: &Ctx, plan: &Plan, doc: &str) -> Result<PlanAmendResult, String> {
    let params = json!({ "plan": plan.id.to_string(), "accept": null, "doc": doc, "reason": " it is so\n" });
    send(ctx, params).await
}

/// His copy of the text with the words of change `after`.
async fn own_words_after(ctx: &Ctx, plan: &Plan, doc: &str, after: usize) -> Result<PlanAmendResult, String> {
    let params = json!({
        "plan": plan.id.to_string(), "accept": null, "doc": doc, "reason": "it is so", "after": after,
    });
    send(ctx, params).await
}

async fn saved(ctx: &Ctx, plan: &Plan) -> Plan {
    ctx.store.plans().get(&plan.id).await.unwrap()
}

#[tokio::test]
async fn accept_applies_the_change_that_waits_and_starts_nothing() {
    let (_dir, ctx, records) = case(|_| {}).await;
    let said = accept(&ctx, &records.plan).await.unwrap();
    assert_eq!((said.items, said.changed), (vec![number_of(TASK)], true));
    let next = format!("`loopr plan override {} --to active`", records.plan.id);
    assert!(said.next.contains(&next), "{}", said.next);

    let plan = saved(&ctx, &records.plan).await;
    assert_eq!(plan.goal, DOC.replace(TASK, "Print no table"));
    assert_eq!(plan.status, PlanStatus::Stalled);
    let [amendment] = &plan.amendments[..] else {
        panic!("{:?}", plan.amendments)
    };
    assert_eq!(
        (amendment.by, amendment.applied_by),
        (AmendedBy::Director, Some(AppliedBy::Author))
    );
    assert!(amendment.applied_at.is_some());
    assert!(!ctx.runners.lock().await.has(&plan.id), "nothing is started");
    let works = ctx.store.works().list_by_parent_id(&plan.id).await.unwrap();
    assert_eq!(json!(works), json!([records.work]));
    assert_eq!(ctx.store.audits().list_by_plan_id(&plan.id).await.unwrap().len(), 1);

    let again = accept(&ctx, &records.plan).await.unwrap();
    assert!(!again.changed);
    assert_eq!(again.notes, ["change 1 is applied already, so nothing was written"]);
    assert_eq!(json!(saved(&ctx, &records.plan).await), json!(plan));
}

/// The answer to the first command got lost, and a round has run since. The author has read the
/// first change, and not the one that waits now.
#[tokio::test]
async fn accept_applies_only_the_change_with_the_number_that_the_author_has_read() {
    for (became, why) in [
        (
            None,
            "change 1 is void, because the text of the plan was changed after it was written.",
        ),
        (Some(1), "change 1 is applied already"),
    ] {
        let (_dir, ctx, records) = case(|records| {
            let mut first = records.plan.amendments[0].clone();
            (first.audit, first.applied_at) = (Some(domain::AuditId::new()), became);
            first.after = usize::from(became.is_none());
            records.plan.amendments[0].after = usize::from(became.is_some());
            records.plan.amendments.insert(0, first);
        })
        .await;
        let id = records.plan.id.to_string();
        let said = match accept_number(&ctx, &records.plan, 1).await {
            Ok(said) => {
                assert!(!said.changed);
                said.notes.join(" ")
            }
            Err(refused) => refused,
        };
        let waits = format!(
            "Change 2 waits for you: read it with `loopr show {id}`, and `loopr plan amend {id} --accept 2` applies it"
        );
        assert!(said.contains(why) && said.contains(&waits), "{said}");
        for unknown in [0, 3] {
            let refused = accept_number(&ctx, &records.plan, unknown).await.unwrap_err();
            let no_such = format!("the plan has no change {unknown}. Change 2 waits");
            assert!(refused.contains(&no_such), "{refused}");
        }
        assert_eq!(json!(saved(&ctx, &records.plan).await), json!(records.plan));
        let said = accept_number(&ctx, &records.plan, 2).await.unwrap();
        assert!(said.changed);
        let plan = saved(&ctx, &records.plan).await;
        assert_eq!(plan.goal, DOC.replace(TASK, "Print no table"));
        assert!(plan.amendments[1].applied_at.is_some());
    }
}

#[tokio::test]
async fn accept_without_a_change_that_waits_is_refused_and_says_why() {
    let (_dir, ctx, records) = case(|records| records.plan.amendments.clear()).await;
    let refused = accept(&ctx, &records.plan).await.unwrap_err();
    assert!(
        refused.contains("the plan has no change 1. No change waits for you.") && refused.contains("--doc"),
        "{refused}"
    );

    // The finding that it was about is dismissed.
    let (_dir, ctx, records) = case(|records| records.audit.findings[0].dismissed = Some("no".to_string())).await;
    let refused = accept(&ctx, &records.plan).await.unwrap_err();
    assert!(
        refused.contains("change 1 is void, because what it is about is not open any more. No change waits for you"),
        "{refused}"
    );
    assert_eq!(saved(&ctx, &records.plan).await.goal, DOC);

    // The branch has moved.
    let (_dir, ctx, records) = case(|records| {
        records.plan.amendments[0].tip = Some("0000".to_string());
        records.audit.head_commit = "0000".to_string();
    })
    .await;
    let refused = accept(&ctx, &records.plan).await.unwrap_err();
    assert!(refused.contains("void, because the branch has changed"), "{refused}");
    assert_eq!(saved(&ctx, &records.plan).await.goal, DOC);
}

#[tokio::test]
async fn a_doc_with_a_changed_goal_is_applied_as_the_change_of_the_author() {
    let (_dir, ctx, records) = case(|_| {}).await;
    let doc = DOC.replace("prints a list", "prints one column");
    let said = own_words(&ctx, &records.plan, &doc).await.unwrap();
    assert_eq!(said.items, [number_of("tool.sh prints a list")]);
    assert_eq!(said.notes, ["the change of the Director that waited is void now"]);

    let plan = saved(&ctx, &records.plan).await;
    assert_eq!((plan.goal.as_str(), plan.status), (doc.as_str(), PlanStatus::Stalled));
    let [waited, own] = &plan.amendments[..] else {
        panic!("{:?}", plan.amendments)
    };
    assert_eq!(waited.applied_at, None);
    assert_eq!(
        (own.by, own.applied_by, own.proof.as_str()),
        (AmendedBy::Author, Some(AppliedBy::Author), "it is so")
    );
    assert_eq!((own.audit.as_ref(), own.direction, own.after), (None, None, 0));
    assert_eq!(own.protected, protected(DOC, REPO, &own.items()));
    assert_eq!(own.protected, said.items, "a goal is protected, and he may change it");
    let refused = accept(&ctx, &plan).await.unwrap_err();
    assert!(refused.contains("the text of the plan was changed"), "{refused}");

    // A second one has an entry of its own, and the first one stays.
    let more = doc.replace("prints one column", "prints two columns");
    let said = own_words_after(&ctx, &records.plan, &more, 2).await.unwrap();
    assert!(said.notes.is_empty(), "{:?}", said.notes);
    let plan = saved(&ctx, &records.plan).await;
    assert_eq!((plan.goal.as_str(), plan.amendments.len()), (more.as_str(), 3));
    assert_eq!(plan.amendments[1].changes[0].now, "tool.sh prints one column");
}

/// Both copies were made from the first text, and each changes another item. The second one has
/// the old words of the first item, and nobody meant to bring them back.
#[tokio::test]
async fn two_docs_from_the_same_text_cannot_undo_each_other() {
    let (_dir, ctx, records) = case(|_| {}).await;
    let (goal, task) = (
        DOC.replace("prints a list", "prints one column"),
        DOC.replace(TASK, "Print no table"),
    );
    own_words(&ctx, &records.plan, &goal).await.unwrap();
    let refused = own_words(&ctx, &records.plan, &task).await.unwrap_err();
    let id = records.plan.id.to_string();
    for words in [
        "your doc was made before change 2, and",
        &format!("[{}] has other words since", number_of("tool.sh prints a list")),
        &format!("`loopr show {id}`"),
        "`--after 2`",
    ] {
        assert!(refused.contains(words), "{words}: {refused}");
    }
    let plan = saved(&ctx, &records.plan).await;
    assert_eq!((plan.goal.as_str(), plan.amendments.len()), (goal.as_str(), 2));
    // The same command again, after an answer that got lost.
    let again = own_words(&ctx, &records.plan, &goal).await.unwrap_err();
    assert!(again.contains("nothing to change"), "{again}");

    // Whoever says that his copy has the change may take its words back.
    let said = own_words_after(&ctx, &records.plan, &task, 2).await.unwrap();
    assert_eq!(said.items.len(), 2);
    assert_eq!(saved(&ctx, &records.plan).await.goal, task);
    for wrong in [1, 2, 9] {
        let refused = own_words_after(&ctx, &records.plan, DOC, wrong).await.unwrap_err();
        assert!(refused.contains("`--after 3`"), "{refused}");
    }
}

#[tokio::test]
async fn a_doc_that_is_a_new_plan_is_refused_and_changes_nothing() {
    let (_dir, ctx, records) = case(|_| {}).await;
    let added = DOC.replace("- Write the list\n", "- Write the list\n- Write more\n");
    let refused = own_words(&ctx, &records.plan, &added).await.unwrap_err();
    assert!(
        refused.contains("a new Plan") && refused.contains(&format!("[{}]", number_of(TASK))),
        "{refused}"
    );

    let renamed = DOC.replace("### Phase 1: The list", "### Phase 1: The columns");
    let refused = own_words(&ctx, &records.plan, &renamed).await.unwrap_err();
    // A heading is no item. The first one under it stands in another place.
    let under = format!(
        "The first item that differs is [{}], which reads \"Write the list\" under another heading",
        number_of("Write the list")
    );
    assert!(refused.contains("a new Plan") && refused.contains(&under), "{refused}");

    let refused = own_words(&ctx, &records.plan, DOC).await.unwrap_err();
    assert!(refused.contains("nothing to change"), "{refused}");
    assert_eq!(json!(saved(&ctx, &records.plan).await), json!(records.plan));
}

#[tokio::test]
async fn what_is_no_word_is_not_taken_over_and_the_answer_says_so() {
    let (_dir, ctx, records) = case(|_| {}).await;
    let doc = DOC
        .replace(TASK, "Print no table")
        .replace("## Non-Goals\n", "## Non-Goals\n\n");
    let said = own_words(&ctx, &records.plan, &doc).await.unwrap();
    assert!(said.notes.iter().any(|n| n.contains("blank lines")), "{:?}", said.notes);
    assert_eq!(
        saved(&ctx, &records.plan).await.goal,
        DOC.replace(TASK, "Print no table")
    );
}

#[tokio::test]
async fn a_doc_that_makes_the_record_too_big_is_refused() {
    let (_dir, ctx, records) = case(|_| {}).await;
    // The record has the new words four times, and the doc may have them once.
    let long = "x".repeat(ipc::MAX_DOC_BYTES - DOC.len());
    let doc = DOC.replace(TASK, &long);
    let refused = own_words(&ctx, &records.plan, &doc).await.unwrap_err();
    assert!(refused.contains("too big"), "{refused}");
    assert_eq!(json!(saved(&ctx, &records.plan).await), json!(records.plan));
}

#[tokio::test]
async fn a_plan_that_cannot_take_a_change_refuses_both_forms_with_the_reason() {
    type Spoil = fn(&mut Stalled);
    let cases: [(Spoil, &str); 5] = [
        (|r| r.work.status = WorkStatus::Blocked, "is open (blocked)"),
        (|r| r.audit.outcome = None, "is unfinished"),
        (|r| r.plan.doc = None, "is from a goal"),
        (|r| r.plan.status = PlanStatus::Auditing, "only a stalled Plan"),
        (|r| r.plan.status = PlanStatus::Complete, "only a stalled Plan"),
    ];
    for (spoil, why) in cases {
        let (_dir, ctx, records) = case(spoil).await;
        let doc = DOC.replace(TASK, "Print no table");
        for refused in [
            accept(&ctx, &records.plan).await.unwrap_err(),
            own_words(&ctx, &records.plan, &doc).await.unwrap_err(),
        ] {
            assert!(refused.contains(why), "{why}: {refused}");
            assert!(refused.contains("loopr plan"), "what to do next: {refused}");
        }
        assert_eq!(json!(saved(&ctx, &records.plan).await), json!(records.plan));
    }

    let (_dir, ctx) = stub_ctx().await;
    let mut records = stalled();
    records.plan.amendments.clear();
    ctx.store.plans().create(records.plan.clone()).await.unwrap();
    let refused = accept(&ctx, &records.plan).await.unwrap_err();
    assert!(refused.contains("no final audit"), "{refused}");
}

#[tokio::test]
async fn the_daemon_takes_one_of_the_two_forms_and_a_reason_only_with_a_doc() {
    let (_dir, ctx, records) = case(|_| {}).await;
    let plan = records.plan.id.to_string();
    for (accept, doc, reason, why) in [
        (Some(1), Some(DOC), None, "not both"),
        (Some(1), None, Some("so"), "belongs to `--doc`"),
        (None, None, None, "give `--accept <n>`"),
        (None, Some(DOC), None, "needs a `--reason`"),
        (None, Some(DOC), Some(" \n"), "needs a `--reason`"),
    ] {
        let params = json!({ "plan": plan, "accept": accept, "doc": doc, "reason": reason });
        let refused = send(&ctx, params).await.unwrap_err();
        assert!(refused.contains(why), "{why}: {refused}");
    }
    assert_eq!(json!(saved(&ctx, &records.plan).await), json!(records.plan));
}

/// The store writes its file before its index, so the daemon and the file can disagree about the
/// words. Nobody may be told that the change is gone.
#[tokio::test]
async fn a_write_that_fails_halfway_says_that_a_restart_can_bring_the_change() {
    let (dir, ctx, records) = case(|_| {}).await;
    let index = rusqlite::Connection::open(dir.path().join(".loopr/taskstore/taskstore.db")).unwrap();
    index
        .execute_batch(
            "CREATE TRIGGER no_plans BEFORE INSERT ON records WHEN NEW.collection = 'plans' \
             BEGIN SELECT RAISE(ABORT, 'no'); END",
        )
        .unwrap();
    let refused = accept(&ctx, &records.plan).await.unwrap_err();
    for words in [
        "could not be saved, or only halfway",
        "This daemon goes on with the plan as it was",
        "a restart of the daemon brings it",
        "`loopr daemon stop`",
        &format!("`loopr show {}`", records.plan.id),
    ] {
        assert!(refused.contains(words), "{words}: {refused}");
    }
    assert_eq!(saved(&ctx, &records.plan).await.goal, DOC);
    index.execute_batch("DROP TRIGGER no_plans").unwrap();
    drop((ctx, index));
    let store = store::Store::open(dir.path()).await.unwrap();
    let plan = store.plans().get(&records.plan.id).await.unwrap();
    assert_eq!(plan.goal, DOC.replace(TASK, "Print no table"), "the restart brings it");
}
