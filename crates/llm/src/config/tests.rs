#![allow(clippy::unwrap_used)]

use super::*;

#[test]
fn default_values() {
    let cfg = LlmConfig::default();
    assert_eq!(cfg.model, "claude-sonnet-5-6");
    assert_eq!(cfg.max_tokens, 20_000);
    assert_eq!(cfg.api_key_env, "ANTHROPIC_API_KEY");
    assert_eq!(cfg.api_base_url, "https://api.anthropic.com");
}

#[test]
fn kebab_case_wire_form_roundtrips() {
    let yaml = "\
model: claude-sonnet-4-6
max-tokens: 8192
api-key-env: ANTHROPIC_API_KEY
api-base-url: https://api.anthropic.com
";
    let cfg: LlmConfig = serde_yaml::from_str(yaml).unwrap();
    assert_eq!(cfg.model, "claude-sonnet-4-6");
    assert_eq!(cfg.max_tokens, 8192);
    assert_eq!(cfg.api_key_env, "ANTHROPIC_API_KEY");
    assert_eq!(cfg.api_base_url, "https://api.anthropic.com");

    let written = serde_yaml::to_string(&cfg).unwrap();
    assert!(
        written.contains("max-tokens:"),
        "expected kebab-case on disk: {written}"
    );
    assert!(
        written.contains("api-key-env:"),
        "expected kebab-case on disk: {written}"
    );
    assert!(
        written.contains("api-base-url:"),
        "expected kebab-case on disk: {written}"
    );
}

#[test]
fn deny_unknown_fields_rejects_typo() {
    let yaml = "\
model: claude-sonnet-4-6
max-tokens: 8192
api-key-env: ANTHROPIC_API_KEY
api-base-url: https://api.anthropic.com
max-token: 1
";
    let err = serde_yaml::from_str::<LlmConfig>(yaml).unwrap_err();
    let msg = err.to_string();
    assert!(
        msg.contains("unknown field") || msg.contains("max-token"),
        "expected unknown-field rejection: {msg}"
    );
}

#[test]
fn missing_fields_take_their_defaults() {
    let cfg: LlmConfig = serde_yaml::from_str("max-tokens: 1000\n").unwrap();
    assert_eq!(cfg.max_tokens, 1000);
    assert_eq!(cfg.model, LlmConfig::default().model);
    assert_eq!(cfg.api_key_env, LlmConfig::default().api_key_env);
    assert_eq!(cfg.api_base_url, LlmConfig::default().api_base_url);
}

#[test]
fn max_tokens_is_valid_from_1_to_the_limit() {
    let with = |max_tokens| LlmConfig {
        max_tokens,
        ..LlmConfig::default()
    };
    for max_tokens in [1, 20_000, MAX_REPLY_TOKENS] {
        assert_eq!(with(max_tokens).validate(), Ok(()));
    }
    for (max_tokens, why) in [(0, "at least 1"), (MAX_REPLY_TOKENS + 1, "longer reply")] {
        let err = with(max_tokens).validate().unwrap_err();
        assert!(err.contains("llm.max-tokens") && err.contains(why), "{err}");
    }
}

#[test]
fn the_error_of_a_too_high_max_tokens_names_haiku_4_5_and_no_default_tier() {
    let config = LlmConfig {
        max_tokens: MAX_REPLY_TOKENS + 1,
        ..LlmConfig::default()
    };
    let err = config.validate().unwrap_err();
    assert!(err.contains("Haiku 4.5 cannot write a longer reply"), "{err}");
    assert!(!err.contains("lightweight"), "{err}");
}

#[test]
fn yaml_with_a_temperature_is_refused() {
    let err = serde_yaml::from_str::<LlmConfig>("temperature: 0.3\n").unwrap_err();
    assert!(err.to_string().contains("unknown field `temperature`"), "{err}");
}

#[test]
fn local_api_base_url_roundtrips() {
    let yaml = "\
model: claude-sonnet-4-6
max-tokens: 8192
api-key-env: ANTHROPIC_API_KEY
api-base-url: http://localhost:8080
";
    let cfg: LlmConfig = serde_yaml::from_str(yaml).unwrap();
    assert_eq!(cfg.api_base_url, "http://localhost:8080");
}
