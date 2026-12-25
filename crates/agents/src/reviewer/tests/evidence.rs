//! `run_reviewer` over accepts whose evidence does not hold: the re-prompt,
//! the shared budget and the conversion.

use llm::MessageContent;

use super::*;

const NO_EVIDENCE: &str = r#"{"kind":"accept","summary":"LGTM"}"#;

/// Replays `replies` and keeps the last message of every call. Panics on a
/// call past the script.
struct RecordingLlm {
    replies: Mutex<std::collections::VecDeque<String>>,
    asked: Mutex<Vec<String>>,
}

impl RecordingLlm {
    fn new(replies: &[&str]) -> Self {
        Self {
            replies: Mutex::new(replies.iter().map(|r| r.to_string()).collect()),
            asked: Mutex::default(),
        }
    }
}

impl LlmClient for RecordingLlm {
    async fn complete_with_tool(
        &self,
        _system: &str,
        _user: &str,
        _tool: LlmToolSchema,
        _model: Option<&str>,
    ) -> Result<(ToolCall, Usage), LlmError> {
        panic!("RecordingLlm: complete_with_tool not used in Reviewer tests")
    }

    async fn complete_free(
        &self,
        _system: &str,
        messages: &[Message],
        _model: Option<&str>,
    ) -> Result<(String, Usage), LlmError> {
        if let Some(MessageContent::Text { text }) = messages.last().and_then(|m| m.content.first()) {
            self.asked.lock().unwrap().push(text.clone());
        }
        let reply = self.replies.lock().unwrap().pop_front();
        Ok((reply.expect("a call past the script"), Usage::default()))
    }
}

struct Outcome {
    result: Result<Verdict, ReviewerError>,
    asked: Vec<String>,
    reviews: Vec<Review>,
}

async fn review(work: &Work, bundle: &Bundle, repo: PathBuf, replies: &[&str], max_requeries: u32) -> Outcome {
    let config = ReviewerConfig {
        max_requeries,
        ..ReviewerConfig::default()
    };
    let deps = make_deps(RecordingLlm::new(replies), CollectingSink::default(), repo, config);
    let result = run_reviewer(bundle, work, &deps).await;
    assert!(
        deps.llm.replies.lock().unwrap().is_empty(),
        "every scripted reply is used"
    );
    Outcome {
        result,
        asked: deps.llm.asked.lock().unwrap().clone(),
        reviews: deps.store.reviews.lock().unwrap().clone(),
    }
}

#[tokio::test]
async fn a_bad_accept_followed_by_a_good_one_is_accepted() {
    let (_dir, repo, sha) = init_repo_with_commit();
    let work = sample_work();
    let bundle = triaged_bundle(work.id.clone(), Some(&sha), vec!["src.rs".to_string()]);
    let out = review(&work, &bundle, repo, &[NO_EVIDENCE, &accept("now cited")], 3).await;

    assert!(matches!(out.result, Ok(Verdict::Accept { .. })), "{:?}", out.result);
    assert_eq!(out.asked.len(), 2);
    assert!(
        out.asked[1].contains("criterion 1 has no evidence entry"),
        "{}",
        out.asked[1]
    );
    assert_eq!(out.reviews.len(), 1);
    assert_eq!(
        out.reviews[0].criteria[0].evidence.as_deref(),
        Some("run 1: cargo test")
    );
}

/// The re-prompt offers `change_requested`; taking it is the reviewer's own
/// verdict, not a conversion.
#[tokio::test]
async fn a_bad_accept_followed_by_change_requested_keeps_the_reviewers_reasons() {
    let (_dir, repo, sha) = init_repo_with_commit();
    let work = sample_work();
    let bundle = triaged_bundle(work.id.clone(), Some(&sha), vec!["src.rs".to_string()]);
    let changes = r#"{"kind":"change_requested","summary":"no run","reasons":[{"severity":"error","file":"src.rs","message":"own words"}]}"#;
    let out = review(&work, &bundle, repo, &[NO_EVIDENCE, changes], 3).await;
    match out.result.unwrap() {
        Verdict::ChangeRequested { reasons, .. } => assert_eq!(reasons[0].message, "own words"),
        other => panic!("expected ChangeRequested, got {other:?}"),
    }
}

#[tokio::test]
async fn a_bad_accept_followed_only_by_malformed_replies_converts() {
    let (_dir, repo, sha) = init_repo_with_commit();
    let work = sample_work();
    let bundle = triaged_bundle(work.id.clone(), Some(&sha), vec!["src.rs".to_string()]);
    let string_number = r#"{"kind":"accept","summary":"ok","evidence":[{"criterion":1,"sources":[{"run":"1"}]}]}"#;
    let out = review(&work, &bundle, repo, &[NO_EVIDENCE, string_number, "not json"], 2).await;

    match out.result.unwrap() {
        Verdict::ChangeRequested { reasons, .. } => assert!(reasons[0].message.contains("module exists")),
        other => panic!("expected ChangeRequested, got {other:?}"),
    }
    assert_eq!(out.reviews.len(), 1, "the retry has a Review to read");
    let hint = &out.asked[2];
    assert!(hint.contains(r#"invalid type: string "1", expected u32"#), "{hint}");
    assert!(hint.contains("accept needs `summary` and `evidence`"), "{hint}");
}

/// Malformed replies and bad accepts share one budget, in any order.
#[tokio::test]
async fn a_malformed_reply_followed_by_a_bad_accept_converts() {
    let (_dir, repo, sha) = init_repo_with_commit();
    let work = sample_work();
    let bundle = triaged_bundle(work.id.clone(), Some(&sha), vec!["src.rs".to_string()]);
    let out = review(&work, &bundle, repo, &["not json", NO_EVIDENCE], 1).await;
    assert!(
        matches!(out.result, Ok(Verdict::ChangeRequested { .. })),
        "{:?}",
        out.result
    );
}

#[tokio::test]
async fn a_work_without_criteria_is_accepted_whatever_it_cites() {
    let (_dir, repo, sha) = init_repo_with_commit();
    let mut work = sample_work();
    work.acceptance_criteria = AcceptanceCriteria::default();
    let bundle = triaged_bundle(work.id.clone(), Some(&sha), vec!["src.rs".to_string()]);
    for reply in [NO_EVIDENCE, &accept("cites criterion 1")] {
        let out = review(&work, &bundle, repo.clone(), &[reply], 0).await;
        assert!(matches!(out.result, Ok(Verdict::Accept { .. })), "{:?}", out.result);
    }
}

/// A no-op Bundle passes the same gate: its recorded runs are what it has.
#[tokio::test]
async fn a_noop_bundle_needs_evidence_too() {
    let (_dir, repo, _sha) = init_repo_with_commit();
    let work = sample_work();
    let mut bundle = triaged_bundle(work.id.clone(), None, vec!["README.md".to_string()]);
    bundle.recorded_runs.runs.clear();
    let out = review(&work, &bundle, repo, &[&accept("cites a run that is not there")], 0).await;
    match out.result.unwrap() {
        Verdict::ChangeRequested { reasons, .. } => assert_eq!(reasons[0].file, "README.md"),
        other => panic!("expected ChangeRequested, got {other:?}"),
    }
}

/// The script holds one reply, so a re-prompt would panic.
#[tokio::test]
async fn a_red_check_spends_no_reprompt() {
    let (_dir, repo, sha) = init_repo_with_commit();
    let work = sample_work();
    let bundle = triaged_bundle(work.id.clone(), Some(&sha), vec!["src.rs".to_string()]);
    let config = ReviewerConfig {
        check_commands: vec!["false".to_string()],
        ..ReviewerConfig::default()
    };
    let deps = make_checked_deps(
        RecordingLlm::new(&[NO_EVIDENCE]),
        CollectingSink::default(),
        repo.clone(),
        repo,
        config,
        real_check_runner(),
    );
    let verdict = run_reviewer(&bundle, &work, &deps).await.unwrap();
    assert_eq!(deps.llm.asked.lock().unwrap().len(), 1);
    match verdict {
        Verdict::ChangeRequested { reasons, .. } => {
            assert_eq!(reasons.len(), 1, "only the red check: {reasons:?}");
            assert_eq!(reasons[0].file, "false");
        }
        other => panic!("expected ChangeRequested, got {other:?}"),
    }
}
