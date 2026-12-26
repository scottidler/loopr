use super::*;

#[test]
fn truncated_never_prints_the_reply() {
    let err = LlmError::Truncated {
        text: "half an act".to_string(),
        limit: 20_000,
        usage: Usage {
            output_tokens: 20_000,
            ..Usage::default()
        },
    };
    assert_eq!(
        err.to_string(),
        "the reply was cut off at the limit of 20000 output tokens"
    );
    for printed in [format!("{err:?}"), format!("{err:#?}")] {
        assert!(!printed.contains("half"), "{printed}");
        assert!(printed.contains("limit: 20000"), "{printed}");
    }
    assert_eq!(err.billed_usage().map(|u| u.output_tokens), Some(20_000));
}
