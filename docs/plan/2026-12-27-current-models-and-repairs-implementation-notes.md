# Implementation notes: The 5.6 models, and repairs that hold

## Phase 0: Ask the API

### Design decisions

- What counts as a try and which rows decide was written into `rules.md` in the evidence folder before the first paid call of questions 2 to 4.
- "The model that uses it" follows the new defaults: Sonnet 5.6 for the Decomposer and the Reviewer, Opus 5.6 for `answer`. The other model was asked too for `submit_breaks` and `answer`, because a config with `reviewer: advisor` and `audit.replacement` use them that way. Those two rows do not decide.
- `submit_decomposition` has no recorded request in the `riki` run, because a planning doc does not use it. The installed loopr v0.7.25 rendered two, for a local endpoint that saved the body and answered 400. The code of this branch is the same as v0.7.25.
- The conversations of questions 3 and 4 had to be made new. The recorded ones are from Sonnet 4.6 and have no thinking blocks. Each began with the recorded system prompt, tools and first message of a Work, and its tools ran in a copy of the repo, in a jail without a network.
- Before each call the script set the highest possible price of it aside, and it would have stopped at $9.50.

### Deviations

- The trace sorts the fields of a schema by name. For the strict tools the script put them back into the order of `required`, as `llm` sends them.
- The requests were not streamed, and loopr streams every call. So this phase says nothing about how `anthropic/stream.rs` puts thinking blocks together.
- The table of the problem said "Not tested" about the shortened conversation. It now names Phase 0.

### Tradeoffs

- The 10 tries of a tool spread over all its recorded requests vs. 10 times the same one: more kinds of requests, and fewer tries of each. Requests that ask again after a wrong answer are among them.
- One request per cell for two Works and two models vs. many repeats: the check of the API compares content, so a repeat of the same request says little.

### Open questions

None.

### Tests proven to fail

No test: this phase changes documentation only.

## Phase 1: The models and the config

### Design decisions

- The lowest layer is a YAML text, `ROLE_TIERS` in `crates/loopr/src/config.rs:Config::load`. It reads like the block in the doc, and every other layer is merged over it. `load` now always deserializes the merged value, so `apply_env_overrides` no longer returns whether it changed anything.
- The role defaults read `ModelTiers::default()` in `crates/agents/src/config.rs`, `crates/agents/src/auditor/config.rs` and `crates/llm/src/config.rs`. `audit_without_codex` does the same.
- The error of a too high `llm.max-tokens` names Haiku 4.5 and no tier: it is the model with the lowest limit. The models page of the API gives Haiku 5.5 a limit of 128,000.
- The text about `models:` in the template of `loopr init` is the draft's, plus the three refusals at the start.
- The prices of the draft were compared with `pricing.json` of clyde on 2026-12-28, data version of 2026-12-22. All fifteen numbers of the three new rows agree. `RATES_AS_OF` is that data version, as in the draft.

### Deviations

- The doc says that a config with `llm.temperature` is refused at load. In the target's file and in the environment it is. The user's file is left out as a whole with a warning, as for every unknown key.
- The Haiku checks of the Implementer and the Reviewer now run before those of the audit, in `resolve_model_tiers`. Before, the audit had a literal default, so the order did not matter. Now `models.primary` moves all of them, and the message has to name the coding role.
- Changes in tests of the paid live harnesses. `common/director.rs` names Opus 4.7 for the Director, which `live_director_retries` and `live_implementer_guidance` had from the default. The doc says that both keep it. The scripted twins of `live_auditor`, `live_file_requests` and `live_implementer_guidance` follow the new defaults, with their expected prices.
- Tests with a money limit moved their numbers with the new prices. In `audit_by_sentence` the caps count 23 and 15 calls instead of 22 and 14, because a conversation does not begin with less than a fixed 250,000 micros. In `auditor/round/tests.rs` the replacement is now named, Sonnet 4.6, so that its amounts stay what they test.

### Tradeoffs

- A layer in the loader vs. tier names in the role defaults: the doc's choice. A config that is built without the loader holds model ids.
- One test per startup check vs. one test for the three: each can be broken alone.

### Open questions

None.

### Tests proven to fail

```bite
[
  {
    "break": "a request carries a key named temperature",
    "file": "crates/llm/src/anthropic/converse.rs",
    "old": "    model: &'a str,\n",
    "new": "    #[serde(rename = \"temperature\")]\n    model: &'a str,\n",
    "run": "cargo test -p llm --test anthropic no_request_has_a_temperature",
    "tests": ["no_request_has_a_temperature"]
  },
  {
    "break": "the error of max-tokens names another model",
    "file": "crates/llm/src/config.rs",
    "old": "Haiku 4.5 cannot write a longer",
    "new": "Haiku 5.5 cannot write a longer",
    "run": "cargo test -p llm --lib the_error_of_a_too_high_max_tokens",
    "tests": ["the_error_of_a_too_high_max_tokens_names_haiku_4_5_and_no_default_tier"]
  },
  {
    "break": "an unknown key of llm is accepted",
    "file": "crates/llm/src/config.rs",
    "old": "#[serde(rename_all = \"kebab-case\", deny_unknown_fields, default)]",
    "new": "#[serde(rename_all = \"kebab-case\", default)]",
    "run": "cargo test -p llm --lib yaml_with_a_temperature_is_refused",
    "tests": ["yaml_with_a_temperature_is_refused"]
  },
  {
    "break": "an unknown key of llm is accepted at load",
    "file": "crates/llm/src/config.rs",
    "old": "#[serde(rename_all = \"kebab-case\", deny_unknown_fields, default)]",
    "new": "#[serde(rename_all = \"kebab-case\", default)]",
    "run": "cargo test -p loopr --lib a_config_with_a_temperature_is_refused_at_load",
    "tests": ["a_config_with_a_temperature_is_refused_at_load"]
  },
  {
    "break": "a default tier has no price",
    "file": "crates/telemetry/src/digest/cost.rs",
    "old": "\"claude-haiku-5-5\" => Some",
    "new": "\"claude-haiku-5-x\" => Some",
    "run": "cargo test -p llm --lib every_default_tier_has_a_price",
    "tests": ["every_default_tier_has_a_price"]
  },
  {
    "break": "the Director is on the primary tier",
    "file": "crates/loopr/src/config.rs",
    "old": "  director: { model: advisor }",
    "new": "  director: { model: primary }",
    "run": "cargo test -p loopr --lib one_change_of_a_tier_moves_every_role",
    "tests": ["one_change_of_a_tier_moves_every_role"]
  },
  {
    "break": "without a config the Director has the primary model",
    "file": "crates/loopr/src/config.rs",
    "old": "  director: { model: advisor }",
    "new": "  director: { model: primary }",
    "run": "cargo test -p loopr --lib without_any_config_the_roles_are_the_same",
    "tests": ["without_any_config_the_roles_are_the_same"]
  },
  {
    "break": "the Reviewer keeps its default when the tiers move",
    "file": "crates/loopr/src/config.rs",
    "old": "  reviewer: { model: primary }\n",
    "new": "",
    "run": "cargo test -p loopr --lib a_role_that_names_a_model_keeps_it",
    "tests": ["a_role_that_names_a_model_keeps_it"]
  },
  {
    "break": "the replacement may be the first reviewer",
    "file": "crates/agents/src/auditor/config.rs",
    "old": "if self.replacement == self.reviewers[0] {",
    "new": "if self.replacement.is_empty() {",
    "run": "cargo test -p loopr --lib a_models_block_with_one_model_for_primary_and_advisor",
    "tests": ["a_models_block_with_one_model_for_primary_and_advisor_stops_the_daemon"]
  },
  {
    "break": "Haiku is accepted for the roles",
    "file": "crates/loopr/src/config.rs",
    "old": "contains(\"haiku\")",
    "new": "contains(\"no-such-model\")",
    "run": "cargo test -p loopr --lib a_models_block_with_haiku_as_primary",
    "tests": ["a_models_block_with_haiku_as_primary_stops_the_daemon"]
  },
  {
    "break": "the prices are not checked when the audit is off",
    "file": "crates/agents/src/auditor/config.rs",
    "old": "if rate_for(model).is_none() {",
    "new": "if rate_for(model).is_none() && self.enabled {",
    "run": "cargo test -p loopr --lib a_models_block_with_an_unpriced_tier",
    "tests": ["a_models_block_with_an_unpriced_tier_of_the_audit_stops_the_daemon"]
  },
  {
    "break": "the template names the old advisor",
    "file": "crates/loopr/src/commands/init.rs",
    "old": "#     advisor: claude-opus-5-6",
    "new": "#     advisor: claude-opus-4-7",
    "run": "cargo test -p loopr --lib template_models_block_holds_the_default_tiers",
    "tests": ["template_models_block_holds_the_default_tiers_and_no_temperature"]
  }
]
```
