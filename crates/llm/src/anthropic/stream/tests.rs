#![allow(clippy::unwrap_used)]

use super::*;

const START: &str = r#"data: {"type":"message_start","message":{"content":[],"usage":{"output_tokens":1}}}"#;

fn read(lines: &[&str]) -> Result<StreamedReply, LlmError> {
    let mut reply = StreamedReply::default();
    reply.push(lines.join("\n").as_bytes(), None)?;
    reply.push(b"\n\n", None)?;
    Ok(reply)
}

#[test]
fn event_may_have_windows_line_ends_comments_and_several_data_lines() {
    let reply = read(&[
        "event: message_start\r",
        r#"data: {"type":"message_start","#,
        r#"data:"message":{"role":"assistant"}}"#,
        "\r",
        ": a comment\r",
        "\r",
        r#"data: {"type":"message_stop"}"#,
    ])
    .unwrap();
    assert!(reply.is_finished());
    assert_eq!(reply.into_body(), Some(json!({ "role": "assistant", "content": [] })));
}

#[test]
fn event_of_an_unknown_type_is_skipped() {
    let reply = read(&[START, "", r#"data: {"type":"brand_new","index":4}"#]).unwrap();
    assert!(!reply.is_finished());
    assert!(reply.into_body().is_some());
}

#[test]
fn events_that_make_no_sense_are_retryable() {
    for lines in [
        vec!["data: {half an ev"],
        vec![r#"data: {"type":"message_start"}"#],
        vec![r#"data: {"type":"message_delta","delta":{}}"#],
        vec![r#"data: {"type":"message_stop"}"#],
        vec![
            START,
            "",
            r#"data: {"type":"content_block_delta","index":0,"delta":{}}"#,
        ],
    ] {
        let err = read(&lines).unwrap_err();
        assert!(matches!(err, LlmError::Retryable { .. }), "{lines:?}: {err:?}");
    }
}

#[test]
fn rate_limit_event_takes_the_wait_from_the_header() {
    let mut reply = StreamedReply::default();
    let event = b"data: {\"type\":\"error\",\"error\":{\"type\":\"rate_limit_error\"}}\n\n";
    let err = reply.push(event, Some(30)).unwrap_err();
    assert!(
        matches!(
            err,
            LlmError::Retryable {
                reason: RetryableReason::RateLimited { retry_after: Some(30) }
            }
        ),
        "{err:?}"
    );
    assert_eq!(reply.into_body(), None);
}
