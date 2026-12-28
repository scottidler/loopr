use super::*;

/// Two failures are compared by it, so an id must not get into it.
#[test]
fn the_kind_of_an_error_is_the_same_for_every_bundle() {
    let moved = |bundle_id: &str| IntegrationError::BranchMoved {
        bundle_id: bundle_id.to_string(),
        branch: format!("loopr/wk-{bundle_id}-1"),
        reviewed: "a".to_string(),
        found: "b".to_string(),
    };
    assert_ne!(moved("bd-1").to_string(), moved("bd-2").to_string());
    assert_eq!(moved("bd-1").kind(), moved("bd-2").kind());
    let dirty = IntegrationError::DirtyWorkingTree {
        branch: "main".to_string(),
    };
    assert_eq!(
        (moved("bd-1").kind(), dirty.kind()),
        ("branch-moved", "dirty-working-tree")
    );
    let red = IntegrationError::ValidationFailed {
        command: "make".to_string(),
        exit_code: Some(1),
        log: String::new(),
    };
    assert_eq!(red.kind(), VALIDATION_FAILED);
}

/// `domain` knows these kinds by their names alone.
#[test]
fn what_is_not_the_fault_of_a_bundle_gives_no_repair_up() {
    let about_the_attempt = |error: IntegrationError| {
        let cause = domain::FailureCause::IntegrationFailed {
            kind: Some(error.kind().to_string()),
            validated: None,
        };
        cause.is_about_the_attempt()
    };
    let stale = store::BundleUpdateError::Stale { expected: 1, actual: 2 };
    let id = "bd-1".to_string();
    let missing = StoreError::RecordNotFound {
        collection: "bundles",
        id: id.clone(),
    };
    for error in [
        IntegrationError::DirtyWorkingTree {
            branch: "main".to_string(),
        },
        IntegrationError::Git("no space".to_string()),
        IntegrationError::Io(std::io::Error::other("no space")),
        IntegrationError::Store(missing),
        IntegrationError::Update(stale),
    ] {
        assert!(!about_the_attempt(error));
    }
    let empty = IntegrationError::EmptyBranch {
        bundle_id: id.clone(),
        branch: "b".to_string(),
    };
    assert!(about_the_attempt(empty));
}
