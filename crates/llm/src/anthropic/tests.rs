use super::*;

#[test]
fn scaled_timeout_grows_with_max_tokens() {
    // BASE (60) + max_tokens / 40.
    assert_eq!(scaled_timeout_secs(0), 60);
    assert_eq!(scaled_timeout_secs(1024), 60 + 25);
    assert_eq!(scaled_timeout_secs(8192), 60 + 204);
    // Monotonic: a larger token budget never shrinks the ceiling.
    assert!(scaled_timeout_secs(16384) > scaled_timeout_secs(8192));
}

#[test]
fn the_default_max_tokens_gives_860s_of_silence_and_1720s_for_a_call() {
    let max_tokens = LlmConfig::default().max_tokens;
    assert_eq!(
        time_limits(max_tokens),
        (Duration::from_secs(860), Duration::from_secs(1720))
    );
}

#[test]
fn classify_status_typed_reasons() {
    let r = |c: u16, ra: Option<u64>| classify_status(c, "body".to_string(), ra);
    assert!(matches!(
        r(429, Some(5)),
        LlmError::Retryable {
            reason: RetryableReason::RateLimited { retry_after: Some(5) }
        }
    ));
    assert!(matches!(
        r(529, None),
        LlmError::Retryable {
            reason: RetryableReason::Overloaded
        }
    ));
    assert!(matches!(
        r(503, None),
        LlmError::Retryable {
            reason: RetryableReason::ServerError { status: 503 }
        }
    ));
    assert!(matches!(
        r(401, None),
        LlmError::Fatal {
            reason: FatalReason::Auth(_)
        }
    ));
    assert!(matches!(
        r(400, None),
        LlmError::Fatal {
            reason: FatalReason::BadRequest(_)
        }
    ));
}

#[test]
fn two_different_calls_of_the_tool_in_one_reply_are_no_answer() {
    let call = |name: &str, answer: &str| json!({ "type": "tool_use", "name": name, "input": { "answer": answer } });
    let read = |calls: &[Value]| {
        let response = json!({ "content": calls, "stop_reason": "tool_use", "usage": { "output_tokens": 7 } });
        extract_tool_call(&response, "answer", 100)
    };
    let (once, _) = read(&[call("other", "yes"), call("answer", "no"), call("answer", "no")]).unwrap();
    assert_eq!(
        (once.tool_name.as_str(), &once.input["answer"]),
        ("answer", &json!("no"))
    );
    let twice = read(&[call("answer", "no"), call("answer", "yes")]).unwrap_err();
    assert!(twice.to_string().contains("more than once"), "{twice}");
    assert_eq!(twice.billed_usage().unwrap().output_tokens, 7, "it is paid for");
}
