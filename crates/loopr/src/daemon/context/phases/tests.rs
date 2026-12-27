#![allow(clippy::unwrap_used)]

use std::sync::Arc;

use domain::{FailureCause, Guidance, RetryStart, SourceDoc, SourcePhase};
use tempfile::TempDir;

use super::*;
use crate::daemon::context::tests::shutdown::ctx_for_test;

/// A Plan from a doc with three phases, and their Works in a chain.
fn chain(statuses: [WorkStatus; 3]) -> (Plan, Vec<Work>) {
    let phases = (1..=3).map(|number| SourcePhase {
        heading: format!("Phase {number}"),
        model: None,
    });
    let mut plan = Plan::new("the doc".to_string());
    plan.background = Some(Vec::new());
    plan.doc = Some(SourceDoc {
        title: "A shop".to_string(),
        repo: "acme/shop".to_string(),
        phases: phases.collect(),
        steps_before: Vec::new(),
        steps_after: Vec::new(),
    });
    let mut works: Vec<Work> = Vec::new();
    for (status, phase) in statuses.into_iter().zip(&plan.doc.as_ref().unwrap().phases) {
        let mut work = Work::new(plan.id.clone(), phase.heading.clone());
        work.status = status;
        work.blocked_cause = (status == WorkStatus::Blocked).then_some(FailureCause::DependencyGaveUp);
        work.dependencies = works.last().map(|w| w.id.clone()).into_iter().collect();
        works.push(work);
    }
    (plan, works)
}

const PENDING: [WorkStatus; 3] = [WorkStatus::Pending; 3];

fn same(work: &Work) -> Work {
    let mut twin = Work::new(work.parent_id.clone(), work.title.clone());
    twin.dependencies = work.dependencies.clone();
    twin
}

#[test]
fn one_work_per_phase_in_a_chain_is_no_fault() {
    let (mut plan, mut works) = chain(PENDING);
    let mut repair = Work::new(plan.id.clone(), "Repair".to_string());
    repair.fixes_audit = Some(domain::AuditId::new());
    works.push(repair);
    works.reverse();
    assert_eq!(fault_of(&plan, &works), None);
    // A Plan from a goal stores no phases.
    plan.doc = None;
    assert_eq!(fault_of(&plan, &works[..1]), None);
}

#[test]
fn a_fault_names_what_is_missing_double_or_out_of_place() {
    let (plan, works) = chain(PENDING);
    let fault = |works: &[Work]| fault_of(&plan, works).unwrap();

    let missing = fault(&works[..2]);
    assert!(missing.contains("\n- \"Phase 3\" has no Work\nloopr does"), "{missing}");
    assert!(missing.contains("loopr plan create --doc"), "{missing}");

    let twin = same(&works[1]);
    let double = fault(&[works.as_slice(), std::slice::from_ref(&twin)].concat());
    let both = format!("\n- \"Phase 2\" has 2 Works: {}, {}\nloopr does", works[1].id, twin.id);
    assert!(double.contains(&both), "{double}");

    let mut other = works.clone();
    other[2].title = "Phase 9".to_string();
    let unknown = fault(&other);
    assert!(unknown.contains("\"Phase 3\" has no Work"), "{unknown}");
    assert!(
        unknown.contains(&format!("of no phase of the doc: {}", works[2].id)),
        "{unknown}"
    );

    for dependencies in [vec![], vec![works[0].id.clone()]] {
        let mut loose = works.clone();
        loose[2].dependencies = dependencies;
        let loose = fault(&loose);
        assert!(
            loose.contains("(\"Phase 3\") does not wait for exactly the phase before it"),
            "{loose}"
        );
    }

    let mut lost = plan.clone();
    lost.background = None;
    let lost = fault_of(&lost, &works).unwrap();
    assert!(
        lost.contains("nobody saved which items of the doc no Work owns"),
        "{lost}"
    );
}

#[test]
fn a_phase_waits_for_the_first_one_that_is_not_done() {
    use WorkStatus::{Abandoned, Blocked, Done, InReview, Pending, Ready};
    for (first, second, told) in [
        (Done, Done, None),
        (Done, InReview, Some("(second) is inreview. Wait until it is done")),
        (Abandoned, Blocked, Some("(first) was given up, so nothing after it")),
        (Ready, Abandoned, Some("(first) is ready. Wait")),
        (
            Blocked,
            Pending,
            Some("(first) is blocked. Order that one first: `loopr work override first --status ready`"),
        ),
    ] {
        let (plan, works) = chain([first, second, Ready]);
        let why = why_it_waits(&plan, &works[2], &works);
        let why = why.map(|why| {
            why.replace(works[0].id.as_ref(), "first")
                .replace(works[1].id.as_ref(), "second")
        });
        match told {
            None => assert_eq!(why, None),
            Some(told) => assert!(why.as_ref().unwrap().contains(told), "{why:?}"),
        }
    }
    let (mut plan, works) = chain([Blocked, Blocked, Ready]);
    plan.doc = None;
    assert_eq!(why_it_waits(&plan, &works[2], &works), None, "a goal has no phases");
}

/// The last gate, whoever asks. The target is no git repo, so an attempt that starts ends
/// `Blocked`, and is counted.
#[tokio::test]
async fn no_implementer_starts_before_the_phase_before_is_done() {
    use WorkStatus::{Blocked, Done, Ready};
    for (first, has_doc, starts) in [(Blocked, true, false), (Done, true, true), (Blocked, false, true)] {
        let td = TempDir::new().unwrap();
        let ctx = ctx_for_test(td.path().to_path_buf()).await;
        let (mut plan, works) = chain([first, Ready, Blocked]);
        if !has_doc {
            plan.doc = None;
        }
        ctx.store.plans().create(plan).await.unwrap();
        ctx.store.works().create_many(works.clone()).await.unwrap();
        Arc::clone(&ctx).spawn_implementer_for_work(works[1].clone()).await;
        let after = ctx.store.works().get(&works[1].id).await.unwrap();
        assert_eq!(after.status != Ready, starts, "{first}, a doc: {has_doc}");
    }
}

/// It would be `Ready`, and nobody could start it.
#[tokio::test]
async fn the_director_cannot_order_a_phase_before_its_turn() {
    use WorkStatus::{Blocked, Done};
    for (first, attempts) in [(Blocked, 0), (Done, 1)] {
        let td = TempDir::new().unwrap();
        let ctx = ctx_for_test(td.path().to_path_buf()).await;
        let (plan, works) = chain([first, Blocked, Blocked]);
        ctx.store.plans().create(plan.clone()).await.unwrap();
        ctx.store.works().create_many(works.clone()).await.unwrap();
        let order = Guidance {
            start: RetryStart::Continue,
            text: "Go.".to_string(),
        };
        ctx.order_retry(&plan.id, &works[1].id, 0, order).await;
        let after = ctx.store.works().get(&works[1].id).await.unwrap();
        assert_eq!(after.attempt_count, attempts, "the phase before is {first}");
    }
}
