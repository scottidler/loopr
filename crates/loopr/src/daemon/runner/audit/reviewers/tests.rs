#![allow(clippy::unwrap_used)]

use super::*;

#[test]
fn a_work_is_given_up_when_it_was_abandoned_or_replaced() {
    let work = |title: &str, status: WorkStatus| {
        let mut work = Work::new(PlanId::new(), title.to_string());
        work.status = status;
        work
    };
    // What a repair left is still a defect.
    let mut repair = work("repair", WorkStatus::Abandoned);
    repair.fixes_audit = Some(domain::AuditId::new());
    let works = [
        repair,
        work("built", WorkStatus::Done),
        work("abandoned", WorkStatus::Abandoned),
        work("replaced", WorkStatus::Superseded),
    ];
    assert_eq!(given_up(&works), ["abandoned", "replaced"]);
}

/// The reader of a report refuses a finding on one of these.
#[test]
fn the_audited_plan_has_the_numbers_of_its_intent() {
    let plan = Plan::new("## Intent\n- it is short\n\n## Goals\n- a list\n".to_string());
    let audit = Audit::new(plan.id.clone(), 1, None, "head".to_string());
    let audited = audited_plan(&plan, &[], &audit);
    assert_eq!(audited.intent_items.into_iter().collect::<Vec<_>>(), [1]);
    assert_eq!(audited.items, ["it is short", "a list"]);
}

/// Every reviewer and the Director are shown them.
#[test]
fn the_audited_plan_has_the_words_of_its_intent() {
    let audit = Audit::new(PlanId::new(), 1, None, "head".to_string());
    let plan = Plan::new("## Intent\n- it is short\n- it is plain\n\n## Goals\n- a list\n".to_string());
    assert_eq!(audited_plan(&plan, &[], &audit).intent, ["it is short", "it is plain"]);
    let plan = Plan::new("## Goals\n- a list\n".to_string());
    assert!(audited_plan(&plan, &[], &audit).intent.is_empty());
}

/// The Director can change the text of a planning doc alone, and reads why one does not fit.
#[test]
fn only_a_planning_doc_takes_a_change() {
    let doc = "# Tool\n\n## Goals\n- a list\n\n## Implementation Plan\n\n### Phase 1: Build\n- Write `a`\n\
               - **Success criteria:** `cat a` prints it\n";
    let mut plan = Plan::new(doc.to_string());
    assert!(try_change(&plan).is_none());
    plan.doc = Some(decomposer::read_doc(doc, "tool").unwrap().source("tool"));
    let try_change = try_change(&plan).unwrap();
    let change = |item, text: &str| ProposedChange {
        item,
        text: text.to_string(),
    };
    assert_eq!(try_change(&[change(2, "Write `b`")]), Ok(()));
    let fault = try_change(&[change(9, "Write `b`")]).unwrap_err();
    assert_eq!(fault, "The plan has no item [9]");
}
