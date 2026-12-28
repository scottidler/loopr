//! Verdicts that were cut off at the output limit, or refused.

use super::*;
use crate::reply::script::Script;

async fn review(llm: Script) -> (Result<Verdict, ReviewerError>, Script) {
    let (_dir, repo, sha) = init_repo_with_commit();
    let work = sample_work();
    let bundle = triaged_bundle(work.id.clone(), Some(&sha), vec!["src.rs".to_string()]);
    let config = ReviewerConfig {
        max_requeries: 1,
        ..ReviewerConfig::default()
    };
    let deps = make_deps(llm, CollectingSink::default(), repo, config);
    let result = run_reviewer(&bundle, &work, &deps).await;
    (result, deps.llm)
}

#[tokio::test]
async fn cut_off_reply_makes_the_reviewer_ask_again() {
    // Complete, so that only the cut-off speaks against it.
    let (result, llm) = review(Script::default().cut(&accept("cut")).whole(&accept("whole"))).await;
    match result.unwrap() {
        Verdict::Accept { summary, .. } => assert_eq!(summary, "whole"),
        other => panic!("expected Accept, got {other:?}"),
    }
    let asked = llm.asked(2);
    assert_eq!(asked.len(), 1);
    let request = asked[0].1.strip_prefix(&llm.last_asked(1)).unwrap();
    assert!(
        request.contains("cut off at the limit of 20000 output tokens"),
        "{request}"
    );
}

#[tokio::test]
async fn cut_off_reply_uses_up_the_requeries_of_the_reviewer() {
    let (result, llm) = review(Script::default().cut("{").cut("{")).await;
    match result.unwrap_err() {
        ReviewerError::EscalationNeeded(reason) => assert!(reason.contains("cut off"), "{reason}"),
        other => panic!("expected EscalationNeeded, got {other:?}"),
    }
    assert_eq!(llm.calls(), 2);
}

#[tokio::test]
async fn a_refused_verdict_fails_the_review_with_the_reason_and_is_not_asked_again() {
    let (result, llm) = review(Script::default().refused()).await;
    let error = result.unwrap_err();
    assert!(matches!(error, ReviewerError::Llm(_)), "{error:?}");
    assert!(error.to_string().contains("the model refused to answer"), "{error}");
    assert_eq!(llm.calls(), 1);
}
