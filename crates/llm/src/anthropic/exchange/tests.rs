use super::*;

#[test]
fn parse_retry_after_reads_integer_seconds() {
    let mut h = HeaderMap::new();
    h.insert("retry-after", HeaderValue::from_static("30"));
    assert_eq!(parse_retry_after(&h), Some(30));
}

#[test]
fn parse_retry_after_absent_or_garbage_is_none() {
    let empty = HeaderMap::new();
    assert_eq!(parse_retry_after(&empty), None);
    let mut h = HeaderMap::new();
    h.insert("retry-after", HeaderValue::from_static("soon"));
    assert_eq!(parse_retry_after(&h), None);
}

#[test]
fn request_id_prefers_request_id_then_x_request_id() {
    let mut h = HeaderMap::new();
    h.insert("x-request-id", HeaderValue::from_static("xreq-1"));
    assert_eq!(request_id_header(&h).as_deref(), Some("xreq-1"));
    h.insert("request-id", HeaderValue::from_static("req-1"));
    assert_eq!(request_id_header(&h).as_deref(), Some("req-1"));
}

#[test]
fn body_that_is_not_json_is_kept_as_text() {
    assert_eq!(json_or_text(b"{\"a\": 1}"), json!({ "a": 1 }));
    assert_eq!(json_or_text(b"<html>"), json!("<html>"));
}
