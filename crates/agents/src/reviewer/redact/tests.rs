use super::*;

#[test]
fn redact_replaces_lines_matching_pattern() {
    let text = "alpha\nfoo .env bar\nbeta\ncreds = baz\n";
    let patterns = vec![".env".to_string(), "creds".to_string()];
    let out = redact_paths(text, &patterns);
    assert_eq!(out, "alpha\n[redacted: pattern=.env]\nbeta\n[redacted: pattern=creds]");
}

#[test]
fn redact_with_empty_patterns_is_identity() {
    let text = "anything goes here";
    let out = redact_paths(text, &[]);
    assert_eq!(out, text);
}
