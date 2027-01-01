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
