use super::*;

fn config_with_cap(cap: Option<f64>) -> ImplementerConfig {
    ImplementerConfig {
        per_work_cost_cap_usd: cap,
        ..ImplementerConfig::default()
    }
}

#[test]
fn validate_rejects_negative_cap_with_typed_error() {
    // Success criterion: a config with a negative cap fails load with a
    // typed error (not a silent 0-micros cast that escalates every Work).
    let err = config_with_cap(Some(-1.0)).validate().unwrap_err();
    assert_eq!(err, ConfigError::InvalidCostCap(-1.0));
}

#[test]
fn validate_rejects_nan_cap_with_typed_error() {
    let err = config_with_cap(Some(f64::NAN)).validate().unwrap_err();
    // NaN != NaN, so match the variant rather than compare the payload.
    assert!(matches!(err, ConfigError::InvalidCostCap(v) if v.is_nan()));
}

#[test]
fn validate_accepts_none_and_nonnegative_caps() {
    config_with_cap(None).validate().expect("unlimited cap is valid");
    config_with_cap(Some(0.0)).validate().expect("zero cap is valid");
    config_with_cap(Some(2.50)).validate().expect("positive cap is valid");
}

#[test]
fn default_implementer_config_validates() {
    ImplementerConfig::default()
        .validate()
        .expect("the shipped default (None cap) must validate");
}

// Phase 13 (`docs/design/2026-07-11-verified-swarm.md`, per-role model
// routing): the `model` default must be a CONCRETE literal id, not the
// bare tier name `"primary"`. This crate's own test harnesses (and any
// caller that builds these configs directly, bypassing
// `loopr::Config::load`'s tier-resolution pass) rely on the default
// already being a valid, directly-usable model id.
#[test]
fn implementer_config_model_defaults_to_a_concrete_literal_not_a_tier_name() {
    let model = ImplementerConfig::default().model;
    assert_ne!(model, "primary", "default must not be a bare tier name");
    assert!(
        model.starts_with("claude-"),
        "default must be a concrete model id, got {model:?}"
    );
}

#[test]
fn reviewer_config_model_defaults_to_a_concrete_literal_not_a_tier_name() {
    let model = ReviewerConfig::default().model;
    assert_ne!(model, "primary", "default must not be a bare tier name");
    assert!(
        model.starts_with("claude-"),
        "default must be a concrete model id, got {model:?}"
    );
}

#[test]
fn implementer_and_reviewer_default_models_match_llm_defaults_primary_tier() {
    // Behavior-neutral: the literal default must equal what
    // `llm::ModelTiers::default().primary` (and `llm::LlmConfig::default().model`)
    // already resolve to, so an unconfigured target's implementer/reviewer
    // calls carry the same model id as before this phase.
    assert_eq!(ImplementerConfig::default().model, llm::ModelTiers::default().primary);
    assert_eq!(ReviewerConfig::default().model, llm::ModelTiers::default().primary);
}

#[test]
fn validate_refuses_result_sizes_that_show_too_little() {
    let with = |max_result_chars, max_round_chars| ImplementerConfig {
        max_result_chars,
        max_round_chars,
        ..ImplementerConfig::default()
    };
    for (config, key) in [
        (with(3_999, 4_000), "max-result-chars"),
        (with(4_000, 3_999), "max-round-chars"),
    ] {
        let err = config.validate().unwrap_err();
        assert_eq!(err, ConfigError::ResultCharsTooSmall { key, got: 3_999 });
        assert_eq!(err.to_string(), format!("{key} must be at least 4000, got 3999"));
    }
    with(4_000, 4_000).validate().expect("the minimum is valid");
}

#[test]
fn numbers_of_the_tool_loop_come_from_the_kebab_case_keys() {
    let yaml = "max-iterations: 7\nmax-result-chars: 5000\nmax-round-chars: 6000\ncompact-at-tokens: 8000\n";
    let config: ImplementerConfig = serde_yaml::from_str(yaml).unwrap();
    let limits = ResultLimits {
        max_result_chars: 5_000,
        max_round_chars: 6_000,
    };
    assert_eq!(config.result_limits(), limits);
    assert_eq!((config.max_iterations, config.compact_at_tokens), (7, 8_000));

    let defaults = ImplementerConfig::default();
    let limits = ResultLimits {
        max_result_chars: 50_000,
        max_round_chars: 100_000,
    };
    assert_eq!(defaults.result_limits(), limits);
    assert_eq!((defaults.max_iterations, defaults.compact_at_tokens), (100, 150_000));
}

#[test]
fn the_break_limits_are_the_configured_ones() {
    let defaults = ReviewerConfig::default().break_limits();
    assert_eq!((defaults.max, defaults.timeout.as_secs()), (40, 1800));
    let config: ReviewerConfig = serde_yaml::from_str("breaks-max: 7\nbreaks-timeout-secs: 90\n").unwrap();
    let limits = config.break_limits();
    assert_eq!((limits.max, limits.timeout.as_secs()), (7, 90));
    config.validate().expect("both are over zero");
}

#[test]
fn a_failure_limit_that_hides_the_failures_is_refused() {
    assert_eq!(DirectorConfig::default().max_failure_chars, 16_000);
    let config: DirectorConfig = serde_yaml::from_str("max-failure-chars: 3999").unwrap();
    let err = config.validate().unwrap_err();
    assert_eq!(err.to_string(), "max-failure-chars must be at least 4000, got 3999");
    let config: DirectorConfig = serde_yaml::from_str("max-failure-chars: 4000").unwrap();
    config.validate().expect("the minimum is valid");
}

#[test]
fn log_limits_that_hide_the_log_are_refused() {
    let defaults = DirectorConfig::default();
    assert_eq!((defaults.max_log_chars, defaults.max_log_opens), (20_000, 2));
    for (yaml, why) in [
        ("max-log-chars: 3999", "max-log-chars must be at least 4000, got 3999"),
        ("max-log-opens: 0", "max-log-opens must be at least 1"),
    ] {
        let config: DirectorConfig = serde_yaml::from_str(yaml).unwrap();
        assert_eq!(config.validate().unwrap_err().to_string(), why);
    }
    let config: DirectorConfig = serde_yaml::from_str("max-log-chars: 4000\nmax-log-opens: 1").unwrap();
    config.validate().expect("the minimum is valid");
}

#[test]
fn a_break_limit_of_zero_is_refused_by_its_key() {
    for (yaml, key) in [
        ("breaks-max: 0\n", "breaks-max"),
        ("breaks-timeout-secs: 0\n", "breaks-timeout-secs"),
    ] {
        let config: ReviewerConfig = serde_yaml::from_str(yaml).unwrap();
        assert_eq!(config.validate(), Err(ConfigError::ZeroBreakLimit { key }));
    }
}

/// The limits are made for as many Works as a goal can give.
#[test]
fn a_long_chain_gets_more_of_the_limits_of_the_director() {
    let config = DirectorConfig::default();
    let limits = |works, usual| {
        let config = config.clone().for_a_chain(works, usual);
        (config.max_iterations, config.max_wall_clock_secs)
    };
    let one = (config.max_iterations, config.max_wall_clock_secs);
    for works in [0, 1, 10] {
        assert_eq!(limits(works, 10), one, "{works}");
    }
    assert_eq!(limits(11, 10), (one.0 * 2, one.1 * 2));
    assert_eq!(limits(24, 10), (one.0 * 3, one.1 * 3));
    assert_eq!(limits(2, 0), (one.0 * 2, one.1 * 2));
}

#[test]
fn limits_that_make_a_request_for_files_useless_are_refused() {
    let (implementer, director) = (ImplementerConfig::default(), DirectorConfig::default());
    assert_eq!((implementer.max_file_requests, director.max_request_chars), (5, 16_000));
    let config: ImplementerConfig = serde_yaml::from_str("max-file-requests: 0").unwrap();
    assert_eq!(config.validate(), Err(ConfigError::ZeroFileRequests));
    let config: ImplementerConfig = serde_yaml::from_str("max-file-requests: 1").unwrap();
    config.validate().expect("the minimum is valid");
    let config: DirectorConfig = serde_yaml::from_str("max-request-chars: 3999").unwrap();
    let told = config.validate().unwrap_err().to_string();
    assert_eq!(told, "max-request-chars must be at least 4000, got 3999");
    let config: DirectorConfig = serde_yaml::from_str("max-request-chars: 4000").unwrap();
    config.validate().expect("the minimum is valid");
}
