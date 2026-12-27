//! The proofs that the Work of a final audit has to make hold, as checks of its
//! review.

use std::sync::Arc;

use agents::proof::{FixProof, WithProofs};
use agents::{CheckRunner, ProductionCheckRunner, ReviewerError};
use domain::{AuditId, Bundle, Work};
use llm::LlmClient;

use super::DaemonContext;
use crate::daemon::git;

/// The name of a proof in the criteria of its Work and among the checks of the review.
/// `number` is that of the finding.
pub(crate) fn proof_name(audit: &AuditId, number: usize) -> String {
    format!("proof of finding {number} of audit {audit}")
}

impl<L: LlmClient + Send + Sync + 'static> DaemonContext<L> {
    /// The configured checks, and for a Work that repairs an audit its proofs too. The
    /// error is one of the environment: without them, such a Work must not be accepted.
    pub(super) async fn checks_of_review(
        &self,
        work: &Work,
        bundle: &Bundle,
    ) -> Result<Arc<dyn CheckRunner>, ReviewerError> {
        let output = self.check_output_dir(bundle);
        let configured = Arc::new(ProductionCheckRunner::new(self.router.clone(), output));
        let Some(id) = &work.fixes_audit else {
            return Ok(configured);
        };
        let unavailable = |detail: String| ReviewerError::CheckEnvironment {
            command: format!("the proofs of audit {id}"),
            detail,
        };
        let audit = self.store.audits().get(id).await;
        let audit = audit.map_err(|e| unavailable(format!("the audit could not be read: {e}")))?;
        let commit = match &bundle.head_commit {
            Some(commit) => commit.clone(),
            None => git::tip_of(&self.target, &bundle.branch_name)
                .await
                .map_err(|e| unavailable(e.to_string()))?,
        };
        let proofs = (1..).zip(&audit.findings).filter_map(|(number, finding)| {
            let proof = finding.proof.as_ref()?;
            let name = proof_name(id, number);
            // The criteria say what this Work has to repair. A finding that is dismissed
            // later stays in them.
            let is_asked_for = work.acceptance_criteria.iter().any(|c| c.text.contains(&name));
            is_asked_for.then(|| FixProof {
                name,
                start_command: proof.start_command.clone(),
                script: proof.script.clone(),
                overruled: finding.dismissed.clone(),
            })
        });
        Ok(Arc::new(WithProofs {
            configured,
            target: self.target.clone(),
            commit,
            audit: id.clone(),
            config: self.audit_config.proof_config(),
            proofs: proofs.collect(),
        }))
    }
}
