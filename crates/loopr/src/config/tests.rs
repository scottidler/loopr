use std::path::PathBuf;
use std::sync::{Mutex, MutexGuard};

use tempfile::TempDir;
use worktree::AttemptCleanupPolicy;

use super::{Config, PLACEHOLDER_API_KEY, WORKTREE_CLEANUP_ENV, resolve_api_key, skipped_user_config};

// All Config::load calls touch process-global env (the generic
// LOOPR_*__* pass + LOOPR_WORKTREE_CLEANUP_POLICY) AND read the XDG user
// config under $XDG_CONFIG_HOME. Both are process-global, so every
// Config::load test must serialize behind this lock AND isolate
// $XDG_CONFIG_HOME to a private empty tempdir (else it would read the
// developer's real ~/.config/loopr/loopr.yml). `load_guard()` does both.
static LOAD_MUTEX: Mutex<()> = Mutex::new(());

/// Serializes Config::load tests and points $XDG_CONFIG_HOME at a private
/// empty tempdir so the XDG layer reads nothing (or only what the test
/// writes via `xdg_config_path`). Restores the prior value on drop.
struct LoadGuard {
    _lock: MutexGuard<'static, ()>,
    xdg_tmp: TempDir,
    prior_xdg: Option<String>,
}

impl LoadGuard {
    /// Path where a test can plant an XDG-layer config file.
    fn xdg_config_path(&self) -> PathBuf {
        self.xdg_tmp.path().join("loopr").join("loopr.yml")
    }
}

impl Drop for LoadGuard {
    fn drop(&mut self) {
        match &self.prior_xdg {
            Some(v) => unsafe { std::env::set_var("XDG_CONFIG_HOME", v) },
            None => unsafe { std::env::remove_var("XDG_CONFIG_HOME") },
        }
    }
}

fn load_guard() -> LoadGuard {
    let lock = LOAD_MUTEX.lock().unwrap();
    let prior_xdg = std::env::var("XDG_CONFIG_HOME").ok();
    let xdg_tmp = TempDir::new().expect("xdg tempdir");
    unsafe { std::env::set_var("XDG_CONFIG_HOME", xdg_tmp.path()) };
    LoadGuard {
        _lock: lock,
        xdg_tmp,
        prior_xdg,
    }
}

#[test]
fn config_load_missing_file_returns_default() {
    let _g = load_guard();
    let dir = TempDir::new().expect("tempdir");
    let cfg = Config::load(dir.path()).expect("load");
    assert_eq!(cfg.llm.model, "claude-sonnet-5-6");
    assert_eq!(cfg.llm.api_base_url, "https://api.anthropic.com");
    assert_eq!(cfg.llm.api_key_env, "ANTHROPIC_API_KEY");
}

#[test]
fn config_load_parses_llm_section() {
    let _g = load_guard();
    let dir = TempDir::new().expect("tempdir");
    let loopr_dir = dir.path().join(".loopr");
    std::fs::create_dir_all(&loopr_dir).expect("mkdir .loopr");
    let yml = r#"
llm:
  model: claude-opus-4-1
  max-tokens: 4096
  api-key-env: MY_KEY
  api-base-url: https://example.com
"#;
    std::fs::write(loopr_dir.join("config.yml"), yml).expect("write");

    let cfg = Config::load(dir.path()).expect("load");
    assert_eq!(cfg.llm.model, "claude-opus-4-1");
    assert_eq!(cfg.llm.max_tokens, 4096);
    assert_eq!(cfg.llm.api_key_env, "MY_KEY");
    assert_eq!(cfg.llm.api_base_url, "https://example.com");
}

#[test]
fn config_load_unknown_field_rejected() {
    let _g = load_guard();
    let dir = TempDir::new().expect("tempdir");
    let loopr_dir = dir.path().join(".loopr");
    std::fs::create_dir_all(&loopr_dir).expect("mkdir .loopr");
    let yml = r#"
llm:
  model: claude-sonnet-4-6
  max-tokens: 8192
  api-key-env: ANTHROPIC_API_KEY
  api-base-url: https://api.anthropic.com
  typo-field: nope
"#;
    std::fs::write(loopr_dir.join("config.yml"), yml).expect("write");

    let err = Config::load(dir.path()).expect_err("unknown field rejected");
    let msg = err.to_string();
    assert!(msg.contains("typo-field") || msg.contains("unknown"), "got: {msg}");
}

#[test]
fn resolve_api_key_uses_env_when_present() {
    // Uses a unique var name that never conflicts with the cleanup-policy env
    // var; no LOAD_MUTEX needed (does not call Config::load).
    let var = "LOOPR_TEST_CUSTOM_KEY_VAR";
    unsafe { std::env::set_var(var, "sk-real-value") };
    let llm = llm::LlmConfig {
        api_key_env: var.to_string(),
        ..llm::LlmConfig::default()
    };
    let key = resolve_api_key(&llm);
    assert_eq!(key, "sk-real-value");
    unsafe { std::env::remove_var(var) };
}

#[test]
fn resolve_api_key_falls_back_to_placeholder_when_unset() {
    let var = "LOOPR_TEST_DEFINITELY_UNSET_VAR";
    unsafe { std::env::remove_var(var) };
    let llm = llm::LlmConfig {
        api_key_env: var.to_string(),
        ..llm::LlmConfig::default()
    };
    let key = resolve_api_key(&llm);
    assert_eq!(key, PLACEHOLDER_API_KEY);
}

#[test]
fn config_load_parses_tools_section() {
    let _g = load_guard();
    let dir = TempDir::new().expect("tempdir");
    let loopr_dir = dir.path().join(".loopr");
    std::fs::create_dir_all(&loopr_dir).expect("mkdir .loopr");
    let yml = r#"
tools:
  sandbox: preferred
  path-deny-patterns:
    - "secret.txt"
  bash-denylist-extend:
    - tokens: ["./deploy.sh"]
      reason: "deploys are a human action"
"#;
    std::fs::write(loopr_dir.join("config.yml"), yml).expect("write");

    let cfg = Config::load(dir.path()).expect("load");
    assert_eq!(cfg.tools.sandbox, tools::SandboxMode::Preferred);
    assert_eq!(cfg.tools.path_deny_patterns, vec!["secret.txt"]);
    assert_eq!(cfg.tools.bash_denylist_extend.len(), 1);
    assert_eq!(cfg.tools.bash_denylist_extend[0].tokens, vec!["./deploy.sh"]);
}

#[test]
fn config_tools_default_is_required_sandbox() {
    let _g = load_guard();
    let dir = TempDir::new().expect("tempdir");
    let cfg = Config::load(dir.path()).expect("load");
    assert_eq!(cfg.tools.sandbox, tools::SandboxMode::Required);
}

#[test]
fn config_worktree_default_is_on_work_terminal() {
    let _g = load_guard();
    let dir = TempDir::new().expect("tempdir");
    let cfg = Config::load(dir.path()).expect("load");
    assert_eq!(cfg.worktree.cleanup_policy, AttemptCleanupPolicy::OnWorkTerminal);
}

#[test]
fn config_worktree_parses_from_yml() {
    let _g = load_guard();
    let dir = TempDir::new().expect("tempdir");
    let loopr_dir = dir.path().join(".loopr");
    std::fs::create_dir_all(&loopr_dir).expect("mkdir");
    std::fs::write(
        loopr_dir.join("config.yml"),
        "worktree:\n  cleanup-policy: on-run-end\n",
    )
    .expect("write");

    let cfg = Config::load(dir.path()).expect("load");
    assert_eq!(cfg.worktree.cleanup_policy, AttemptCleanupPolicy::OnRunEnd);
}

#[test]
fn env_overrides_config_for_worktree_cleanup() {
    let _g = load_guard();
    let dir = TempDir::new().expect("tempdir");
    let loopr_dir = dir.path().join(".loopr");
    std::fs::create_dir_all(&loopr_dir).expect("mkdir");
    std::fs::write(loopr_dir.join("config.yml"), "worktree:\n  cleanup-policy: immediate\n").expect("write");

    unsafe { std::env::set_var(WORKTREE_CLEANUP_ENV, "never") };
    let result = Config::load(dir.path());
    unsafe { std::env::remove_var(WORKTREE_CLEANUP_ENV) };

    let cfg = result.expect("load");
    assert_eq!(
        cfg.worktree.cleanup_policy,
        AttemptCleanupPolicy::Never,
        "ENV must override config"
    );
}

#[test]
fn config_transport_default_values() {
    let _g = load_guard();
    let dir = TempDir::new().expect("tempdir");
    let cfg = Config::load(dir.path()).expect("load");
    assert_eq!(cfg.transport.client_request_secs, 10);
    assert_eq!(cfg.transport.server_idle_secs, 15);
    assert_eq!(cfg.transport.server_write_secs, 10);
    assert_eq!(cfg.transport.daemon_startup_secs, 60);
}

#[test]
fn config_transport_round_trip_yaml() {
    let _g = load_guard();
    let dir = TempDir::new().expect("tempdir");
    let loopr_dir = dir.path().join(".loopr");
    std::fs::create_dir_all(&loopr_dir).expect("mkdir");
    let yml = "
transport:
  client-request-secs: 5
  server-idle-secs: 7
  server-write-secs: 3
  daemon-startup-secs: 30
";
    std::fs::write(loopr_dir.join("config.yml"), yml).expect("write");

    let cfg = Config::load(dir.path()).expect("load");
    assert_eq!(cfg.transport.client_request_secs, 5);
    assert_eq!(cfg.transport.server_idle_secs, 7);
    assert_eq!(cfg.transport.server_write_secs, 3);
    assert_eq!(cfg.transport.daemon_startup_secs, 30);

    let serialized = serde_yaml::to_string(&cfg.transport).expect("serialize");
    assert!(serialized.contains("client-request-secs: 5"));
    assert!(serialized.contains("server-idle-secs: 7"));
    assert!(serialized.contains("server-write-secs: 3"));
    assert!(serialized.contains("daemon-startup-secs: 30"));
}

#[test]
fn config_transport_unknown_field_rejected() {
    let _g = load_guard();
    let dir = TempDir::new().expect("tempdir");
    let loopr_dir = dir.path().join(".loopr");
    std::fs::create_dir_all(&loopr_dir).expect("mkdir");
    let yml = "
transport:
  client-request-secs: 10
  bogus-field: 99
";
    std::fs::write(loopr_dir.join("config.yml"), yml).expect("write");
    let err = Config::load(dir.path()).expect_err("unknown field rejected");
    let msg = err.to_string();
    assert!(msg.contains("bogus-field") || msg.contains("unknown"), "got: {msg}");
}

#[test]
fn model_tiers_default_resolves_role_models_to_concrete_ids() {
    let _g = load_guard();
    let dir = TempDir::new().expect("tempdir");
    let cfg = Config::load(dir.path()).expect("load");
    assert_eq!(cfg.llm.model, "claude-sonnet-5-6");
    assert_eq!(cfg.agents.director.model, "claude-opus-5-6");
}

#[test]
fn model_tiers_resolve_role_references_after_load() {
    let _g = load_guard();
    let dir = TempDir::new().expect("tempdir");
    let loopr_dir = dir.path().join(".loopr");
    std::fs::create_dir_all(&loopr_dir).expect("mkdir .loopr");
    // The llm model and the director model both reference tiers by name;
    // after load they must be rewritten to the table's concrete ids.
    let yml = r#"
models:
  primary: claude-sonnet-4-6
  lightweight: claude-haiku-4-5
  advisor: claude-opus-4-7
llm:
  model: primary
  max-tokens: 8192
  api-key-env: ANTHROPIC_API_KEY
  api-base-url: https://api.anthropic.com
agents:
  director:
    model: advisor
"#;
    std::fs::write(loopr_dir.join("config.yml"), yml).expect("write");

    let cfg = Config::load(dir.path()).expect("load");
    assert_eq!(cfg.llm.model, "claude-sonnet-4-6", "primary tier -> concrete");
    assert_eq!(cfg.agents.director.model, "claude-opus-4-7", "advisor tier -> concrete");
}

#[test]
fn model_tiers_literal_model_id_survives_resolution() {
    let _g = load_guard();
    let dir = TempDir::new().expect("tempdir");
    let loopr_dir = dir.path().join(".loopr");
    std::fs::create_dir_all(&loopr_dir).expect("mkdir .loopr");
    let yml = r#"
llm:
  model: claude-opus-4-7
  max-tokens: 8192
  api-key-env: ANTHROPIC_API_KEY
  api-base-url: https://api.anthropic.com
"#;
    std::fs::write(loopr_dir.join("config.yml"), yml).expect("write");

    let cfg = Config::load(dir.path()).expect("load");
    assert_eq!(cfg.llm.model, "claude-opus-4-7", "literal id passes through");
}

// Phase 13 of `docs/design/2026-07-11-verified-swarm.md`: per-role model
// routing. Success criterion: an unconfigured run's implementer/reviewer
// calls carry the SAME model id as before this phase (asserted, not
// eyeballed) -- the cheap-worker split is opt-in, never a silent default
// change.
#[test]
fn model_tiers_unconfigured_implementer_and_reviewer_match_llm_model() {
    let _g = load_guard();
    let dir = TempDir::new().expect("tempdir");
    let cfg = Config::load(dir.path()).expect("load");
    assert_eq!(
        cfg.agents.implementer.model, cfg.llm.model,
        "unconfigured implementer.model must resolve to the same concrete id as llm.model"
    );
    assert_eq!(
        cfg.agents.reviewer.model, cfg.llm.model,
        "unconfigured reviewer.model must resolve to the same concrete id as llm.model"
    );
    assert_eq!(cfg.agents.implementer.model, "claude-sonnet-5-6");
    assert_eq!(cfg.agents.reviewer.model, "claude-sonnet-5-6");
}

#[test]
fn model_tiers_opt_in_split_routes_implementer_and_reviewer_independently() {
    let _g = load_guard();
    let dir = TempDir::new().expect("tempdir");
    let loopr_dir = dir.path().join(".loopr");
    std::fs::create_dir_all(&loopr_dir).expect("mkdir .loopr");
    let yml = r#"
agents:
  implementer:
    model: primary
  reviewer:
    model: advisor
"#;
    std::fs::write(loopr_dir.join("config.yml"), yml).expect("write");

    let cfg = Config::load(dir.path()).expect("load");
    assert_eq!(
        cfg.agents.implementer.model, "claude-sonnet-5-6",
        "implementer stays on primary"
    );
    assert_eq!(
        cfg.agents.reviewer.model, "claude-opus-5-6",
        "reviewer opted into advisor"
    );
    assert_ne!(cfg.agents.implementer.model, cfg.agents.reviewer.model);
}

/// Haiku never writes or reviews code, whether it is reached by tier name, by
/// literal id, or by a `models:` table that points another tier at it.
#[test]
fn haiku_on_a_coding_role_fails_config_load() {
    let _g = load_guard();
    let cases = [
        ("implementer", "agents:\n  implementer:\n    model: lightweight\n"),
        ("reviewer", "agents:\n  reviewer:\n    model: lightweight\n"),
        (
            "implementer",
            "agents:\n  implementer:\n    model: claude-haiku-4-5-20251001\n",
        ),
        (
            "reviewer",
            "models:\n  advisor: claude-haiku-4-5\nagents:\n  reviewer:\n    model: advisor\n",
        ),
    ];
    for (role, yml) in cases {
        let dir = TempDir::new().expect("tempdir");
        let loopr_dir = dir.path().join(".loopr");
        std::fs::create_dir_all(&loopr_dir).expect("mkdir .loopr");
        std::fs::write(loopr_dir.join("config.yml"), yml).expect("write");

        let Err(err) = Config::load(dir.path()) else {
            panic!("Haiku must be rejected for: {yml}");
        };
        let msg = err.to_string();
        assert!(msg.contains(&format!("agents.{role}.model")), "got: {msg}");
        assert!(msg.contains("haiku"), "got: {msg}");
    }
}

#[test]
fn model_tiers_unknown_tier_name_fails_config_load_with_typed_error() {
    let _g = load_guard();
    let dir = TempDir::new().expect("tempdir");
    let loopr_dir = dir.path().join(".loopr");
    std::fs::create_dir_all(&loopr_dir).expect("mkdir .loopr");
    let yml = "agents:\n  implementer:\n    model: lightwieght\n";
    std::fs::write(loopr_dir.join("config.yml"), yml).expect("write");

    let err = Config::load(dir.path()).expect_err("unknown tier name must fail config load");
    let msg = err.to_string();
    assert!(msg.contains("agents.implementer.model"), "got: {msg}");
    assert!(msg.contains("lightwieght"), "got: {msg}");
}

#[test]
fn model_tiers_unknown_tier_name_on_reviewer_also_fails_config_load() {
    let _g = load_guard();
    let dir = TempDir::new().expect("tempdir");
    let loopr_dir = dir.path().join(".loopr");
    std::fs::create_dir_all(&loopr_dir).expect("mkdir .loopr");
    let yml = "agents:\n  reviewer:\n    model: bogus-tier\n";
    std::fs::write(loopr_dir.join("config.yml"), yml).expect("write");

    let err = Config::load(dir.path()).expect_err("unknown tier name must fail config load");
    let msg = err.to_string();
    assert!(msg.contains("agents.reviewer.model"), "got: {msg}");
    assert!(msg.contains("bogus-tier"), "got: {msg}");
}

#[test]
fn budgets_default_to_unlimited() {
    let _g = load_guard();
    let dir = TempDir::new().expect("tempdir");
    let cfg = Config::load(dir.path()).expect("load");
    assert_eq!(cfg.budgets.per_run_cost_usd, None);
    assert_eq!(cfg.budgets.per_work_cost_usd, None);
}

#[test]
fn budgets_parse_from_yaml() {
    let _g = load_guard();
    let dir = TempDir::new().expect("tempdir");
    let loopr_dir = dir.path().join(".loopr");
    std::fs::create_dir_all(&loopr_dir).expect("mkdir .loopr");
    let yml = r#"
budgets:
  per-run-cost-usd: 12.50
  per-work-cost-usd: 1.25
"#;
    std::fs::write(loopr_dir.join("config.yml"), yml).expect("write");
    let cfg = Config::load(dir.path()).expect("load");
    assert_eq!(cfg.budgets.per_run_cost_usd, Some(12.50));
    assert_eq!(cfg.budgets.per_work_cost_usd, Some(1.25));
}

/// Phase 15 of `docs/design/2026-07-11-verified-swarm.md`: an unbounded
/// implementer fan-out is never the sane default, so
/// `max_concurrent_implementers` defaults to the concrete
/// `DEFAULT_MAX_CONCURRENT_IMPLEMENTERS` (4), unlike the two `Option`
/// cost caps above which default to unlimited.
#[test]
fn max_concurrent_implementers_defaults_to_four() {
    let _g = load_guard();
    let dir = TempDir::new().expect("tempdir");
    let cfg = Config::load(dir.path()).expect("load");
    assert_eq!(cfg.budgets.max_concurrent_implementers, 4);
    assert_eq!(
        cfg.budgets.max_concurrent_implementers,
        crate::config::DEFAULT_MAX_CONCURRENT_IMPLEMENTERS
    );
}

#[test]
fn max_concurrent_implementers_parses_from_yaml() {
    let _g = load_guard();
    let dir = TempDir::new().expect("tempdir");
    let loopr_dir = dir.path().join(".loopr");
    std::fs::create_dir_all(&loopr_dir).expect("mkdir .loopr");
    let yml = "budgets:\n  max-concurrent-implementers: 2\n";
    std::fs::write(loopr_dir.join("config.yml"), yml).expect("write");
    let cfg = Config::load(dir.path()).expect("load");
    assert_eq!(cfg.budgets.max_concurrent_implementers, 2);
    // Untouched fields keep their own defaults — proves the container-level
    // `#[serde(default)]` fills in siblings, not just the one set key.
    assert_eq!(cfg.budgets.per_run_cost_usd, None);
}

#[test]
fn env_invalid_value_errors_cleanly() {
    let _g = load_guard();
    let dir = TempDir::new().expect("tempdir");

    unsafe { std::env::set_var(WORKTREE_CLEANUP_ENV, "not-a-valid-policy") };
    let result = Config::load(dir.path());
    unsafe { std::env::remove_var(WORKTREE_CLEANUP_ENV) };

    assert!(
        result.is_err(),
        "invalid ENV value should produce a DaemonStartup error"
    );
    let msg = result.unwrap_err().to_string();
    assert!(
        msg.contains("LOOPR_WORKTREE_CLEANUP_POLICY"),
        "error must name the env var"
    );
}

#[test]
fn invalid_legacy_xdg_layer_is_skipped_not_fatal() {
    // The XDG user config is shared across loopr versions; a leftover
    // v3/v4 file (unknown keys under deny_unknown_fields) must be warned-
    // and-skipped, NOT brick the load. Defaults stand.
    let g = load_guard();
    let xdg_path = g.xdg_config_path();
    std::fs::create_dir_all(xdg_path.parent().unwrap()).expect("mkdir xdg");
    std::fs::write(
        &xdg_path,
        "debug: true\nagents:\n  enabled: true\nvalidator:\n  enabled: false\n",
    )
    .expect("write legacy xdg");

    let dir = TempDir::new().expect("tempdir");
    let cfg = Config::load(dir.path()).expect("legacy XDG config must be skipped, not fatal");
    assert_eq!(cfg.llm.model, "claude-sonnet-5-6", "defaults stand after skipping XDG");
    assert_eq!(cfg.transport.client_request_secs, 10);
}

#[test]
fn invalid_target_file_is_still_fatal() {
    // A target .loopr/config.yml is v5-owned (written by `loopr init`), so
    // it stays strict: an unknown field is a hard error, unlike the shared
    // XDG layer.
    let _g = load_guard();
    let dir = TempDir::new().expect("tempdir");
    let loopr_dir = dir.path().join(".loopr");
    std::fs::create_dir_all(&loopr_dir).expect("mkdir .loopr");
    std::fs::write(loopr_dir.join("config.yml"), "debug: true\n").expect("write");
    assert!(
        Config::load(dir.path()).is_err(),
        "an unknown field in the v5-owned target config must be fatal"
    );
}

#[test]
fn xdg_layer_applied_when_no_target_file() {
    // A key set only in the XDG user layer reaches the loaded config even
    // when the target has no .loopr/config.yml.
    let g = load_guard();
    let xdg_path = g.xdg_config_path();
    std::fs::create_dir_all(xdg_path.parent().unwrap()).expect("mkdir xdg");
    std::fs::write(&xdg_path, "transport:\n  client-request-secs: 42\n").expect("write xdg");

    let dir = TempDir::new().expect("tempdir");
    let cfg = Config::load(dir.path()).expect("load");
    assert_eq!(cfg.transport.client_request_secs, 42, "XDG layer must apply");
}

#[test]
fn target_layer_deep_merges_over_xdg() {
    // XDG sets two transport keys; the target overrides one and adds a
    // budgets section. Deep-merge must keep the XDG-only key while the
    // target wins on the shared key.
    let g = load_guard();
    let xdg_path = g.xdg_config_path();
    std::fs::create_dir_all(xdg_path.parent().unwrap()).expect("mkdir xdg");
    std::fs::write(
        &xdg_path,
        "transport:\n  client-request-secs: 11\n  server-idle-secs: 99\n",
    )
    .expect("write xdg");

    let dir = TempDir::new().expect("tempdir");
    let loopr_dir = dir.path().join(".loopr");
    std::fs::create_dir_all(&loopr_dir).expect("mkdir .loopr");
    std::fs::write(
        loopr_dir.join("config.yml"),
        "transport:\n  client-request-secs: 22\nbudgets:\n  per-run-cost-usd: 5.0\n",
    )
    .expect("write target");

    let cfg = Config::load(dir.path()).expect("load");
    assert_eq!(cfg.transport.client_request_secs, 22, "target overrides XDG");
    assert_eq!(cfg.transport.server_idle_secs, 99, "XDG-only key survives merge");
    assert_eq!(cfg.budgets.per_run_cost_usd, Some(5.0), "target-only section applies");
}

#[test]
fn generic_env_override_beats_files() {
    // LOOPR_<SECTION>__<KEY> overrides both file layers, with `__` for
    // nesting and `_`->`-` within a segment.
    let _g = load_guard();
    let dir = TempDir::new().expect("tempdir");
    let loopr_dir = dir.path().join(".loopr");
    std::fs::create_dir_all(&loopr_dir).expect("mkdir .loopr");
    std::fs::write(loopr_dir.join("config.yml"), "transport:\n  client-request-secs: 10\n").expect("write");

    unsafe { std::env::set_var("LOOPR_TRANSPORT__CLIENT_REQUEST_SECS", "77") };
    unsafe { std::env::set_var("LOOPR_BUDGETS__PER_RUN_COST_USD", "3.5") };
    let result = Config::load(dir.path());
    unsafe { std::env::remove_var("LOOPR_TRANSPORT__CLIENT_REQUEST_SECS") };
    unsafe { std::env::remove_var("LOOPR_BUDGETS__PER_RUN_COST_USD") };

    let cfg = result.expect("load");
    assert_eq!(cfg.transport.client_request_secs, 77, "env overrides file");
    assert_eq!(cfg.budgets.per_run_cost_usd, Some(3.5), "env sets nested numeric");
}

#[test]
fn generic_env_override_works_with_no_files() {
    // An env override alone (no XDG, no target file) still produces a
    // valid config (other fields fall back to defaults).
    let _g = load_guard();
    let dir = TempDir::new().expect("tempdir");

    unsafe { std::env::set_var("LOOPR_TRANSPORT__SERVER_WRITE_SECS", "4") };
    let result = Config::load(dir.path());
    unsafe { std::env::remove_var("LOOPR_TRANSPORT__SERVER_WRITE_SECS") };

    let cfg = result.expect("load");
    assert_eq!(cfg.transport.server_write_secs, 4);
    // Untouched field keeps its default.
    assert_eq!(cfg.transport.client_request_secs, 10);
}

#[test]
fn comment_only_target_file_does_not_clobber_xdg_layer() {
    // Phase 12: `loopr init` seeds a documentation-only (all-comment)
    // config.yml. That file parses to `Value::Null`, and a naive
    // deep-merge would previously replace the whole merged tree with
    // Null — silently erasing a real XDG-layer config the moment a
    // fresh target is `init`ed. The Null overlay must be a no-op.
    let g = load_guard();
    let xdg_path = g.xdg_config_path();
    std::fs::create_dir_all(xdg_path.parent().unwrap()).expect("mkdir xdg");
    std::fs::write(&xdg_path, "transport:\n  client-request-secs: 42\n").expect("write xdg");

    let dir = TempDir::new().expect("tempdir");
    let loopr_dir = dir.path().join(".loopr");
    std::fs::create_dir_all(&loopr_dir).expect("mkdir .loopr");
    std::fs::write(
        loopr_dir.join("config.yml"),
        "# nothing configured yet\n# see the docs\n",
    )
    .expect("write target");

    let cfg = Config::load(dir.path()).expect("load");
    assert_eq!(
        cfg.transport.client_request_secs, 42,
        "an all-comment target file must not erase the XDG layer"
    );
}

#[test]
fn loopr_env_without_nesting_marker_is_ignored() {
    // A LOOPR_* var without the `__` marker (e.g. LOOPR_TARGET) is not a
    // config-field override and must not corrupt the config or trip
    // deny_unknown_fields.
    let _g = load_guard();
    let dir = TempDir::new().expect("tempdir");

    unsafe { std::env::set_var("LOOPR_TARGET", "/some/where") };
    let result = Config::load(dir.path());
    unsafe { std::env::remove_var("LOOPR_TARGET") };

    let cfg = result.expect("LOOPR_TARGET must be ignored by the generic pass");
    assert_eq!(cfg.transport.client_request_secs, 10, "defaults intact");
}

fn write_user_config(guard: &LoadGuard, body: &str) {
    let path = guard.xdg_config_path();
    std::fs::create_dir_all(path.parent().unwrap()).expect("mkdir xdg");
    std::fs::write(path, body).expect("write xdg");
}

fn target_with(body: &str) -> TempDir {
    let dir = TempDir::new().expect("tempdir");
    std::fs::create_dir_all(dir.path().join(".loopr")).expect("mkdir .loopr");
    std::fs::write(dir.path().join(".loopr/config.yml"), body).expect("write target");
    dir
}

#[test]
fn user_config_sets_every_number_of_the_tool_loop() {
    let g = load_guard();
    write_user_config(
        &g,
        "agents:\n  implementer:\n    max-iterations: 7\n    max-result-chars: 5000\n    max-round-chars: 6000\n    \
         compact-at-tokens: 80000\n",
    );
    let dir = TempDir::new().expect("tempdir");
    let implementer = Config::load(dir.path()).expect("load").agents.implementer;
    assert_eq!(implementer.max_iterations, 7);
    assert_eq!(implementer.max_result_chars, 5_000);
    assert_eq!(implementer.max_round_chars, 6_000);
    assert_eq!(implementer.compact_at_tokens, 80_000);
}

#[test]
fn user_config_result_size_loses_to_the_target_file() {
    let g = load_guard();
    write_user_config(
        &g,
        "agents:\n  implementer:\n    max-result-chars: 50001\n    max-round-chars: 7000\n",
    );
    let dir = target_with("agents:\n  implementer:\n    max-result-chars: 60000\n");
    let cfg = Config::load(dir.path()).expect("load");
    assert_eq!(cfg.agents.implementer.max_result_chars, 60_000);
    assert_eq!(cfg.agents.implementer.max_round_chars, 7_000);
}

#[test]
fn user_config_numbers_lose_to_the_environment() {
    let g = load_guard();
    write_user_config(&g, "agents:\n  implementer:\n    max-round-chars: 50000\n");
    let dir = TempDir::new().expect("tempdir");
    unsafe { std::env::set_var("LOOPR_AGENTS__IMPLEMENTER__MAX_ROUND_CHARS", "8000") };
    unsafe { std::env::set_var("LOOPR_AGENTS__IMPLEMENTER__COMPACT_AT_TOKENS", "9000") };
    let result = Config::load(dir.path());
    unsafe { std::env::remove_var("LOOPR_AGENTS__IMPLEMENTER__MAX_ROUND_CHARS") };
    unsafe { std::env::remove_var("LOOPR_AGENTS__IMPLEMENTER__COMPACT_AT_TOKENS") };

    let cfg = result.expect("load");
    assert_eq!(cfg.agents.implementer.max_round_chars, 8_000);
    assert_eq!(cfg.agents.implementer.compact_at_tokens, 9_000);
}

/// The keys of the loop before this one. A file that still has one is refused as
/// a whole, and the message names the key.
#[test]
fn removed_implementer_keys_are_refused_by_name() {
    let g = load_guard();
    for key in [
        "max-requeries",
        "max-parse-failures",
        "latest-turn-chars",
        "older-turns-chars",
    ] {
        let body = format!("agents:\n  implementer:\n    {key}: 5000\n");
        write_user_config(&g, &body);
        let message = skipped_user_config().expect(key).to_string();
        assert!(message.contains(&format!("unknown field `{key}`")), "got: {message}");
        std::fs::remove_file(g.xdg_config_path()).expect("remove xdg");

        let err = Config::load(target_with(&body).path()).expect_err(key).to_string();
        assert!(err.contains(&format!("unknown field `{key}`")), "got: {err}");
    }
}

#[test]
fn user_config_that_is_skipped_yields_a_one_line_message() {
    let g = load_guard();
    write_user_config(&g, "debug: true\nauto_start_implementer: true\nworker_pool_size: 4\n");
    let skipped = skipped_user_config().expect("the old file is skipped");
    assert_eq!(skipped.path, g.xdg_config_path());
    let message = skipped.to_string();
    assert!(
        message.contains(&g.xdg_config_path().display().to_string()),
        "got: {message}"
    );
    assert!(message.contains("unknown field `debug`"), "got: {message}");
    assert_eq!(message.lines().count(), 1, "got: {message}");
}

#[test]
fn user_config_that_is_valid_empty_or_missing_yields_no_message() {
    let g = load_guard();
    assert!(skipped_user_config().is_none(), "missing file");
    write_user_config(&g, "# only a comment\n");
    assert!(skipped_user_config().is_none(), "empty file");
    write_user_config(&g, "agents:\n  implementer:\n    max-iterations: 9\n");
    assert!(skipped_user_config().is_none(), "valid file");
}

#[test]
fn user_config_that_is_a_dangling_symlink_yields_the_message() {
    let g = load_guard();
    let path = g.xdg_config_path();
    std::fs::create_dir_all(path.parent().unwrap()).expect("mkdir xdg");
    let target = g.xdg_tmp.path().join("dotfiles.yml");
    std::os::unix::fs::symlink(&target, &path).expect("symlink");
    let message = skipped_user_config().expect("the link leads nowhere").to_string();
    assert!(message.contains(&path.display().to_string()), "got: {message}");
    assert!(message.contains("No such file"), "got: {message}");

    std::fs::write(&target, "agents:\n  implementer:\n    max-iterations: 7\n").expect("write target");
    assert!(skipped_user_config().is_none(), "a link to a valid file");
    let dir = TempDir::new().expect("tempdir");
    let cfg = Config::load(dir.path()).expect("load");
    assert_eq!(cfg.agents.implementer.max_iterations, 7);
}

/// In the template, YAML is indented deeper than the prose around it.
#[test]
fn template_agents_block_loads_when_it_is_uncommented() {
    let _g = load_guard();
    let template = crate::commands::init::CONFIG_TEMPLATE;
    let (_, rest) = template.split_once("# agents:\n").expect("an agents block");
    let (block, _) = rest.split_once("# budgets:\n").expect("a budgets block");
    let yaml: Vec<&str> = block.lines().filter_map(|line| line.strip_prefix("#     ")).collect();
    let body = format!("agents:\n  {}\n", yaml.join("\n  "));
    assert!(
        body.contains("  implementer:\n") && body.contains("  reviewer:\n"),
        "{body}"
    );

    let dir = target_with(&body);
    let cfg = Config::load(dir.path()).unwrap_or_else(|e| panic!("{e}\n{body}"));
    let defaults = agents::AgentsConfig::default().implementer;
    assert_eq!(cfg.agents.implementer.model, cfg.models.primary);
    assert_eq!(cfg.agents.implementer.max_iterations, defaults.max_iterations);
    assert_eq!(cfg.agents.implementer.result_limits(), defaults.result_limits());
    assert_eq!(cfg.agents.implementer.compact_at_tokens, defaults.compact_at_tokens);
    assert_eq!(cfg.agents.reviewer.model, cfg.models.advisor);
}

#[test]
fn llm_block_with_only_max_tokens_loads() {
    let g = load_guard();
    write_user_config(&g, "llm:\n  max-tokens: 1234\n");
    assert!(skipped_user_config().is_none());
    let dir = TempDir::new().expect("tempdir");
    let cfg = Config::load(dir.path()).expect("load");
    assert_eq!(cfg.llm.max_tokens, 1234);
    assert_eq!(cfg.llm.model, llm::LlmConfig::default().model);

    let dir = target_with("llm:\n  max-tokens: 64000\n");
    assert_eq!(Config::load(dir.path()).expect("load").llm.max_tokens, 64_000);
}

#[test]
fn llm_max_tokens_out_of_range_is_refused_with_the_key_and_the_reason() {
    let _g = load_guard();
    for (max_tokens, why) in [(0, "at least 1"), (64_001, "longer reply")] {
        let dir = target_with(&format!("llm:\n  max-tokens: {max_tokens}\n"));
        let err = Config::load(dir.path()).expect_err("out of range").to_string();
        assert!(err.contains("llm.max-tokens") && err.contains(why), "got: {err}");
    }
}

#[test]
fn template_names_the_default_and_the_limit_of_max_tokens() {
    let template = crate::commands::init::CONFIG_TEMPLATE;
    let default = llm::LlmConfig::default().max_tokens;
    assert!(template.contains(&format!("#     max-tokens: {default}\n")));
    assert!(template.contains(&format!("#   {}, because", llm::MAX_REPLY_TOKENS)));
}

#[test]
fn the_limits_of_the_audit_are_read_and_zero_is_refused() {
    let _g = load_guard();
    let load = |body: &str| Config::load(target_with(body).path()).expect("load").audit;
    let audit = load("audit:\n  max-repairs: 0\n");
    assert_eq!((audit.max_repairs, audit.time_limit_secs), (0, 7200));
    audit.validate().expect("legal");
    let keys = [
        "time-limit-secs",
        "build-timeout-secs",
        "proof-timeout-secs",
        "timeout-secs",
    ];
    for key in keys {
        let refused = load(&format!("audit:\n  {key}: 0\n")).validate().expect_err(key);
        assert!(refused.to_string().contains(&format!("audit.{key}")), "{refused}");
    }
}

#[test]
fn the_config_says_how_the_proofs_are_built() {
    let _g = load_guard();
    let load = |body: &str| Config::load(target_with(body).path()).expect("load").audit;
    let default = agents::proof::ProofConfig::default();
    assert_eq!(load("audit: {}\n").proof_config(), default);

    let audit = load("audit:\n  build-commands: [make]\n  build-timeout-secs: 5\n  proof-timeout-secs: 6\n");
    audit.validate().expect("legal");
    let config = audit.proof_config();
    assert_eq!(config.build_commands, ["make"]);
    assert_eq!((config.build_timeout.as_secs(), config.run_timeout.as_secs()), (5, 6));

    let refused = load("audit:\n  build-commands: [make, \" \"]\n")
        .validate()
        .expect_err("empty");
    assert!(refused.to_string().contains("audit.build-commands"), "{refused}");
}

#[test]
fn the_reviewer_and_the_money_of_the_audit_are_read_and_nonsense_is_refused() {
    let _g = load_guard();
    let load = |body: &str| Config::load(target_with(&format!("audit:\n  {body}\n")).path()).map(|c| c.audit);
    let audit = load("reviewers: [advisor]").expect("a tier name");
    assert_eq!(audit.reviewers, [llm::ModelTiers::default().advisor]);
    assert!(!audit.has_codex());
    audit.validate().expect("legal");
    let audit = load("reviewers: [advisor, codex]\n  replacement: primary").expect("two reviewers");
    let tiers = llm::ModelTiers::default();
    assert_eq!(audit.reviewers, [tiers.advisor, "codex".to_string()]);
    assert_eq!(audit.replacement, tiers.primary);
    audit.validate().expect("legal");
    assert!(!load("enabled: false").expect("load").enabled);
    for (body, key) in [
        ("reviewers: [lightweight]", "audit.reviewers"),
        ("reviewers: [claude-haiku-4-5]", "audit.reviewers"),
        ("reviewers: [advisor, gemini]", "audit.reviewers"),
        ("replacement: lightweight", "audit.replacement"),
        ("replacement: codex", "audit.replacement"),
    ] {
        let refused = load(body).expect_err(body).to_string();
        assert!(refused.contains(key), "{refused}");
    }
    for (body, key) in [
        ("reviewers: []", "reviewers"),
        ("reviewers: [advisor, primary]", "reviewers"),
        ("reviewers: [codex]", "reviewers"),
        ("reviewers: [codex, advisor]", "reviewers"),
        ("reviewers: [codex, codex]", "reviewers"),
        ("reviewers: [advisor, codex, codex]", "reviewers"),
        ("replacement: claude-unknown-9", "replacement"),
        (
            "replacement: claude-opus-5-6",
            "replacement: it has to be another model than the first reviewer",
        ),
        ("replacement-rounds: 1", "replacement-rounds"),
        ("replacement-cost-usd: 0", "replacement-cost-usd"),
        ("replacement-cost-usd: .nan", "replacement-cost-usd"),
        ("answers-cost-usd: 0", "answers-cost-usd"),
        ("answers-cost-usd: .inf", "answers-cost-usd"),
        ("codex-program: bin/codex", "codex-program"),
        ("codex-program: \"\"", "codex-program"),
        ("codex-home: ~/.codex", "codex-home"),
        ("reviewers: [claude-unknown-9]", "reviewers"),
        ("sentence-rounds: 1", "sentence-rounds"),
        ("diff-byte-cap: 0", "diff-byte-cap"),
        ("max-cost-usd: 0", "max-cost-usd"),
        ("max-cost-usd: -1", "max-cost-usd"),
        ("max-cost-usd: .inf", "max-cost-usd"),
        ("max-cost-usd: 3", "next-round-cost-usd"),
        ("change-cost-usd: -1", "change-cost-usd"),
        ("change-cost-usd: .inf", "change-cost-usd"),
        ("next-round-cost-usd: -1", "next-round-cost-usd"),
        ("next-round-cost-usd: .nan", "next-round-cost-usd"),
    ] {
        let refused = load(body).expect(body).validate().expect_err(body).to_string();
        assert!(refused.contains(&format!("audit.{key}")), "{refused}");
    }
}

/// A limit that Codex and its replacement alone use up would cut every audit short.
#[test]
fn the_time_limit_has_room_for_both_reviewers() {
    let audit = |time_limit_secs, reviewers: &[&str]| agents::auditor::AuditConfig {
        time_limit_secs,
        reviewers: reviewers.iter().map(|r| r.to_string()).collect(),
        ..agents::auditor::AuditConfig::default()
    };
    let both = ["claude-opus-4-7", "codex"];
    agents::auditor::AuditConfig::default().validate().expect("the default");
    audit(4800, &both).validate().expect("four times 1200");
    let refused = audit(4799, &both).validate().expect_err("too short").to_string();
    assert!(
        refused.contains("audit.time-limit-secs must be at least 4 times timeout-secs"),
        "{refused}"
    );

    // One look of the replacement, and the first reviewer.
    audit(2400, &both[..1]).validate().expect("without codex");
    let refused = audit(2399, &both[..1]).validate().expect_err("too short").to_string();
    assert!(
        refused.contains("audit.time-limit-secs must be at least 2 times timeout-secs"),
        "{refused}"
    );
}

#[test]
fn the_config_says_how_codex_runs() {
    let _g = load_guard();
    let load = |body: &str| {
        Config::load(target_with(&format!("audit:\n{body}")).path())
            .expect("load")
            .audit
    };
    let audit =
        load("  timeout-secs: 5\n  codex-program: /opt/codex\n  codex-home: /srv/codex\n  diff-byte-cap: 2000\n");
    audit.validate().expect("legal");
    let config = audit.codex_config();
    assert_eq!(config.program, PathBuf::from("/opt/codex"));
    assert_eq!(config.home, PathBuf::from("/srv/codex"));
    assert_eq!((config.timeout.as_secs(), config.diff_byte_cap), (5, 2000));
    assert_eq!(config.allowed_hosts, ["chatgpt.com:443"]);
    assert_eq!(
        load("  timeout-secs: 5\n").codex_config().program,
        PathBuf::from("codex")
    );
}

#[test]
fn the_replacement_leaves_at_least_half_for_the_first_reviewer() {
    let audit = agents::auditor::AuditConfig::default();
    assert_eq!(audit.replacement_micros(7_000_000), 2_500_000);
    assert_eq!(audit.replacement_micros(3_000_000), 1_500_000);
    assert_eq!(audit.replacement_micros(0), 0);
}

fn audit_of(round: u32, amendments: usize) -> domain::Audit {
    let mut audit = domain::Audit::new(domain::PlanId::new(), round, None, "c1".to_string());
    audit.amendments = amendments;
    audit
}

#[test]
fn the_first_audit_leaves_money_for_the_one_after_a_repair() {
    let audit = agents::auditor::AuditConfig::default();
    assert_eq!(audit.allowance_micros(&audit_of(1, 0), 0), 7_000_000);
    assert_eq!(audit.allowance_micros(&audit_of(2, 0), 6_500_000), 3_500_000);
    assert_eq!(audit.allowance_micros(&audit_of(2, 0), 11_000_000), 0);
    let without_repairs = agents::auditor::AuditConfig {
        max_repairs: 0,
        ..agents::auditor::AuditConfig::default()
    };
    assert_eq!(without_repairs.allowance_micros(&audit_of(1, 0), 0), 10_000_000);
}

/// A first audit that spent all that it may leaves the second one $3. That one may spend
/// them, and the question about it may not.
#[test]
fn a_repair_and_its_question_leave_the_money_of_the_next_audit() {
    let (audit, last) = (agents::auditor::AuditConfig::default(), audit_of(2, 0));
    assert_eq!(audit.allowance_micros(&last, 7_000_000), 3_000_000);
    assert!(audit.next_round_is_paid(&last, 7_000_000));
    assert!(!audit.next_round_is_paid(&last, 7_000_001) && !audit.next_round_is_paid(&last, 11_000_000));
    assert_eq!(audit.allowance_with_a_question_micros(&last, 4_000_000), 3_000_000);
    assert_eq!(audit.allowance_with_a_question_micros(&last, 8_000_000), 0);
}

/// $5 per change, and every limit knows of them.
#[test]
fn each_applied_change_brings_money_for_its_round() {
    let audit = agents::auditor::AuditConfig::default();
    let (one, two) = (audit_of(4, 1), audit_of(5, 2));
    assert_eq!((audit.limit_usd(&one), audit.limit_usd(&two)), (15.0, 20.0));
    assert_eq!(audit.allowance_micros(&one, 4_000_000), 11_000_000);
    assert_eq!(audit.allowance_with_a_question_micros(&one, 4_000_000), 8_000_000);
    assert!(audit.next_round_is_paid(&one, 12_000_000) && !audit.next_round_is_paid(&one, 12_000_001));
    assert!(audit.next_round_is_paid(&two, 17_000_000));
    assert_eq!(
        audit.limit_in_words(&audit_of(3, 0)),
        "`audit.max-cost-usd`, which is $10"
    );
    assert_eq!(
        audit.limit_in_words(&one),
        "$15, which is $10 (`audit.max-cost-usd`) and $5 for the applied change to the plan (`audit.change-cost-usd`)"
    );
    assert!(audit.limit_in_words(&two).contains("$20") && audit.limit_in_words(&two).contains("each of the 2 applied"));
    let none = agents::auditor::AuditConfig {
        change_cost_usd: 0.0,
        ..audit
    };
    none.validate().expect("a change may bring nothing");
    assert_eq!(none.limit_usd(&two), 10.0);
}

/// In the target's own config they end the start, and the user's file is left out.
#[test]
fn the_old_keys_of_the_audit_are_refused_with_the_new_ones() {
    let _g = load_guard();
    for (old, new) in [
        ("max-rounds: 2", "`audit.max-repairs`"),
        ("second-round-cost-usd: 3", "`audit.next-round-cost-usd`"),
    ] {
        let body = format!("audit:\n  {old}\n");
        let refused = Config::load(target_with(&body).path()).expect_err(old).to_string();
        assert!(refused.contains(new), "{refused}");
        let user = target_with(&body);
        let skipped = Config::read_optional_layer(&user.path().join(super::CONFIG_SUBPATH)).expect_err(old);
        assert!(skipped.contains(new), "{skipped}");
    }
}

/// loopr works without a second vendor. The one place that the product reads is this one:
/// `AuditConfig::default()` lies below `ROLE_TIERS`.
#[test]
fn codex_is_off_until_the_config_names_it() {
    let _g = load_guard();
    let tiers = llm::ModelTiers::default();
    for body in ["", "audit: {}\n", "models:\n  lightweight: claude-haiku-5-5\n"] {
        let cfg = Config::load(target_with(body).path()).expect("load");
        assert_eq!(cfg.audit.reviewers, [tiers.advisor.as_str()], "{body}");
        cfg.audit.validate().expect("legal");
    }
    assert_eq!(agents::auditor::AuditConfig::default().reviewers, [tiers.advisor]);
    let cfg = Config::load(target_with("audit:\n  reviewers: [advisor, codex]\n").path()).expect("load");
    assert!(cfg.audit.has_codex());
}

/// The model that writes a change does not check it.
#[test]
fn the_limit_of_changes_to_a_plan_needs_another_model_than_the_directors() {
    let _g = load_guard();
    let limit = |audit: &str, director: &str| {
        let body = format!("audit:\n  replacement: primary\n{audit}agents:\n  director:\n    model: {director}\n");
        Config::load(target_with(&body).path()).expect("load").amendment_limit()
    };
    let named = |limit: u32| format!("  max-amendments: {limit}\n");

    let refused = limit(&named(1), "primary").expect_err("nobody else checks").to_string();
    for words in [
        "audit.max-amendments is 1",
        "`audit.replacement`",
        "`agents.director.model`",
        "claude-sonnet-5-6",
    ] {
        assert!(refused.contains(words), "{words}: {refused}");
    }
    let unnamed = limit("", "primary").expect("a target of today still starts");
    assert_eq!(unnamed.changes, 0);
    assert!(unnamed.warning.expect("a warning").contains("nobody else could check"));
    let no_change = limit(&named(0), "primary").expect("nobody has to check");
    assert_eq!((no_change.changes, no_change.warning), (0, None));

    let apart = limit("", "advisor").expect("the default");
    assert_eq!(
        (apart.changes, apart.warning),
        (agents::auditor::DEFAULT_MAX_AMENDMENTS, None)
    );
    let apart = limit(&named(2), "advisor").expect("two models");
    assert_eq!((apart.changes, apart.warning), (2, None));
}

/// The checker has passed its trial, so a target that says nothing gets one change per Plan.
#[test]
fn without_a_key_loopr_may_apply_one_change_to_a_plan() {
    let _g = load_guard();
    let limit = |body: &str| {
        let cfg = Config::load(target_with(body).path()).expect("load");
        cfg.amendment_limit().expect("the daemon starts")
    };
    let silent = limit("");
    assert_eq!((silent.changes, silent.warning), (1, None));
    // The model of the trial is the one of the default.
    assert_eq!(llm::ModelTiers::default().primary, agents::auditor::MEASURED_CHECKER);
    let other_model = limit(OTHER_TIERS);
    assert_eq!(other_model.changes, 1);
    assert!(
        other_model
            .warning
            .expect("a warning")
            .contains("claude-sonnet-4-6 checks")
    );
    assert_eq!(
        limit("audit:\n  max-amendments: 0\n").changes,
        0,
        "every change waits for the author"
    );
}

#[test]
fn a_checker_that_was_never_measured_brings_a_warning() {
    let _g = load_guard();
    let limit = |changes: u32| {
        let body = format!("audit:\n  replacement: claude-sonnet-4-6\n  max-amendments: {changes}\n");
        let cfg = Config::load(target_with(&body).path()).expect("load");
        cfg.amendment_limit().expect("another model than the Director")
    };
    let warning = limit(1).warning.expect("a warning");
    assert!(
        warning.contains("claude-sonnet-4-6 checks") && warning.contains(agents::auditor::MEASURED_CHECKER),
        "{warning}"
    );
    assert_eq!(limit(0).warning, None, "then nobody is asked");
}

/// Also when the file names what is the default.
#[test]
fn a_codex_key_in_the_file_is_seen_when_codex_is_off() {
    let _g = load_guard();
    let warning = |body: &str| {
        let cfg = Config::load(target_with(body).path()).expect("load");
        cfg.audit.validate().expect("the daemon starts");
        cfg.audit.codex_key_without_codex()
    };
    for (body, key) in [
        ("audit:\n  codex-home: /tmp/none\n", Some("audit.codex-home is set")),
        ("audit:\n  codex-program: codex\n", Some("audit.codex-program is set")),
        ("audit:\n  timeout-secs: 1000\n", None),
        ("", None),
        ("audit:\n  reviewers: [advisor, codex]\n  codex-home: /tmp/none\n", None),
    ] {
        let said = warning(body);
        assert_eq!(said.is_some(), key.is_some(), "{body}");
        assert!(key.is_none_or(|key| said.as_ref().unwrap().contains(key)), "{said:?}");
    }
}

/// The six places of the config that name a model.
fn role_models(cfg: &super::Config) -> [(&'static str, &str); 6] {
    [
        ("llm.model", &cfg.llm.model),
        ("agents.implementer.model", &cfg.agents.implementer.model),
        ("agents.reviewer.model", &cfg.agents.reviewer.model),
        ("agents.director.model", &cfg.agents.director.model),
        ("audit.reviewers", &cfg.audit.reviewers[0]),
        ("audit.replacement", &cfg.audit.replacement),
    ]
}

/// What the six places hold when `primary` and `advisor` are the models of their tiers.
fn models_of_the_tiers<'a>(primary: &'a str, advisor: &'a str) -> [(&'static str, &'a str); 6] {
    [
        ("llm.model", primary),
        ("agents.implementer.model", primary),
        ("agents.reviewer.model", primary),
        ("agents.director.model", advisor),
        ("audit.reviewers", advisor),
        ("audit.replacement", primary),
    ]
}

const OTHER_TIERS: &str = "models:\n  primary: claude-sonnet-4-6\n  advisor: claude-opus-4-7\n";

#[test]
fn one_change_of_a_tier_moves_every_role() {
    let g = load_guard();
    let moved = models_of_the_tiers("claude-sonnet-4-6", "claude-opus-4-7");

    let cfg = Config::load(target_with(OTHER_TIERS).path()).expect("load");
    assert_eq!(role_models(&cfg), moved, "in the target's file");
    assert!(!cfg.audit.has_codex(), "a `models:` block switches nothing on");
    cfg.audit.validate().expect("legal");

    write_user_config(&g, OTHER_TIERS);
    let dir = TempDir::new().expect("tempdir");
    let cfg = Config::load(dir.path()).expect("load");
    assert_eq!(role_models(&cfg), moved, "in the user's file");
}

#[test]
fn a_mapping_from_the_environment_keeps_the_tier_of_its_role() {
    let _g = load_guard();
    let dir = target_with(OTHER_TIERS);

    unsafe { std::env::set_var("LOOPR_AGENTS__IMPLEMENTER", "{max-iterations: 7}") };
    let result = Config::load(dir.path());
    unsafe { std::env::remove_var("LOOPR_AGENTS__IMPLEMENTER") };

    let cfg = result.expect("load");
    assert_eq!(cfg.agents.implementer.max_iterations, 7);
    assert_eq!(
        role_models(&cfg),
        models_of_the_tiers("claude-sonnet-4-6", "claude-opus-4-7")
    );
}

#[test]
fn a_role_that_names_a_model_keeps_it() {
    let g = load_guard();
    let named = "llm:\n  model: claude-opus-4-8\nagents:\n  director:\n    model: claude-sonnet-4-5\n\
                 audit:\n  replacement: claude-opus-4-6\n";
    let mut expected = models_of_the_tiers("claude-sonnet-4-6", "claude-opus-4-7");
    expected[0].1 = "claude-opus-4-8";
    expected[3].1 = "claude-sonnet-4-5";
    expected[5].1 = "claude-opus-4-6";

    write_user_config(&g, named);
    let cfg = Config::load(target_with(OTHER_TIERS).path()).expect("load");
    assert_eq!(role_models(&cfg), expected, "in the user's file");
    std::fs::remove_file(g.xdg_config_path()).expect("remove xdg");

    let cfg = Config::load(target_with(&format!("{OTHER_TIERS}{named}")).path()).expect("load");
    assert_eq!(role_models(&cfg), expected, "in the target's file");

    let vars = [
        ("LOOPR_LLM__MODEL", "claude-opus-4-8"),
        ("LOOPR_AGENTS__DIRECTOR__MODEL", "claude-sonnet-4-5"),
        ("LOOPR_AUDIT__REPLACEMENT", "claude-opus-4-6"),
    ];
    for (var, model) in vars {
        unsafe { std::env::set_var(var, model) };
    }
    let result = Config::load(target_with(OTHER_TIERS).path());
    for (var, _) in vars {
        unsafe { std::env::remove_var(var) };
    }
    assert_eq!(role_models(&result.expect("load")), expected, "in the environment");
}

#[test]
fn without_any_config_the_roles_are_the_same() {
    let g = load_guard();
    let dir = TempDir::new().expect("tempdir");
    let without = Config::load(dir.path()).expect("load without a file");
    write_user_config(&g, "");
    let empty = Config::load(target_with("").path()).expect("load empty files");

    let expected = models_of_the_tiers("claude-sonnet-5-6", "claude-opus-5-6");
    assert_eq!(role_models(&without), expected);
    assert_eq!(role_models(&empty), expected);
    assert_eq!(
        role_models(&super::Config::default()),
        expected,
        "built without the loader"
    );
}

/// The checks that the daemon runs at its start: the load, then `audit.validate`.
fn refusal_at_the_start(yml: &str) -> String {
    match Config::load(target_with(yml).path()) {
        Err(e) => e.to_string(),
        Ok(cfg) => cfg.audit.validate().expect_err(yml).to_string(),
    }
}

#[test]
fn a_models_block_with_one_model_for_primary_and_advisor_stops_the_daemon() {
    let _g = load_guard();
    let refused = refusal_at_the_start("models:\n  primary: claude-opus-5-6\n");
    assert!(
        refused.contains("audit.replacement: it has to be another model than the first reviewer"),
        "{refused}"
    );
}

#[test]
fn a_models_block_with_haiku_as_primary_stops_the_daemon() {
    let _g = load_guard();
    let refused = refusal_at_the_start("models:\n  primary: claude-haiku-5-5\n");
    assert!(
        refused.contains("agents.implementer.model: claude-haiku-5-5 may not write or review code"),
        "{refused}"
    );
}

#[test]
fn a_models_block_with_an_unpriced_tier_of_the_audit_stops_the_daemon() {
    let _g = load_guard();
    for (tier, key) in [("primary", "audit.replacement"), ("advisor", "audit.reviewers")] {
        for audit in ["", "audit:\n  enabled: false\n"] {
            let refused = refusal_at_the_start(&format!("models:\n  {tier}: claude-unknown-9\n{audit}"));
            let named = format!("{key}: the price of claude-unknown-9 is not known");
            assert!(refused.contains(&named), "{refused}");
        }
    }
}

/// Also with the audit off: `budgets.per-run-cost-usd` could not hold it either.
#[test]
fn a_role_with_an_unpriced_model_is_refused_by_name() {
    let _g = load_guard();
    let load = |body: &str| Config::load(target_with(body).path()).expect(body);
    load("").validate_prices().expect("the defaults have prices");
    for (key, body) in [
        ("llm.model", "llm:\n  model: claude-unknown-9\n"),
        (
            "agents.implementer.model",
            "agents:\n  implementer:\n    model: claude-unknown-9\n",
        ),
        (
            "agents.reviewer.model",
            "agents:\n  reviewer:\n    model: claude-unknown-9\n",
        ),
        (
            "agents.director.model",
            "agents:\n  director:\n    model: claude-unknown-9\n",
        ),
    ] {
        let config = load(&format!("{body}audit:\n  enabled: false\n"));
        let refused = config.validate_prices().expect_err(key).to_string();
        let named = format!("{key}: the price of claude-unknown-9 is not known");
        assert!(refused.contains(&named), "{refused}");
    }
}

#[test]
fn a_config_with_a_temperature_is_refused_at_load() {
    let g = load_guard();
    let body = "llm:\n  temperature: 0.5\n";
    let named = "unknown field `temperature`";

    let err = Config::load(target_with(body).path()).expect_err("in the target's file");
    assert!(err.to_string().contains(named), "got: {err}");

    unsafe { std::env::set_var("LOOPR_LLM__TEMPERATURE", "0.5") };
    let dir = TempDir::new().expect("tempdir");
    let result = Config::load(dir.path());
    unsafe { std::env::remove_var("LOOPR_LLM__TEMPERATURE") };
    let err = result.expect_err("in the environment");
    assert!(err.to_string().contains(named), "got: {err}");

    // The user's file is shared with other versions, so it is left out with a warning.
    write_user_config(&g, body);
    let message = skipped_user_config().expect("skipped").to_string();
    assert!(message.contains(named), "got: {message}");
}

#[test]
fn template_models_block_holds_the_default_tiers_and_no_temperature() {
    let _g = load_guard();
    let template = crate::commands::init::CONFIG_TEMPLATE;
    assert!(!template.contains("temperature"));

    let (_, rest) = template.split_once("# models:\n").expect("a models block");
    let (block, _) = rest.split_once("# llm:\n").expect("an llm block");
    let yaml: Vec<&str> = block.lines().filter_map(|line| line.strip_prefix("#     ")).collect();
    let body = format!("models:\n  {}\n", yaml.join("\n  "));
    let tiers: llm::ModelTiers = serde_yaml::from_str::<super::Config>(&body).expect("loads").models;
    let defaults = llm::ModelTiers::default();
    assert_eq!(yaml.len(), 3, "{body}");
    assert_eq!(
        (tiers.primary, tiers.lightweight, tiers.advisor),
        (defaults.primary, defaults.lightweight, defaults.advisor)
    );
}
