//! What a review reads about its Work besides the Bundle: the earlier reviews,
//! and the other Works of the Plan.

use domain::{PlanId, Review, Work, WorkId};

use crate::error::StoreError;

#[trait_variant::make(Send)]
pub trait WorkHistory: Send + Sync {
    /// Of all Bundles of the Work, the oldest first.
    async fn list_reviews_by_work(&self, work_id: &WorkId) -> Result<Vec<Review>, StoreError>;
    async fn list_works_by_plan(&self, plan_id: &PlanId) -> Result<Vec<Work>, StoreError>;
}

impl WorkHistory for crate::Store {
    async fn list_reviews_by_work(&self, work_id: &WorkId) -> Result<Vec<Review>, StoreError> {
        let mut reviews = Vec::new();
        for bundle in self.bundles().list_by_work_id(work_id).await? {
            reviews.extend(self.reviews().list_by_bundle(&bundle.id).await?);
        }
        reviews.sort_by_key(|review| (review.created_at, review.round));
        Ok(reviews)
    }

    async fn list_works_by_plan(&self, plan_id: &PlanId) -> Result<Vec<Work>, StoreError> {
        self.works().list_by_parent_id(plan_id).await
    }
}

impl<B: WorkHistory + ?Sized> WorkHistory for &B {
    async fn list_reviews_by_work(&self, work_id: &WorkId) -> Result<Vec<Review>, StoreError> {
        (**self).list_reviews_by_work(work_id).await
    }

    async fn list_works_by_plan(&self, plan_id: &PlanId) -> Result<Vec<Work>, StoreError> {
        (**self).list_works_by_plan(plan_id).await
    }
}

#[cfg(test)]
mod tests;
