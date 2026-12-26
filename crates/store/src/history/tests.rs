use domain::{Bundle, PlanId, Review, Verdict, Work};
use tempfile::TempDir;

use crate::{Store, WorkHistory};

fn review(bundle: &Bundle, round: u32, created_at: i64) -> Review {
    let verdict = Verdict::Reject {
        reason: "no".to_string(),
    };
    let mut review = Review::new(
        bundle.id.clone(),
        round,
        verdict,
        String::new(),
        Vec::new(),
        Vec::new(),
        String::new(),
    );
    review.created_at = created_at;
    review
}

#[tokio::test]
async fn the_history_of_a_work_has_only_its_own_reviews_and_the_works_of_its_plan() {
    let dir = TempDir::new().expect("tempdir");
    let store = Store::open(dir.path()).await.expect("open");
    let plan = PlanId::new();
    let work = Work::new(plan.clone(), "one".to_string());
    let sibling = Work::new(plan.clone(), "two".to_string());
    let stranger = Work::new(PlanId::new(), "three".to_string());
    for work in [&work, &sibling, &stranger] {
        store.works().create(work.clone()).await.expect("work");
    }
    let bundle = |work: &Work| Bundle::new(work.id.clone(), "loopr/b".to_string(), Vec::new());
    let (first, second, other) = (bundle(&work), bundle(&work), bundle(&sibling));
    for bundle in [&first, &second, &other] {
        store.bundles().create(bundle.clone()).await.expect("bundle");
    }
    let expected = [review(&first, 1, 1), review(&first, 2, 2), review(&second, 1, 3)];
    for review in [&expected[2], &expected[0], &review(&other, 1, 2), &expected[1]] {
        store.reviews().create(review.clone()).await.expect("review");
    }

    let ids = |reviews: &[Review]| reviews.iter().map(|r| r.id.clone()).collect::<Vec<_>>();
    let listed = store.list_reviews_by_work(&work.id).await.expect("reviews");
    assert_eq!(ids(&listed), ids(&expected), "the oldest first");

    let works = store.list_works_by_plan(&plan).await.expect("works");
    let mut found: Vec<_> = works.into_iter().map(|w| w.title).collect();
    found.sort();
    assert_eq!(found, ["one", "two"]);
}
