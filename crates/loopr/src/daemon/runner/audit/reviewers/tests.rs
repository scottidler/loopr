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
