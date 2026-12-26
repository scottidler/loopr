//! Whether the Plan is still the Director's to work on.

use domain::{PlanId, PlanStatus};
use tracing::info;

use super::{DirectorError, DirectorStore};

/// The operator can stall or end a Plan at any time, so the Director reads its
/// status before each pass, and again before it carries out a reply. A Plan
/// that cannot be read is an error: nothing is carried out on it.
pub(super) async fn plan_is_active<S: DirectorStore>(plan_id: &PlanId, store: &S) -> Result<bool, DirectorError> {
    let status = store.get_plan(plan_id).await?.status;
    if status != PlanStatus::Active {
        info!(plan_id = %plan_id, %status, "director: the Plan is not active; carrying out nothing");
    }
    Ok(status == PlanStatus::Active)
}
