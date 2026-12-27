//! `AuditsStore`: typed accessor for `Audit` records, one per round of a Plan's
//! final audit. The runner of the Plan writes them, one at a time.

use std::str::FromStr;

use taskstore_async::{AsyncStore, Filter, FilterOp, IndexValue};
use tokio::sync::Mutex;
use tracing::instrument;

use domain::{Audit, AuditId, PlanId};

use crate::error::StoreError;

pub struct AuditsStore<'a> {
    inner: &'a AsyncStore,
    write_lock: &'a Mutex<()>,
}

impl<'a> AuditsStore<'a> {
    pub(crate) fn new(inner: &'a AsyncStore, write_lock: &'a Mutex<()>) -> Self {
        Self { inner, write_lock }
    }

    /// Persist a new Audit. `AlreadyExists` when its id is taken, or when the
    /// Plan has an audit of that round.
    #[instrument(
        name = "audits.create",
        level = "debug",
        skip_all,
        fields(record_kind = "audit", record_id = %audit.id, plan_id = %audit.plan_id, round = audit.round, op = "create"),
        ret,
        err,
    )]
    pub async fn create(&self, audit: Audit) -> Result<AuditId, StoreError> {
        let _guard = self.write_lock.lock().await;
        let id_str = audit.id.as_ref().to_string();
        let taken = self.inner.get::<Audit>(&id_str).await?.is_some();
        let same_round = self
            .list_by_plan_id(&audit.plan_id)
            .await?
            .into_iter()
            .find(|a| a.round == audit.round);
        if taken || same_round.is_some() {
            return Err(StoreError::AlreadyExists {
                collection: "audits",
                id: same_round.map_or(id_str, |a| a.id.to_string()),
            });
        }
        let returned = self.inner.create(audit).await?;
        Ok(AuditId::from_str(&returned).expect("AuditId::from_str is Infallible"))
    }

    /// Fetch an Audit by id. Missing id yields `StoreError::RecordNotFound`.
    #[instrument(
        name = "audits.get",
        level = "debug",
        skip_all,
        fields(record_kind = "audit", record_id = %id, op = "get"),
        err,
    )]
    pub async fn get(&self, id: &AuditId) -> Result<Audit, StoreError> {
        self.inner
            .get::<Audit>(id.as_ref())
            .await?
            .ok_or_else(|| StoreError::RecordNotFound {
                collection: "audits",
                id: id.to_string(),
            })
    }

    /// Every audit of the Plan, the first round first.
    #[instrument(
        name = "audits.list_by_plan_id",
        level = "debug",
        skip_all,
        fields(record_kind = "audit", plan_id = %plan_id, op = "list_by_plan_id", count = tracing::field::Empty),
        err,
    )]
    pub async fn list_by_plan_id(&self, plan_id: &PlanId) -> Result<Vec<Audit>, StoreError> {
        let filter = Filter {
            field: "plan_id".to_string(),
            op: FilterOp::Eq,
            value: IndexValue::String(plan_id.to_string()),
        };
        let mut audits = self.inner.list::<Audit>(&[filter]).await?;
        audits.sort_by_key(|a| a.round);
        tracing::Span::current().record("count", audits.len());
        Ok(audits)
    }

    /// Persist a change of an Audit, with the same version check as
    /// `PlansStore::update`. Returns the new `updated_at`.
    #[instrument(
        name = "audits.update",
        level = "debug",
        skip_all,
        fields(record_kind = "audit", record_id = %audit.id, expected_updated_at, op = "update"),
        ret,
        err,
    )]
    pub async fn update(&self, mut audit: Audit, expected_updated_at: i64) -> Result<i64, StoreError> {
        let _guard = self.write_lock.lock().await;
        let current = self.get(&audit.id).await?;
        if current.updated_at != expected_updated_at {
            return Err(StoreError::Stale {
                expected: expected_updated_at,
                actual: current.updated_at,
            });
        }
        audit.updated_at = std::cmp::max(domain::now_millis(), current.updated_at + 1);
        let persisted = audit.updated_at;
        self.inner.update(audit).await?;
        Ok(persisted)
    }
}
