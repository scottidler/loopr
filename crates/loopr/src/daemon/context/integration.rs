//! `DaemonContext::spawn_integrator_for_bundle`, extracted from
//! `context.rs` so that file stays under the per-file line limit (the
//! same rationale as `spawner.rs` next door). This is an inherent-impl
//! method on `DaemonContext`; Rust allows the impl block to live in a
//! child module of the one that defines the type.

use std::path::Path;
use std::sync::Arc;

use domain::{Bundle, FailureCause, PlanId, Role};
use integrator::{IntegrationError, integrate};
use llm::LlmClient;
use store::BundleUpdateError;
use tracing::{debug, error, info, instrument, warn};
use worktree::for_a_shell;

use super::{DaemonContext, Failure, INTEGRATOR_BACKOFF, ScopedIdGuard};

impl<L: LlmClient + Send + Sync + 'static> DaemonContext<L> {
    /// Integrate an Accepted Bundle onto the Plan's integration branch
    /// and produce a Tick. Retries on transient errors with the
    /// `INTEGRATOR_BACKOFF` schedule, capped at 5 attempts total.
    ///
    /// Integrator doc contract: a Bundle at `Integrating` on `integrate`
    /// return is NOT a terminal failure; the daemon re-enqueues it.
    /// This method honors that by treating `Update(Stale)` and `Store`
    /// errors as retryable, and any other IntegrationError variant as
    /// terminal (no retry; the attempt ends, see `attempt.rs`). Two of these
    /// do not end the attempt: `NotCurrentAttempt`, and `RecordsInGit`, which
    /// stalls the Plan.
    ///
    /// Shutdown-aware: shutdown_notify cuts the backoff sleep so a Ctrl-C
    /// during a retry does not block the daemon for 12.6s.
    #[instrument(
        name = "daemon.spawn_integrator_for_bundle",
        level = "info",
        skip_all,
        fields(bundle_id = %bundle.id, work_id = %bundle.work_id, session_id = %self.session_id),
    )]
    pub async fn spawn_integrator_for_bundle(self: Arc<Self>, mut bundle: Bundle) {
        // Phase 2 sidecar-map insert; mirrors the implementer/reviewer wrappers.
        let _id_guard = ScopedIdGuard::new(Arc::clone(&self.integrator_bundle_ids), bundle.id.clone());

        if self.shutting_down.load(std::sync::atomic::Ordering::Relaxed) {
            debug!("shutdown in progress; skipping integrator spawn");
            return;
        }

        // Load Work + Plan. Both failures are non-retryable (records
        // fundamentally missing), so we log and return.
        let mut work = match self.store.works().get(&bundle.work_id).await {
            Ok(w) => w,
            Err(e) => {
                error!(error = %e, "work lookup failed during integrate; skipping");
                return;
            }
        };
        let plan = match self.store.plans().get(&work.parent_id).await {
            Ok(p) => p,
            Err(e) => {
                error!(error = %e, "plan lookup failed during integrate; skipping");
                return;
            }
        };

        let deps = self.integrator_deps();

        // Retry loop with circuit breaker. `attempt` is 0-indexed into
        // INTEGRATOR_BACKOFF; each iteration either integrates or sleeps
        // the corresponding backoff then tries again.
        let outcome: Result<domain::Tick, IntegrationError> = 'retry: {
            for (attempt, &backoff) in INTEGRATOR_BACKOFF.iter().enumerate() {
                let integration = self.start_integration_try(&work, &bundle, attempt as u32 + 1);
                // Boxed for the same reason as `run_implementer`.
                let result = llm::catch_panic(Box::pin(integrate(std::slice::from_ref(&bundle), &plan, &deps))).await;
                match self.end_integration_try(integration, &bundle, result).await {
                    Ok(tick) => break 'retry Ok(tick),
                    Err(IntegrationError::Update(BundleUpdateError::Stale { .. }))
                    | Err(IntegrationError::Store(_))
                        if attempt + 1 < INTEGRATOR_BACKOFF.len() =>
                    {
                        warn!(
                            attempt = attempt + 1,
                            total_attempts = INTEGRATOR_BACKOFF.len(),
                            backoff_ms = backoff.as_millis(),
                            "integrator retryable error; backing off"
                        );
                        // Respect shutdown during backoff; select against
                        // the notify waker so a SIGTERM does not block.
                        tokio::select! {
                            _ = tokio::time::sleep(backoff) => {}
                            _ = self.shutdown_notify.notified() => {
                                warn!("shutdown during integrator backoff; abandoning retry");
                                return;
                            }
                        }
                        // The failed try may have written the Bundle. With the
                        // old version, every later try would be stale.
                        match self.store.bundles().get(&bundle.id).await {
                            Ok(current) => bundle = current,
                            Err(e) => warn!(error = %e, "the Bundle could not be read again"),
                        }
                    }
                    Err(e) => break 'retry Err(e),
                }
            }
            // Fell off the end of the schedule with all attempts retryable.
            // Circuit-break.
            Err(IntegrationError::Git(
                "integrator circuit breaker tripped: 5 retryable-error attempts exhausted".into(),
            ))
        };

        match outcome {
            Ok(tick) => {
                info!(tick_id = %tick.id, sha = %tick.sha, "integration succeeded");
                self.count_tick();
                self.finish_merged_work(&mut work).await;
            }
            // The Work belongs to another attempt, or to none.
            Err(e @ IntegrationError::NotCurrentAttempt { .. }) => {
                warn!(error = %e, "the integrator refused an old Bundle");
                self.refuse_bundle(&bundle.id).await;
            }
            // Nothing is wrong with the attempt, and no order of the Director
            // can help. The Bundle stays as it is or is `Integrating`, and the
            // revival brings it again.
            Err(e @ IntegrationError::RecordsInGit { .. }) => {
                let reason = why_it_stalls(&e, &work.parent_id, &self.target);
                self.stall_plan(&work.parent_id, reason).await;
            }
            Err(e) => {
                error!(error = %e, "the integration failed; the attempt ends");
                let runs = self.store.check_runs().list_by_bundle(&bundle.id).await;
                let cause = FailureCause::IntegrationFailed {
                    kind: Some(e.kind().to_string()),
                    validated: runs.ok().map(|r| r.iter().any(|r| r.executor == Role::Integrator)),
                };
                // Before the Work goes Blocked: the retry reads it.
                self.record_integration_failure(&bundle.id, &e.to_string(), &cause)
                    .await;
                let failure = Failure::new(cause, format!("the integration failed: {e}"));
                self.fail_attempt(&mut work, failure).await;
            }
        }
    }
}

/// The error, and how the Plan goes on when it can.
fn why_it_stalls(error: &IntegrationError, plan_id: &PlanId, target: &Path) -> String {
    match error {
        IntegrationError::RecordsInGit { found, .. } if found.place.can_be_untracked() => {
            let target = for_a_shell(&target.display().to_string());
            format!("{error}\nThen let the Plan go on:\n    loopr -C {target} plan override {plan_id} --to active")
        }
        _ => error.to_string(),
    }
}
