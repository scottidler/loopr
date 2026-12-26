#![allow(clippy::unwrap_used)]

use super::*;

/// Every way a Bundle can end gives a cause, also when the crash came before the
/// reason was written.
#[test]
fn the_cause_of_a_repaired_work_comes_from_the_records() {
    let bundle = |status, verification: &str, reason: Option<FailureReason>| {
        let mut bundle = Bundle::new(WorkId::new(), "loopr/wk-wk-abcde-1".to_string(), Vec::new());
        bundle.status = status;
        bundle.verification = verification.to_string();
        bundle.failure_reason = reason;
        bundle
    };
    let failed_run = |b: &Bundle| {
        CheckRun::new(
            b.id.clone(),
            b.work_id.clone(),
            "make".to_string(),
            2,
            String::new(),
            String::new(),
            Role::Integrator,
            1,
        )
    };

    let rejected = bundle(BundleStatus::Rejected, "Rejected: no", None);
    let expected = (FailureReason::ReviewerRejection, "Rejected: no".to_string());
    assert_eq!(cause_of(&rejected, &[]), expected);
    let silent = bundle(BundleStatus::Rejected, "", None);
    assert!(cause_of(&silent, &[]).1.contains("no reason is recorded"));

    let failed = bundle(BundleStatus::IntegrationFailed, "Reviewer approved: fine", None);
    assert_eq!(
        cause_of(&failed, &[]).1,
        "the Bundle is integrationfailed, and no reason is recorded"
    );
    let detail = cause_of(&failed, &[failed_run(&failed)]).1;
    assert!(detail.contains("`make` exited 2"), "{detail}");

    let told = FailureReason::Other("a conflict".to_string());
    let superseded = bundle(BundleStatus::Superseded, "", Some(told.clone()));
    assert_eq!(cause_of(&superseded, &[]), (told, "a conflict".to_string()));
}
