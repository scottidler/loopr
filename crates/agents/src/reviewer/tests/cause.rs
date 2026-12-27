//! Every way in which a review ends without a verdict has its cause.

use std::path::PathBuf;

use domain::FailureCause;
use store::{BundleUpdateError, StoreError};

use crate::reviewer::breaks::BreaksError;
use crate::reviewer::*;

fn breaks(error: BreaksError) -> FailureCause {
    ReviewerError::from(error).cause()
}

#[test]
fn every_end_of_a_review_has_its_cause() {
    let text = |s: &str| s.to_string();
    let io = || std::io::Error::other("disk");
    let store = || FailureCause::environment("the store");
    let cases = [
        (
            ReviewerError::Mismatch(text("a"), text("b")),
            FailureCause::ReviewerGaveUp,
        ),
        (
            ReviewerError::EscalationNeeded(text("no JSON")),
            FailureCause::ReviewerGaveUp,
        ),
        (ReviewerError::Transition(text("no")), FailureCause::ReviewerGaveUp),
        (
            llm::LlmError::Fatal {
                reason: llm::FatalReason::BadRequest(text("no")),
            }
            .into(),
            FailureCause::LlmError,
        ),
        (
            context::ContextError::Assembly(text("no")).into(),
            FailureCause::environment("the prompt of the reviewer"),
        ),
        (ReviewerError::Git(text("no")), FailureCause::GitError),
        (io().into(), FailureCause::environment("the files of the checkout")),
        (
            ReviewerError::CheckEnvironment {
                command: text("cargo test"),
                detail: text("not found"),
            },
            FailureCause::environment("cargo test"),
        ),
        (BundleUpdateError::Update(text("disk full")).into(), store()),
        (ReviewerError::CheckPersist(text("disk full")), store()),
        (ReviewerError::ReviewPersist(text("disk full")), store()),
        (ReviewerError::History(StoreError::Io(text("disk"))), store()),
    ];
    for (error, cause) in cases {
        assert_eq!(error.cause(), cause, "{error}");
    }
}

/// Two attempts that fail over the same thing have equal causes, although the
/// commits and the paths of their checkouts differ.
#[test]
fn a_checkout_that_cannot_be_trusted_is_the_environment() {
    let wrong_head = |found: &str| BreaksError::WrongHead {
        expected: "abc".to_string(),
        found: found.to_string(),
    };
    assert_eq!(breaks(wrong_head("one")), breaks(wrong_head("two")));
    let leftover = |n: u32| BreaksError::Leftover(PathBuf::from(format!("/wk-1-{n}/loopr-break.json")));
    assert_eq!(breaks(leftover(1)), breaks(leftover(2)));
    let changed = |file: &str| BreaksError::FilesChanged(vec![file.to_string()]);
    assert_eq!(
        breaks(changed("Cargo.lock")),
        FailureCause::environment("the breaks: the checks change Cargo.lock")
    );
    assert_ne!(breaks(changed("Cargo.lock")), breaks(changed("a.snap")));
    assert_ne!(breaks(wrong_head("one")), breaks(leftover(1)));
}
