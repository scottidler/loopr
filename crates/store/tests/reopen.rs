//! The SQLite file is a cache: everything is found again from the JSONL files alone.

#![allow(clippy::unwrap_used)]

use tempfile::TempDir;

use domain::{Audit, Bundle, CheckRun, OperatorNote, Plan, Review, Role, Tick, Verdict, Work};
use store::{Store, TASKSTORE_SUBPATH};

#[tokio::test]
async fn every_record_is_found_by_its_parent_after_the_cache_was_deleted() {
    let dir = TempDir::new().unwrap();
    let store = Store::open(dir.path()).await.unwrap();
    let plan = Plan::new("p".to_string());
    let work = Work::new(plan.id.clone(), "w".to_string());
    let bundle = Bundle::new(work.id.clone(), "b".to_string(), Vec::new());
    let commit = || "c1".to_string();
    let verdict = Verdict::Accept {
        summary: "ok".to_string(),
        evidence: Vec::new(),
    };
    let review = Review::new(
        bundle.id.clone(),
        1,
        verdict,
        "ok".to_string(),
        Vec::new(),
        Vec::new(),
        "m".to_string(),
    );
    let check = CheckRun::new(
        bundle.id.clone(),
        work.id.clone(),
        "true".to_string(),
        0,
        "d".to_string(),
        String::new(),
        Role::Reviewer,
        1,
    );
    let tick = Tick::new(
        plan.id.clone(),
        vec![bundle.id.clone()],
        "b".to_string(),
        commit(),
        vec![commit()],
    );
    let note = OperatorNote::new(plan.id.clone(), "me".to_string(), "n".to_string());
    store.plans().create(plan.clone()).await.unwrap();
    store.works().create(work.clone()).await.unwrap();
    store.bundles().create(bundle.clone()).await.unwrap();
    store.reviews().create(review).await.unwrap();
    store.check_runs().create(check).await.unwrap();
    store.ticks().create(tick.unwrap()).await.unwrap();
    store
        .audits()
        .create(Audit::new(plan.id.clone(), 1, None, commit()))
        .await
        .unwrap();
    store.notes().create(note).await.unwrap();
    store.close().await.unwrap();

    for file in std::fs::read_dir(dir.path().join(TASKSTORE_SUBPATH)).unwrap() {
        let path = file.unwrap().path();
        if path.file_name().unwrap().to_string_lossy().starts_with("taskstore.db") {
            std::fs::remove_file(path).unwrap();
        }
    }

    let store = Store::open(dir.path()).await.unwrap();
    let found = [
        ("works", store.works().list_by_parent_id(&plan.id).await.unwrap().len()),
        (
            "bundles",
            store.bundles().list_by_work_id(&work.id).await.unwrap().len(),
        ),
        (
            "reviews",
            store.reviews().list_by_bundle(&bundle.id).await.unwrap().len(),
        ),
        (
            "checks",
            store.check_runs().list_by_bundle(&bundle.id).await.unwrap().len(),
        ),
        ("ticks", store.ticks().list_by_plan_id(&plan.id).await.unwrap().len()),
        ("audits", store.audits().list_by_plan_id(&plan.id).await.unwrap().len()),
        ("notes", store.notes().list_by_plan(&plan.id).await.unwrap().len()),
    ];
    store.close().await.unwrap();
    let lost: Vec<_> = found.iter().filter(|(_, count)| *count != 1).collect();
    assert!(lost.is_empty(), "{lost:?}");
}
