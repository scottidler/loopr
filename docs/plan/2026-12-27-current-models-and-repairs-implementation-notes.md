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

## Phase 2: Ask for the tool instead of forcing it

### Design decisions

- The sentence is added in `crates/llm/src/anthropic.rs:asking_for_the_call`, after an empty line, with the same words and the same `tool_choice` as in the 70 calls of Phase 0.
- `crates/llm/src/anthropic.rs:unfinished` reads the stop reasons that `complete_with_tool` and `complete_free` share. What only a tool has stands in `extract_tool_call`.
- `FatalReason::Refused` has a message beside the usage, as `SchemaValidation` does. The text reaches the reason of a stalled Plan, a failed review and a failed reviewer of the audit, so nobody has to read a debug dump of the variant there.
- `is_final` and `is_unreadable_reply` needed no change for a refusal: both name `SchemaValidation` alone.
- The Director stalls in `crates/agents/src/director.rs:DirectorSession::iterate`, where the call is made, with `stall_plan_and_need_help`. `run_director` never starts again after `NeedHelp`, and the runner of the daemon saves the stall when that write failed.
- Every use of `billed_usage` was read: `MeteredLlmClient` (all calls of the daemon, for `costs.jsonl` and the cap of a run), `Spend::billed` and `Spend::ask_director` (the cap of a Work), and the two calls of the Auditor (the cap of the audit). None of them needed a change.
- What each role does after a refusal, and the test for it:

| Role | Test |
|---|---|
| Decomposer | `a_refused_director_or_decomposer_stalls_the_plan_with_the_reason_and_its_cost`, `an_error_that_no_prompt_can_change_ends_it_at_once` |
| Implementer | `tool_loop_ends_when_the_model_refuses`, from before |
| Implementer, summary | `tool_loop_counts_an_unusable_reply_in_the_cost_cap`, now with a refusal too |
| Reviewer | `a_refused_verdict_fails_the_review_with_the_reason_and_is_not_asked_again`. The breaks: `an_error_of_the_api_is_not_asked_again`, now with a refusal too |
| Auditor | `a_refusal_costs_its_sentence_and_an_error_ends_the_reviewer` and `a_reviewer_of_the_branch_without_a_report_has_failed`, from before. The second opinion: `without_an_answer_that_counts_there_is_no_opinion`, now with a refusal too |
| Director | `a_refused_director_stalls_the_plan_and_makes_no_second_call`, and the first one in this table |

### Deviations

- The second table says that the Plan stalls when the Decomposer is refused. That is so for the call that makes the Works or the phases. When the call about the owners of the goals is refused, the Plan goes on without a second call, the first owners stand, and the audit is told. The code did this before for every error that ends that call, and its tests say that this call never costs a Plan. It was left.
- When a request for files is refused, the attempt of the Implementer ends with `LlmError`, and the Plan does not stall. That call is the Director's, but the table is about the Director's own run. It was so before for every error of the call, and a test now names the refusal.
- `complete_free` reads `model_context_window_exceeded` as `Truncated` too. The doc names only `refusal` for it. Today such a reply passes as a whole answer, which is the same fault, and the two calls share the code.
- The `limit` of `Truncated` is then the number of output tokens of the reply, not `llm.max-tokens`: the window had no more room, and the message to the model names that number.

### Tradeoffs

- The sentence is in the trace, as part of the user message. The span field `user_len` and the money that the Auditor sets aside before a call do not count its few bytes. Both see only what the caller sent.
- `disable_parallel_tool_use` for every tool vs. only for strict ones: Phase 0 tested it for all, and two calls with different input are an error anyway.

### Open questions

- Should a refused call about the owners of the goals stall the Plan as well? As built, the audit looks at those goals, and the phases that were paid for are kept.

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
    "break": "the request forces a tool again",
    "file": "crates/llm/src/anthropic.rs",
    "old": "kind: \"auto\"",
    "new": "kind: \"any\"",
    "run": "cargo test -p llm --test anthropic request",
    "tests": ["no_request_forces_a_tool", "request_body_shape_matches_messages_api"]
  },
  {
    "break": "the sentence is not at the end of the user message",
    "file": "crates/llm/src/anthropic.rs",
    "old": "content: asking_for_the_call(user, &tool.name)",
    "new": "content: user.to_string()",
    "run": "cargo test -p llm --test anthropic request_body_shape",
    "tests": ["request_body_shape_matches_messages_api"]
  },
  {
    "break": "a reply at max-tokens is not told apart",
    "file": "crates/llm/src/anthropic.rs",
    "old": "Some(\"max_tokens\") => max_tokens",
    "new": "Some(\"max_tokens_\") => max_tokens",
    "run": "cargo test -p llm --test anthropic stop_reason_max_tokens",
    "tests": ["stop_reason_max_tokens_maps_to_truncated"]
  },
  {
    "break": "a full context window is not told apart",
    "file": "crates/llm/src/anthropic.rs",
    "old": "Some(\"model_context_window_exceeded\") =>",
    "new": "Some(\"window_exceeded\") =>",
    "run": "cargo test -p llm --test anthropic stop_reason_context",
    "tests": ["stop_reason_context_window_exceeded_maps_to_truncated"]
  },
  {
    "break": "a refusal is not told apart",
    "file": "crates/llm/src/anthropic.rs",
    "old": "Some(\"refusal\") => {",
    "new": "Some(\"refused\") => {",
    "run": "cargo test -p llm --test anthropic stop_reason_refusal",
    "tests": ["stop_reason_refusal_is_final"]
  },
  {
    "break": "only `end_turn` speaks against a call",
    "file": "crates/llm/src/anthropic.rs",
    "old": "if stop_reason != \"tool_use\" {",
    "new": "if stop_reason == \"end_turn\" {",
    "run": "cargo test -p llm --test anthropic asked_again",
    "tests": ["stop_reason_schema_enforcement_failed_is_asked_again", "any_other_stop_reason_is_asked_again_and_named"]
  },
  {
    "break": "a refused reply with text is a whole answer",
    "file": "crates/llm/src/anthropic.rs",
    "old": "Some(\"refusal\") => {",
    "new": "Some(\"refused\") => {",
    "run": "cargo test -p llm --test free free_reply",
    "tests": ["free_reply_that_was_refused_or_filled_the_window_is_not_a_whole_one"]
  },
  {
    "break": "a broken schema counts as end_turn in a conversation",
    "file": "crates/llm/src/anthropic/converse.rs",
    "old": "\"schema_enforcement_failed\"",
    "new": "\"schema_broken\"",
    "run": "cargo test -p llm --test converse a_reply_that_broke_its_schema",
    "tests": ["a_reply_that_broke_its_schema_is_an_error_that_carries_its_usage"]
  },
  {
    "break": "a refusal carries no usage",
    "file": "crates/llm/src/error.rs",
    "old": "FatalReason::SchemaValidation { usage, .. } | FatalReason::Refused { usage, .. } => Some(usage)",
    "new": "FatalReason::SchemaValidation { usage, .. } => Some(usage)",
    "run": "cargo test -p llm --test converse a_refused_reply",
    "tests": ["a_refused_reply_counts_towards_the_cost_of_its_plan"]
  },
  {
    "break": "a refusal carries no usage",
    "file": "crates/llm/src/error.rs",
    "old": "FatalReason::SchemaValidation { usage, .. } | FatalReason::Refused { usage, .. } => Some(usage)",
    "new": "FatalReason::SchemaValidation { usage, .. } => Some(usage)",
    "run": "cargo test -p agents --lib tool_loop_counts_an_unusable_reply",
    "tests": ["tool_loop_counts_an_unusable_reply_in_the_cost_cap"]
  },
  {
    "break": "a refusal carries no usage",
    "file": "crates/llm/src/error.rs",
    "old": "FatalReason::SchemaValidation { usage, .. } | FatalReason::Refused { usage, .. } => Some(usage)",
    "new": "FatalReason::SchemaValidation { usage, .. } => Some(usage)",
    "run": "cargo test -p agents --lib without_an_answer_that_counts",
    "tests": ["without_an_answer_that_counts_there_is_no_opinion"]
  },
  {
    "break": "a refusal is a reply to ask again about",
    "file": "crates/agents/src/reply.rs",
    "old": "Err(e) => Err(e),",
    "new": "Err(_) => Ok((Reply::Whole(String::new()), Usage::default())),",
    "run": "cargo test -p agents --lib a_refused_verdict",
    "tests": ["a_refused_verdict_fails_the_review_with_the_reason_and_is_not_asked_again"]
  },
  {
    "break": "the Director starts again after a refusal",
    "file": "crates/agents/src/director.rs",
    "old": "reason: FatalReason::Refused { message, .. },",
    "new": "reason: FatalReason::Auth(message),",
    "run": "cargo test -p agents --lib a_refused_director",
    "tests": ["a_refused_director_stalls_the_plan_and_makes_no_second_call"]
  },
  {
    "break": "the Director of a daemon starts again after a refusal",
    "file": "crates/agents/src/director.rs",
    "old": "reason: FatalReason::Refused { message, .. },",
    "new": "reason: FatalReason::Auth(message),",
    "run": "cargo test -p loopr --test director_reconcile a_refused_director",
    "tests": ["a_refused_director_or_decomposer_stalls_the_plan_with_the_reason_and_its_cost"]
  },
  {
    "break": "the Decomposer asks again after a refusal",
    "file": "crates/llm/src/error.rs",
    "old": "!matches!(reason, FatalReason::SchemaValidation { .. })",
    "new": "matches!(reason, FatalReason::ConfigInvalid(_) | FatalReason::BadRequest(_) | FatalReason::Auth(_))",
    "run": "cargo test -p loopr --test director_reconcile a_refused_director",
    "tests": ["a_refused_director_or_decomposer_stalls_the_plan_with_the_reason_and_its_cost"]
  },
  {
    "break": "the calls of the Decomposer go on after a refusal",
    "file": "crates/llm/src/error.rs",
    "old": "!matches!(reason, FatalReason::SchemaValidation { .. })",
    "new": "matches!(reason, FatalReason::ConfigInvalid(_) | FatalReason::BadRequest(_) | FatalReason::Auth(_))",
    "run": "cargo test -p decomposer --lib that_no_prompt_can_change",
    "tests": ["an_error_that_no_prompt_can_change_ends_it_at_once", "after_an_error_that_no_prompt_can_change_the_first_owners_stand_at_once"]
  }
]
```

## Decision after Phase 2: a refused call about the owners of the goals

- It does not stall the Plan. The doc's table about refusals said that for the whole Decomposer, and the table above it said that this call never costs a Plan. The phases are already paid for, and the audit is told about a goal without an answer.
- The doc now has a row of its own for this call, and one for the Director's answer about files. The code did not change.

## Phase 3: Shorten a conversation without old thinking

### Design decisions

- The rule for both ways to shorten is one function, `Conversation::remove_thinking` in `crates/agents/src/conversation.rs`. It goes over all messages. A blank summary counts as a failed one, so it is covered too.
- `Reply::new` works in this order: the request that was cut off goes, then blank text with the thinking after it, then thinking at the end. So a reply that had only thinking is empty, and every message of the model keeps at least one other block. That is why `remove_thinking` never leaves an empty message.
- `Older::text` leaves out the whole thinking block, not only its signature, as the doc says.
- The scripted models of the Implementer and of the Auditor now act as the API does. `conversation/signature.rs`, for tests only, gives each thinking block a signature over everything before it, and checks all of them at every call. So each scripted attempt with thinking tests the rule, not only the one that is named after it.

### Deviations

- `Reply::new` drops thinking at the end of every reply, and the doc says it only for a reply with nothing else. The same step covers both. A reply that is cut off while it thinks after some text ends in a thinking block that may have no whole signature. Nothing comes after it in the reply, so no other block depends on it. Phase 0 did not ask the API about such a reply.

### Tradeoffs

- Callers of `Reply::new` are the Implementer (`implementer/rounds.rs`) and the Auditor (`auditor/look.rs`), and `Conversation::older` has the Implementer only. The Auditor needed no change: after a reply that adds no message, it always adds a text to the last user message.
- Input of a tool that is not an object goes back to the API as `{}`. Thinking after such a request in the same reply would be bound to the input as the model wrote it. The doc does not name this case and I did not test it, so I left it as it is.
- The test with 1,000 random conversations now has thinking in them and checks the signatures before every reply. It takes 2.6 seconds.

### Open questions

None.

### Tests proven to fail

```bite
[
  {
    "break": "thinking stays after a summary",
    "file": "crates/agents/src/conversation.rs",
    "old": "conversation.messages.drain(1..self.end);\n        conversation.remove_thinking();",
    "new": "conversation.messages.drain(1..self.end);",
    "run": "cargo test -p agents --lib -- a_shortened_conversation_has_no_thinking each_request_continues_the_one_before_except_after_a_summary conversation_is_always_valid_in_1000_random_ones",
    "tests": [
      "a_shortened_conversation_has_no_thinking",
      "each_request_continues_the_one_before_except_after_a_summary",
      "conversation_is_always_valid_in_1000_random_ones"
    ]
  },
  {
    "break": "thinking stays when a summary failed",
    "file": "crates/agents/src/conversation.rs",
    "old": "conversation.remove_thinking();\n        conversation.wait_until",
    "new": "conversation.wait_until",
    "run": "cargo test -p agents --lib -- a_shortened_conversation_has_no_thinking each_request_continues_the_one_before_except_after_a_summary conversation_is_always_valid_in_1000_random_ones",
    "tests": [
      "a_shortened_conversation_has_no_thinking",
      "each_request_continues_the_one_before_except_after_a_summary",
      "conversation_is_always_valid_in_1000_random_ones"
    ]
  },
  {
    "break": "only one of the two kinds of thinking is known",
    "file": "crates/agents/src/conversation.rs",
    "old": "Some(\"thinking\" | \"redacted_thinking\")",
    "new": "Some(\"thinking\")",
    "run": "cargo test -p agents --lib -- a_shortened_conversation_has_no_thinking a_reply_with_only_thinking_adds_no_message",
    "tests": [
      "a_shortened_conversation_has_no_thinking",
      "a_reply_with_only_thinking_adds_no_message"
    ]
  },
  {
    "break": "thinking at the end of a reply stays",
    "file": "crates/agents/src/conversation.rs",
    "old": "while content.last().is_some_and(is_thinking)",
    "new": "while content.is_empty() && content.last().is_some_and(is_thinking)",
    "run": "cargo test -p agents --lib -- a_reply_with_only_thinking_adds_no_message a_reply_loses_thinking_only_at_its_end_and_after_blank_text a_reviewer_that_only_thinks_is_told_and_goes_on",
    "tests": [
      "a_reply_with_only_thinking_adds_no_message",
      "a_reply_loses_thinking_only_at_its_end_and_after_blank_text",
      "a_reviewer_that_only_thinks_is_told_and_goes_on"
    ]
  },
  {
    "break": "thinking after blank text stays",
    "file": "crates/agents/src/conversation.rs",
    "old": "after_blank_text |= is_blank;",
    "new": "after_blank_text &= is_blank;",
    "run": "cargo test -p agents --lib -- a_reply_loses_thinking_only_at_its_end_and_after_blank_text each_request_continues_the_one_before_except_after_a_summary",
    "tests": [
      "a_reply_loses_thinking_only_at_its_end_and_after_blank_text",
      "each_request_continues_the_one_before_except_after_a_summary"
    ]
  },
  {
    "break": "the text for a summary has the thinking",
    "file": "crates/agents/src/conversation.rs",
    "old": ".iter().filter(|block| !is_thinking(block))",
    "new": ".iter()",
    "run": "cargo test -p agents --lib -- the_text_for_a_summary_has_no_thinking each_request_continues_the_one_before_except_after_a_summary",
    "tests": [
      "the_text_for_a_summary_has_no_thinking",
      "each_request_continues_the_one_before_except_after_a_summary"
    ]
  }
]
```

## Phase 4: Room for thinking
### Design decisions
- `llm.max-tokens` is 32,000, `LONG_REPLY_TOKENS` 8,000, `BYTES_PER_TOKEN` 2: `LlmConfig::default` and `auditor/look.rs`. `compact-at-tokens` stays.
- The two time limits are made in one function, `time_limits` in `llm/src/anthropic.rs`, which the client and the test both use. It gives 860 s of silence and 1,720 s for a call at 32,000, as the doc says, so the doc's sentence stays.
- The comment of `BRIEFS_MAX_WORDS` in `decomposer/src/frame.rs` names the new default. The number of words stays.
- Money limits in tests moved because a call of an Auditor now sets aside 8,000 tokens of reply, twice what a scripted reply of 4,000 costs. Before, it set aside about one such reply.
  - `the_money_ends_the_audit_in_the_middle_of_a_sentence`: 7 calls of money to 8. The reviewer is told to report after the fifth call again.
  - `a_look_at_the_branch_that_was_cut_off_counts_only_for_what_it_reported`: 3 to 4. With 3, the report call no longer fits.
  - `no_call_begins_without_the_money_for_it`: 4 to 5. It passed with 4, but then the limit was reached before the long output, which the test is about.
  - `without_an_answer_that_counts_there_is_no_opinion`: $0.15 to $0.25. The first call has to fit and a second one must not.
  - The money tests in `crates/loopr/tests` pass unchanged.
- Test literals of 20,000 that are a script's own value stay: the usage of a cut-off reply, and the longest reply of the offline budgets of the paid tests. They do not claim to be the default. The request body in `llm/tests/converse.rs` does, and it says 32,000 now.
### Deviations
- None.
### Tradeoffs
- A `time_limits` function vs a test of `scaled_timeout_secs` and the factor apart: only the function fails when the client's limit for a whole call changes.
### Open questions
- None.
### Tests proven to fail

```bite
[
  {
    "break": "the default reply limit is the old one",
    "file": "crates/llm/src/config.rs",
    "old": "max_tokens: 32_000,",
    "new": "max_tokens: 20_000,",
    "run": "cargo test -p llm --lib -- the_default_max_tokens_gives_860s_of_silence_and_1720s_for_a_call default_values",
    "tests": [
      "the_default_max_tokens_gives_860s_of_silence_and_1720s_for_a_call",
      "default_values"
    ]
  },
  {
    "break": "a whole call may take three silences",
    "file": "crates/llm/src/anthropic.rs",
    "old": "const CALL_LIMIT_IN_SILENCES: u32 = 2;",
    "new": "const CALL_LIMIT_IN_SILENCES: u32 = 3;",
    "run": "cargo test -p llm --lib -- the_default_max_tokens_gives_860s_of_silence_and_1720s_for_a_call",
    "tests": ["the_default_max_tokens_gives_860s_of_silence_and_1720s_for_a_call"]
  },
  {
    "break": "three bytes to a token",
    "file": "crates/agents/src/auditor/look.rs",
    "old": "const BYTES_PER_TOKEN: u64 = 2;",
    "new": "const BYTES_PER_TOKEN: u64 = 3;",
    "run": "cargo test -p agents --lib -- what_a_call_can_cost_counts_two_bytes_to_a_token_and_a_long_reply",
    "tests": ["what_a_call_can_cost_counts_two_bytes_to_a_token_and_a_long_reply"]
  },
  {
    "break": "the audit sets aside the old reply",
    "file": "crates/agents/src/auditor/look.rs",
    "old": "const LONG_REPLY_TOKENS: u64 = 8_000;",
    "new": "const LONG_REPLY_TOKENS: u64 = 4_000;",
    "run": "cargo test -p agents --lib -- what_a_call_can_cost_counts_two_bytes_to_a_token_and_a_long_reply without_an_answer_that_counts_there_is_no_opinion",
    "tests": [
      "what_a_call_can_cost_counts_two_bytes_to_a_token_and_a_long_reply",
      "without_an_answer_that_counts_there_is_no_opinion"
    ]
  },
  {
    "break": "the template of loopr init names the old limit",
    "file": "crates/loopr/src/commands/init.rs",
    "old": "#     max-tokens: 32000",
    "new": "#     max-tokens: 20000",
    "run": "cargo test -p loopr --lib -- template_names_the_default_and_the_limit_of_max_tokens",
    "tests": ["template_names_the_default_and_the_limit_of_max_tokens"]
  }
]
```

## Phase 5: One paid run with 5.6

### Design decisions

- The run folder is new: `~/.local/share/loopr/evidence/riki-run-5-6-20261228`. `target` is a fresh clone of the trial's target at `e6f3abc`, with only `main` and no remote. `bin/built-from.txt` has the commit and the checksum of the binary.
- The roles were read before the run by a small program outside the repo that calls `Config::load` in the jail, on the same config. The daemon was started and stopped once in a copy of the folder, without the key.
- The numbers come from the trace (`trace.jsonl`), `costs.jsonl` and `audits.jsonl`. The same script gave the known numbers for the run of 2026-12-27 first: 399 calls, 13 with a forced tool, $13.11.
- The trace writes only the new messages of a conversation. After it was shortened, it writes all of them. That is how the table can say what was left of the thinking.

### Deviations

- None. No constant changed, because no pass rule asked for it.

### Tradeoffs

- "No model is named" is taken at its word, so the Reviewer ran on Sonnet 5.6. In the trial and in the run of the day before it was on Opus. The run tests the defaults, and its cost for the Reviewer cannot be compared with the earlier one.

### Open questions

- None.

### Tests proven to fail

- Only the doc and these notes change, so there is no block.

## Phase 6: The trial, before any of Part 2 is built

**Not passed.** The test writer passes 0 of 5 tries for `riki` and 4 of 5 for `whitespace`. The Director passes 5 of 5 of set B. By the rule of the phase the build stops. It cost $7.77 ($6.85 and $0.92). The numbers of every try are in the planning doc, and everything else is in `~/.local/share/loopr/evidence/repair-trial-20261228`.

### Design decisions

- The correct version for `riki` begins at `1c0fee7`, not at `8c5ea70`, and passes the suite of `riki` unchanged. `browser_message` keeps its signature there, so that a set which calls it anyway can still be accepted.
- That version also keeps the remote's carriage returns and cuts git's last line where no line end stands before it. Tests that are right should not fail on it.
- The wrong repair for `whitespace` is the shortest one that fixes the reported case, keeps the suite green and breaks something that worked. Two more are recorded, so that the outcome does not hang on one choice.
- A set names lines for an existing file (`after_line`, `lines`) and does not send the whole file. Then it can only gain lines, and git can merge them into another version.
- `is_test_file` in the scripts takes names that end with `_tests`. The product does not yet. That was for Phase 9.
- A rejection counts only when the test panicked at an assertion or a `panic!` in a test file.
- The writer had 60 rounds, as the look at the whole branch has, and not the 20 of a group of sentences. No try used more than 8.

### Deviations

- **The rules were committed after the first paid call, not before.** I sent the commit and the start of the trial together. A hook stopped the commit, and the trial began. The text and the frozen scripts were on disk before the first call. The doc has the times, and the commit says it.
- The preparation words the Director's rule more strictly than the phase does. The doc shows both counts, 5 of 5 and 2 of 5.
- The Director got no locked tests, because that run had none.
- `otto ci` and `plan-bite` are for a phase that passed. This commit is a docs commit without a phase line.

### Tradeoffs

- Five tries at the same time and the grading one after the other vs. all at once: some tests of `riki` depend on the time, and no suite had to run a second time.
- One prompt that was not changed after the first try vs. improving it: the rules of the phase, and a second prompt would be fitted to the case that failed.

### Open questions

- What is left of Part 2? The writer took loopr's wrong repair for the right one in all five tries for `riki`, so its tests would have let it through.
- The Director answered `repair` in all ten tries and never `design`. In set B it says that the plan can stay. Does the plan of `riki` count as the cause at all, as the problem statement says?

### Tests proven to fail

No test: this phase changes documentation only.

## Phase 6: Outcome and Scott's decision

### Design decisions
- Part 2 is now the Director after a failed repair, without tests before the repair (2026-12-28, Scott). Phases 7 to 10 replace the old Phases 7 to 12. The old text is at `1f704b7a`.

### Deviations
- The success criterion of this phase demanded that both trials pass, and it FAILED. It was changed after Scott's decision, and the doc shows both forms. The numbers and the rules of the trial were not touched.

### Tradeoffs
- The Director's trial counts 5 of 5 by the rule of the phase and 2 of 5 by the stricter reading. Phase 10 counts both again on the product's own prompt.

### Open questions
None.

### Tests proven to fail
None. This phase has only documentation.

## Phase 7: Ask the Director

### Design decisions

- `ask_director` returns the answer and does not write it into the audit: `crates/agents/src/auditor/direction.rs`. The caller has to check first that nothing has changed meanwhile. Only the cost and the end of the call are saved, the cost after every call and before anybody reads the reply.
- `NoDirection` keeps `OutOfMoney` apart from `Failed`: after a higher limit the same question can be asked, and Phase 8 needs to tell the two apart.
- `RepairHistory` in `context` is all that Phase 8 has to collect: the earlier audits, each with the change up to the next one, the given-up repairs with the last review of each Bundle, the allowed files and the number of repairs left. The number includes the repair that the answer would order.
- The allowed files have the form of `Work.files`, so an empty list means every file, as for a Work without files. Test files are always allowed.
- `ReviewerJob::is_look`: the end of an audit (`round/conclusion.rs`) left out only `Confirmation`, so an answer of the Director would have counted as a reviewer that finished.
- A finding that an earlier audit had too is shown with its new runs and a reference to its script, and not with the whole script again.
- The paid question with one tool (`opinion.rs:send`) is shared with the questions about the plan.
- All that is wrong with an answer is told at once, because there are only 3 calls.
- `auditor::changes` is public now, so that Phase 8 makes the diffs with the function and the cap of the audit.

### Deviations

- The success criterion wants a refusal for "a file that no Work had". A test file that no Work had is allowed, because the plan says so in the same section.
- The prompt also says that `design` is right when the cause is in a file that no repair may change. The trial's prompt did not have it. The plan names it as the way out.

### Tradeoffs

- A field of another answer, such as a `question` beside `repair`, is not read and does not make the answer wrong. Refusing it would cost a call, and `answer` says what is meant.
- When the Director is asked again, it reads what is wrong and not its earlier answer, as with the questions about the plan.
- The message has no cap as a whole. The plan leaves that open on purpose.

### Open questions

None.

### Tests proven to fail

```bite
[
  {
    "break": "the question to the Director counts as a look at the branch",
    "file": "crates/domain/src/audit.rs",
    "old": "            Self::Sentences | Self::Branch | Self::Fix => true,\n            Self::Confirmation | Self::Direction => false,",
    "new": "            Self::Sentences | Self::Branch | Self::Fix | Self::Direction => true,\n            Self::Confirmation => false,",
    "run": "cargo test -p domain --lib audit",
    "tests": [
      "audit::tests::a_question_to_the_director_is_paid_for_and_is_no_look"
    ]
  },
  {
    "break": "an old row of an audit without directions is refused",
    "file": "crates/domain/src/audit.rs",
    "old": "    #[serde(default)]\n    pub directions: Vec<Direction>,",
    "new": "    pub directions: Vec<Direction>,",
    "run": "cargo test -p domain --lib audit",
    "tests": [
      "audit::tests::a_row_with_the_required_fields_alone_loads"
    ]
  },
  {
    "break": "the answers are not stored under their names",
    "file": "crates/domain/src/direction.rs",
    "old": "#[serde(rename_all = \"kebab-case\", deny_unknown_fields)]",
    "new": "#[serde(deny_unknown_fields)]",
    "run": "cargo test -p domain --lib audit",
    "tests": [
      "audit::tests::an_audit_keeps_the_answers_of_the_director"
    ]
  },
  {
    "break": "the direction of a repair is not stored",
    "file": "crates/domain/src/work.rs",
    "old": "    #[serde(default)]\n    pub direction: Option<usize>,",
    "new": "    #[serde(default, skip_serializing)]\n    pub direction: Option<usize>,",
    "run": "cargo test -p domain --test work direction",
    "tests": [
      "a_work_from_before_the_direction_loads_and_a_repair_keeps_its_own"
    ]
  },
  {
    "break": "the end of the question counts for the audit",
    "file": "crates/agents/src/auditor/round/conclusion.rs",
    "old": "filter(|r| r.job.is_look())",
    "new": "filter(|r| r.job != ReviewerJob::Confirmation)",
    "run": "cargo test -p agents --lib auditor::round::conclusion",
    "tests": [
      "auditor::round::conclusion::tests::an_answer_of_the_director_is_no_look"
    ]
  },
  {
    "break": "only the last audit is shown",
    "file": "crates/context/src/director/direction.rs",
    "old": "                .map(|audit| shown(audit, &audits, request.items))",
    "new": "                .skip(audits.len() - 1)\n                .map(|audit| shown(audit, &audits, request.items))",
    "run": "cargo test -p context --lib director::direction",
    "tests": [
      "director::direction::tests::it_shows_the_findings_of_all_rounds_and_the_change_between_them"
    ]
  },
  {
    "break": "a list of files passes for the diff",
    "file": "crates/context/src/director/direction.rs",
    "old": "The diff is too long to show here. ",
    "new": "",
    "run": "cargo test -p context --lib director::direction",
    "tests": [
      "director::direction::tests::a_change_that_is_too_long_is_a_list_of_files"
    ]
  },
  {
    "break": "the issues of a review are left out",
    "file": "crates/context/src/director/direction.rs",
    "old": "    reasons.iter().map(issue).collect()",
    "new": "    reasons.iter().take(0).map(issue).collect()",
    "run": "cargo test -p context --lib director::direction",
    "tests": [
      "director::direction::tests::a_repair_that_was_given_up_shows_how_each_attempt_ended"
    ]
  },
  {
    "break": "an overruled finding seems to block",
    "file": "crates/context/src/director/direction.rs",
    "old": "    match &finding.dismissed {",
    "new": "    match &None::<String> {",
    "run": "cargo test -p context --lib director::direction",
    "tests": [
      "director::direction::tests::a_finding_says_why_it_blocks_or_not"
    ]
  },
  {
    "break": "the question of a design is not shown",
    "file": "crates/context/src/director/direction.rs",
    "old": "(\"design\", None, Default::default(), Some(question))",
    "new": "(\"design\", None, Default::default(), Some(question).filter(|q| q.is_empty()))",
    "run": "cargo test -p context --lib director::direction",
    "tests": [
      "director::direction::tests::a_question_and_the_end_are_among_the_earlier_answers"
    ]
  },
  {
    "break": "the prompt does not ask for the neighbouring inputs",
    "file": "crates/context/prompts/agents/director/direction.pmt",
    "old": ", and the neighbouring ones, which worked before and which this repair could break",
    "new": "",
    "run": "cargo test -p context --lib director::direction",
    "tests": [
      "director::direction::tests::the_rules_ask_for_the_cause_first_and_for_the_neighbouring_inputs"
    ]
  },
  {
    "break": "a file that no Work had is allowed",
    "file": "crates/agents/src/auditor/direction.rs",
    "old": "        .filter(|file| !is_test_file(file))",
    "new": "        .filter(|file| is_test_file(file))",
    "run": "cargo test -p agents --lib auditor::direction",
    "tests": [
      "auditor::direction::tests::each_answer_is_read_and_names_what_was_open",
      "auditor::direction::tests::an_answer_that_does_not_count_is_asked_for_again_with_the_reason"
    ]
  },
  {
    "break": "a missing field counts",
    "file": "crates/agents/src/auditor/direction.rs",
    "old": "        if text.is_empty() {",
    "new": "        if text == \"none\" {",
    "run": "cargo test -p agents --lib auditor::direction",
    "tests": [
      "auditor::direction::tests::an_answer_that_does_not_count_is_asked_for_again_with_the_reason"
    ]
  },
  {
    "break": "the Director is asked twice at most",
    "file": "crates/agents/src/auditor/direction.rs",
    "old": "const TRIES: u32 = 3;",
    "new": "const TRIES: u32 = 2;",
    "run": "cargo test -p agents --lib auditor::direction",
    "tests": [
      "auditor::direction::tests::after_the_third_answer_the_caller_gets_the_last_reason"
    ]
  },
  {
    "break": "the cost of a question is not counted",
    "file": "crates/agents/src/auditor/opinion.rs",
    "old": "        audit.reviewer(model, job).spent_micros += price(usage, model);",
    "new": "        audit.reviewer(model, job).spent_micros += price(usage, model) * 0;",
    "run": "cargo test -p agents --lib auditor::direction",
    "tests": [
      "auditor::direction::tests::after_the_third_answer_the_caller_gets_the_last_reason",
      "auditor::direction::tests::a_refusal_or_an_error_of_the_model_is_not_asked_again"
    ]
  },
  {
    "break": "nobody asks whether the money lasts",
    "file": "crates/agents/src/auditor/opinion.rs",
    "old": "    if !can_pay(audit, deps.config.max_spent_micros, reserve) {",
    "new": "    if !can_pay(audit, u64::MAX, reserve) {",
    "run": "cargo test -p agents --lib auditor::direction",
    "tests": [
      "auditor::direction::tests::without_the_money_for_it_no_call_is_made"
    ]
  },
  {
    "break": "a Plan that has left its audit is asked about",
    "file": "crates/agents/src/auditor/opinion.rs",
    "old": "        Permit::PlanLeft => return Err(Stop::PlanLeft),",
    "new": "        Permit::PlanLeft => {}",
    "run": "cargo test -p agents --lib auditor::direction",
    "tests": [
      "auditor::direction::tests::nobody_is_asked_without_a_permit"
    ]
  },
  {
    "break": "a diff above the cap is shown whole",
    "file": "crates/agents/src/auditor/changes.rs",
    "old": "    if diff.len() <= cap {",
    "new": "    if diff.len() >= cap {",
    "run": "cargo test -p agents --lib auditor::direction",
    "tests": [
      "auditor::direction::tests::the_director_reads_the_change_between_the_audits_or_its_files"
    ]
  },
  {
    "break": "the cost of the Director is shown as that of a reviewer",
    "file": "crates/loopr/src/summary/audit.rs",
    "old": "the Director, only asked what follows a failed repair, no look at the code",
    "new": "sentence by sentence",
    "run": "cargo test -p loopr --lib summary::audit",
    "tests": [
      "summary::audit::tests::a_reviewer_shows_its_job_its_end_and_its_cost"
    ]
  }
]
```

## Phase 8: Give up, ask, and repair again

### Design decisions

- When loopr gives a repair up is decided in `domain`: `Work::given_up` for the first three rows, `GivenUp::by_the_director` for the last one. Both ask first whether the failure is about the attempt (`FailureCause::is_about_the_attempt`), without a wildcard, so a new cause has to decide. The kinds of a failed integration are names from `integrator`, and a test there holds the two together.
- `WorkSpawner::give_up_repair` is awaited and says whether the Work was moved. `DaemonContext::give_up_repair` only writes `Abandoned` and removes the worktree. The runner that called it goes on, so the audit always begins again in `advance`, and a red check always runs once more there.
- The reason is in `Work.failure_reason`, the field for `Abandoned`. `blocked_reason` and `blocked_cause` belong together and still say how the last attempt ended.
- `next_step` takes the `AuditConfig`. The table is `step.rs:after_a_finding`, one line per row.
- `direct.rs:CostDesk` saves the cost of the question into the stored audit, under the lock of a dismissal. With the desk of the reviewers, a dismissal during the call would have made the write stale and stalled the Plan.
- A repair that the Director orders also keeps the files of the last repair, because `files` names only what that one could not change. An empty list, which allows every file, stays empty.
- The repairs are sorted by the round of their audit and the place of their answer (`step.rs:repairs`), not by the store.
- The models and the target of `tests/final_audit.rs` are in `tests/common/repaired.rs` now, for both test files.

### Deviations

- A third place asks whether a repair is over: the order of a retry in `director.rs`. An attempt can end after the start of the pass and before the state is built. The model then sees it Blocked and orders a retry, which the running Director may not order. The end-to-end test found it.
- The kind `update` of a failed integration gives nothing up either. It is the store under another name: the status of the Bundle could not be saved.
- `DependencyGaveUp` is among the causes that give nothing up. No repair has a dependency, and the list of the plan does not name it.
- The Director's call has the role `director` in the trace, and the time limit of an audit (`audit.time-limit-secs`). The plan names neither.

### Tradeoffs

- A Plan that stalled because no answer counted asks again after a revival, and pays again. There is no answer to save, and the plan asks for a stall without a new call only after `design` and `give-up`.
- With a repair that is over, the runner and the first pass of the Director do the same work. The plan names both places, and the second look costs one read.
- When git does not have an audited commit any more, the change is shown to the Director as "nothing that can be shown here", and the Plan does not stall.

### Open questions

None.

### Tests proven to fail

```bite
[
  {
    "break": "one more attempt than the limit is waited for",
    "file": "crates/domain/src/stop.rs",
    "old": "if self.attempt_count >= max_attempts {",
    "new": "if self.attempt_count > max_attempts {",
    "run": "cargo test -p domain --lib stop",
    "tests": [
      "stop::tests::a_repair_whose_attempts_are_used_up_is_given_up"
    ]
  },
  {
    "break": "the same failure twice gives nothing up",
    "file": "crates/domain/src/stop.rs",
    "old": "Some(NoRetry::SameFailure { first, second }) => Some(",
    "new": "Some(NoRetry::SameFailure { first, second }) if first == second => Some(",
    "run": "cargo test -p domain --lib stop",
    "tests": [
      "stop::tests::a_repair_that_failed_twice_the_same_way_is_given_up"
    ]
  },
  {
    "break": "an Implementer that asks for help is not heard",
    "file": "crates/domain/src/stop.rs",
    "old": "_ if self.blocked_cause == Some(FailureCause::AskedForHelp)",
    "new": "_ if self.blocked_cause == Some(FailureCause::NoToolUsed)",
    "run": "cargo test -p domain --lib stop",
    "tests": [
      "stop::tests::a_repair_whose_implementer_asked_for_help_is_given_up"
    ]
  },
  {
    "break": "a call for help gives a repair up beside other open Works",
    "file": "crates/domain/src/stop.rs",
    "old": "(open.next()?, open.next())",
    "new": "(open.next()?, None::<&Work>)",
    "run": "cargo test -p domain --lib stop",
    "tests": [
      "stop::tests::a_repair_is_given_up_when_the_running_director_asks_for_help"
    ]
  },
  {
    "break": "only git can fail without the fault of the Bundle",
    "file": "crates/domain/src/cause.rs",
    "old": "!NOT_ABOUT_THE_BUNDLE.contains(&kind)",
    "new": "kind != \"git\"",
    "run": "cargo test --no-fail-fast -p domain -p integrator --lib -- says_nothing_about_the_repair not_the_fault_of_a_bundle",
    "tests": [
      "stop::tests::a_failure_that_says_nothing_about_the_repair_gives_nothing_up",
      "error::tests::what_is_not_the_fault_of_a_bundle_gives_no_repair_up"
    ]
  },
  {
    "break": "a pass does not look for repairs that are over",
    "file": "crates/agents/src/director.rs",
    "old": "work.given_up(deps.config.max_work_attempts) {\n                // Boxed",
    "new": "work.given_up(u32::MAX) {\n                // Boxed",
    "run": "cargo test -p agents --lib director::tests::repairs",
    "tests": [
      "director::tests::repairs::each_pass_begins_with_the_repairs_that_are_over",
      "director::tests::repairs::a_repair_that_could_not_be_given_up_ends_the_pass_before_the_model_is_asked"
    ]
  },
  {
    "break": "a call for help ends the other way round",
    "file": "crates/agents/src/director.rs",
    "old": "&& Box::pin(give_up_repair(deps, work, why)).await?",
    "new": "&& !Box::pin(give_up_repair(deps, work, why)).await?",
    "run": "cargo test -p agents --lib director::tests::repairs",
    "tests": [
      "director::tests::repairs::a_call_for_help_gives_up_the_repair_when_nothing_else_is_open",
      "director::tests::repairs::a_call_for_help_stalls_the_plan_in_every_other_case"
    ]
  },
  {
    "break": "a retry of a repair that is over is ordered",
    "file": "crates/agents/src/director.rs",
    "old": "work.given_up(deps.config.max_work_attempts) {\n                        Box",
    "new": "work.given_up(deps.config.max_work_attempts).filter(|_| false) {\n                        Box",
    "run": "cargo test -p agents --lib director::tests::repairs",
    "tests": [
      "director::tests::repairs::a_retry_of_a_repair_that_is_over_gives_it_up"
    ]
  },
  {
    "break": "a Director that nobody asks needs a price too",
    "file": "crates/agents/src/auditor/config.rs",
    "old": "self.enabled && self.max_repairs > 0 && rate_for(model)",
    "new": "self.enabled && rate_for(model)",
    "run": "cargo test --no-fail-fast -p loopr --lib --test validation_gate -- the_director_of_the_repairs a_director_without_a_price",
    "tests": [
      "config::tests::the_director_of_the_repairs_needs_a_price",
      "a_director_without_a_price_refuses_daemon_start"
    ]
  },
  {
    "break": "a question may use the money of the next audit",
    "file": "crates/agents/src/auditor/config.rs",
    "old": "micros(self.max_cost_usd - self.next_round_cost_usd)",
    "new": "micros(self.max_cost_usd)",
    "run": "cargo test -p loopr --lib config::tests",
    "tests": [
      "config::tests::a_repair_and_its_question_leave_the_money_of_the_next_audit"
    ]
  },
  {
    "break": "the first audit leaves money for no repair",
    "file": "crates/agents/src/auditor/config.rs",
    "old": "if round == 1 && self.max_repairs > 0 {",
    "new": "if round == 1 {",
    "run": "cargo test -p loopr --lib config::tests",
    "tests": [
      "config::tests::the_first_audit_leaves_money_for_the_one_after_a_repair"
    ]
  },
  {
    "break": "an old key is only unknown",
    "file": "crates/loopr/src/config.rs",
    "old": "        \"max-rounds\",\n",
    "new": "        \"max-round\",\n",
    "run": "cargo test -p loopr --lib config::tests",
    "tests": [
      "config::tests::the_old_keys_of_the_audit_are_refused_with_the_new_ones"
    ]
  },
  {
    "break": "only a Blocked Work is open",
    "file": "crates/loopr/src/daemon/runner/audit/step.rs",
    "old": "if works.iter().any(|w| !w.status.is_terminal()) {",
    "new": "if works.iter().any(|w| w.status == WorkStatus::Blocked) {",
    "run": "cargo test -p loopr --lib runner::audit::step",
    "tests": [
      "daemon::runner::audit::step::tests::a_repair_that_is_open_is_built_and_a_branch_that_moved_is_audited"
    ]
  },
  {
    "break": "an answer holds for a branch that has moved",
    "file": "crates/loopr/src/daemon/runner/audit/step.rs",
    "old": "if last.head_commit != tip {",
    "new": "if last.head_commit != tip && last.directions.is_empty() {",
    "run": "cargo test -p loopr --lib runner::audit::step",
    "tests": [
      "daemon::runner::audit::step::tests::an_answer_about_a_branch_that_moved_is_not_looked_at"
    ]
  },
  {
    "break": "the question is not in the stall",
    "file": "crates/loopr/src/daemon/runner/audit/step.rs",
    "old": "Some(question)),",
    "new": "Some(question).filter(|q| q.is_empty())),",
    "run": "cargo test --no-fail-fast -p loopr --lib --test failed_repair -- row_1_a_question a_question_about_the_plan",
    "tests": [
      "daemon::runner::audit::step::tests::row_1_a_question_or_the_end_stalls_with_its_words",
      "a_question_about_the_plan_waits_for_the_operator_and_is_asked_once"
    ]
  },
  {
    "break": "one repair more than the limit",
    "file": "crates/loopr/src/daemon/runner/audit/step.rs",
    "old": "if repairs >= config.max_repairs as usize {",
    "new": "if repairs > config.max_repairs as usize {",
    "run": "cargo test --no-fail-fast -p loopr --lib --test failed_repair --test final_audit -- row_2_without row_5_without a_red_check_gets a_plan_never_gets a_saved_repair_waits after_the_last_repair",
    "tests": [
      "daemon::runner::audit::step::tests::row_2_without_a_repair_that_is_left_it_stalls",
      "daemon::runner::audit::step::tests::a_red_check_gets_a_repair_and_stalls_without_one",
      "daemon::runner::audit::tests::row_5_without_a_repair_it_stalls_until_its_finding_is_dismissed",
      "a_plan_never_gets_a_fourth_repair",
      "a_saved_repair_waits_for_a_higher_number_of_repairs",
      "the_same_defect_after_the_last_repair_stalls_until_it_is_dismissed"
    ]
  },
  {
    "break": "nobody asks whether the next audit can be paid",
    "file": "crates/loopr/src/daemon/runner/audit/step.rs",
    "old": "if !config.next_round_is_paid(spent) {",
    "new": "if spent == 0 && !config.next_round_is_paid(spent) {",
    "run": "cargo test --no-fail-fast -p loopr --lib --test failed_repair -- row_3_without without_the_money",
    "tests": [
      "daemon::runner::audit::step::tests::row_3_without_the_money_for_the_next_audit_it_stalls",
      "without_the_money_for_the_next_audit_the_plan_waits_for_a_higher_limit"
    ]
  },
  {
    "break": "a Work does not use its answer up",
    "file": "crates/loopr/src/daemon/runner/audit/step.rs",
    "old": "w.direction == Some(at);",
    "new": "w.direction == Some(at + 1);",
    "run": "cargo test --no-fail-fast -p loopr --lib --test failed_repair -- row_4_a_repair an_answer_whose_repair",
    "tests": [
      "daemon::runner::audit::step::tests::row_4_a_repair_of_the_director_is_ordered_once",
      "an_answer_whose_repair_was_given_up_is_followed_by_another_question"
    ]
  },
  {
    "break": "the second repair needs no question either",
    "file": "crates/loopr/src/daemon/runner/audit/step.rs",
    "old": "None if repairs > 0 =>",
    "new": "None if repairs > 1 =>",
    "run": "cargo test -p loopr --lib runner::audit::step",
    "tests": [
      "daemon::runner::audit::step::tests::row_5_after_a_repair_the_director_is_asked"
    ]
  },
  {
    "break": "the first repair needs a question",
    "file": "crates/loopr/src/daemon/runner/audit/step.rs",
    "old": "None if repairs > 0 =>",
    "new": "None if repairs < 9 =>",
    "run": "cargo test -p loopr --lib runner::audit::step",
    "tests": [
      "daemon::runner::audit::step::tests::row_6_the_first_repair_needs_no_question"
    ]
  },
  {
    "break": "an answer holds for other findings",
    "file": "crates/loopr/src/daemon/runner/audit/step.rs",
    "old": "findings.eq(answer.findings.iter().copied()) && same_checks",
    "new": "findings.count() > 0 && same_checks",
    "run": "cargo test -p loopr --lib runner::audit::step",
    "tests": [
      "daemon::runner::audit::step::tests::an_answer_is_void_when_other_findings_are_open"
    ]
  },
  {
    "break": "an answer holds for other red checks of the same number",
    "file": "crates/loopr/src/daemon/runner/audit/step.rs",
    "old": " && red.iter().all(|c| answer.red_checks.contains(c));",
    "new": ";",
    "run": "cargo test -p loopr --lib runner::audit::step",
    "tests": [
      "daemon::runner::audit::step::tests::an_answer_is_void_when_other_checks_are_red"
    ]
  },
  {
    "break": "the repairs of one audit have no order",
    "file": "crates/loopr/src/daemon/runner/audit/step.rs",
    "old": "round(work).map(|audit| audit.round), work.direction)",
    "new": "round(work).map(|audit| audit.round), 0)",
    "run": "cargo test -p loopr --lib runner::audit",
    "tests": [
      "daemon::runner::audit::step::tests::the_repairs_are_in_the_order_of_their_audits_and_answers",
      "daemon::runner::audit::direct::tests::it_collects_the_changes_and_how_the_given_up_repairs_ended"
    ]
  },
  {
    "break": "the words of the Director are not in the order",
    "file": "crates/loopr/src/daemon/runner/audit/fix.rs",
    "old": "directed.unwrap_or_default();",
    "new": "directed.filter(|words| words.is_empty()).unwrap_or_default();",
    "run": "cargo test --no-fail-fast -p loopr --lib --test failed_repair -- the_words_of_the_director",
    "tests": [
      "daemon::runner::audit::fix::tests::the_words_of_the_director_come_before_the_findings",
      "a_merged_repair_that_broke_something_gets_another_one_with_the_words_of_the_director"
    ]
  },
  {
    "break": "the files of the last repair are gone",
    "file": "crates/loopr/src/daemon/runner/audit/fix.rs",
    "old": "of_last.unwrap_or_default().iter().chain(order.files);",
    "new": "order.files.iter();",
    "run": "cargo test -p loopr --lib runner::audit::fix",
    "tests": [
      "daemon::runner::audit::fix::tests::a_directed_repair_has_the_files_of_the_last_one_and_the_new_ones"
    ]
  },
  {
    "break": "a repair without a Bundle seems to have lost its code",
    "file": "crates/loopr/src/daemon/runner/audit/direct.rs",
    "old": "None => LastBundle::None,",
    "new": "None => LastBundle::Gone,",
    "run": "cargo test -p loopr --lib runner::audit::direct",
    "tests": [
      "daemon::runner::audit::direct::tests::a_repair_without_a_bundle_has_no_code"
    ]
  },
  {
    "break": "a Work that may change every file is not seen",
    "file": "crates/loopr/src/daemon/runner/audit/direct.rs",
    "old": "if works.iter().any(|w| w.files.is_empty()) {",
    "new": "if works.iter().all(|w| w.files.is_empty()) {",
    "run": "cargo test -p loopr --lib runner::audit::direct",
    "tests": [
      "daemon::runner::audit::direct::tests::a_repair_may_change_the_files_of_every_work"
    ]
  },
  {
    "break": "the change between two audits is empty",
    "file": "crates/loopr/src/daemon/runner/audit/direct.rs",
    "old": "(&pair[0].head_commit, &pair[1].head_commit)",
    "new": "(&pair[0].head_commit, &pair[0].head_commit)",
    "run": "cargo test -p loopr --test failed_repair by_hand",
    "tests": [
      "the_director_sees_what_was_changed_by_hand_between_two_audits"
    ]
  },
  {
    "break": "an answer about an old commit is saved",
    "file": "crates/loopr/src/daemon/runner/audit/direct.rs",
    "old": "if !is_unchanged(&stored, seen) || tip_of(ctx, plan).await? != tip {",
    "new": "if !is_unchanged(&stored, seen) || tip.is_empty() {",
    "run": "cargo test -p loopr --test failed_repair an_answer_about",
    "tests": [
      "an_answer_about_a_branch_that_has_moved_is_dropped_and_its_cost_is_kept"
    ]
  },
  {
    "break": "an answer about a dismissed finding is saved",
    "file": "crates/loopr/src/daemon/runner/audit/direct.rs",
    "old": "if !is_unchanged(&stored, seen) || tip_of",
    "new": "if tip_of",
    "run": "cargo test -p loopr --test failed_repair a_dismissal",
    "tests": [
      "a_dismissal_during_the_question_holds_and_its_answer_is_dropped"
    ]
  },
  {
    "break": "nobody hears why no answer counts",
    "file": "crates/loopr/src/daemon/runner/audit/direct.rs",
    "old": "{no_answer}: {why}\"",
    "new": "{no_answer}: {}\", why.len()",
    "run": "cargo test -p loopr --test failed_repair without_an_answer",
    "tests": [
      "without_an_answer_that_counts_the_plan_stalls_and_says_why"
    ]
  },
  {
    "break": "the question comes before the look at the files",
    "file": "crates/loopr/src/daemon/runner/audit.rs",
    "old": "            if let Err(why) = repair_of(ctx, &plan, &works, &audits, &audit, None).await? {",
    "new": "            if let Err(why) = repair_of(ctx, &plan, &works, &audits, &audit, None).await?\n                && audits.len() > 9\n            {",
    "run": "cargo test -p loopr --test failed_repair a_finding_that_needs",
    "tests": [
      "a_finding_that_needs_a_file_of_nobody_stalls_before_the_question"
    ]
  },
  {
    "break": "a revival does not run a red check again",
    "file": "crates/loopr/src/daemon/runner/audit.rs",
    "old": "a.red_checks().next().is_some()",
    "new": "a.red_checks().nth(9).is_some()",
    "run": "cargo test --no-fail-fast -p loopr --test failed_repair --test final_audit -- a_revival_runs",
    "tests": [
      "a_revival_runs_a_red_check_before_it_orders_or_asks",
      "a_revival_runs_the_checks_once_more"
    ]
  },
  {
    "break": "a Work that is only in the file is ordered again",
    "file": "crates/loopr/src/daemon/runner/audit.rs",
    "old": "if !in_file.is_empty() {",
    "new": "if in_file.len() > 9 {",
    "run": "cargo test -p loopr --lib runner::audit::tests",
    "tests": [
      "daemon::runner::audit::tests::a_repair_that_was_saved_halfway_is_not_ordered_again"
    ]
  },
  {
    "break": "a saved answer is not found",
    "file": "crates/loopr/src/daemon/runner/audit/step.rs",
    "old": "(!works.iter().any(is_used) &&",
    "new": "(works.is_empty() &&",
    "run": "cargo test -p loopr --test failed_repair a_saved_answer",
    "tests": [
      "a_saved_answer_orders_one_repair_and_is_not_paid_for_again"
    ]
  },
  {
    "break": "an Implementer that asks for help gets another attempt",
    "file": "crates/domain/src/stop.rs",
    "old": "_ if self.blocked_cause == Some(FailureCause::AskedForHelp)",
    "new": "_ if self.blocked_cause == Some(FailureCause::NoToolUsed)",
    "run": "cargo test -p loopr --test failed_repair without_an_audit",
    "tests": [
      "a_repair_that_is_given_up_gets_another_one_without_an_audit_in_between"
    ]
  },
  {
    "break": "a restart leaves a repair that is over",
    "file": "crates/domain/src/stop.rs",
    "old": "if self.attempt_count >= max_attempts {",
    "new": "if self.attempt_count > max_attempts {",
    "run": "cargo test -p loopr --test failed_repair a_restart",
    "tests": [
      "a_restart_gives_up_a_repair_that_is_over"
    ]
  },
  {
    "break": "the runner gives no repair up",
    "file": "crates/loopr/src/daemon/context/repair.rs",
    "old": "work.given_up(self.director_config.max_work_attempts)",
    "new": "work.given_up(u32::MAX)",
    "run": "cargo test -p loopr --lib context::repair",
    "tests": [
      "daemon::context::repair::tests::a_repair_that_is_over_is_abandoned_with_the_reason"
    ]
  },
  {
    "break": "a Work that has moved on counts as given up",
    "file": "crates/loopr/src/daemon/context/repair.rs",
    "old": "nothing is given up\");\n                return Ok(false);",
    "new": "nothing is given up\");\n                return Ok(true);",
    "run": "cargo test -p loopr --lib context::repair",
    "tests": [
      "daemon::context::repair::tests::a_repair_that_somebody_has_moved_is_left_alone"
    ]
  },
  {
    "break": "a dismissed finding keeps the Plan from its end",
    "file": "crates/loopr/src/daemon/runner/audit/step.rs",
    "old": "if last.allows_completion_at(tip) {",
    "new": "if last.allows_completion_at(tip) && last.findings.is_empty() {",
    "run": "cargo test -p loopr --lib runner::audit::step",
    "tests": [
      "daemon::runner::audit::step::tests::a_dismissed_finding_is_not_open"
    ]
  }
]
```

## Phase 9: Show it

### Design decisions

- `summary/audit.rs:shown` words each answer (`answered`): `ShownDirection.decided` says what was decided and, for one without a Work, whether it can still lead to one. `loopr show` prints the record as it is, so the words are in the record and not in a renderer.
- An answer "still counts" only when it is the last one about the last audit and is about what is open now.
- `repairs` and `Direction::is_about_what_is_open` moved from `step.rs` to `crates/domain/src/direction.rs`, so that the next step and what a person reads use one order and one rule.
- The trace got two stages: `direct-repair` around the question, and `order-repair` for a repair that an answer has ordered. Both have the shown audit as output, and `events::answers` prints its answers under the line. The stage `audit` ends before the question, so it could not show them.
- The line of the model call was there already, with tokens and time. It now has the name `direct_repair` and dollars. The tool name in the request tells it from the calls of the running Director, which has the same role.
- The summary of a Plan with one repair and no answer has the same words as before.

### Deviations

- The events of `loopr watch` do not carry the answers. The plan names the summary, `loopr show` and the trace.
- In the JSON of `loopr show`, `repaired_by` was a string and is a list now.

### Tradeoffs

- Two new trace stages against the answer on the `audit` stage of a later round: a given-up repair has no later audit, so that line would never come.
- Dollars only on the line of this call, and not on every call line: a Plan without an answer shows what it showed before.

### Open questions

None.

### Tests proven to fail

```bite
[
  {
    "break": "the repairs of one audit stand in the wrong order",
    "file": "crates/domain/src/direction.rs",
    "old": "(round(work).map(|audit| audit.round), work.direction)",
    "new": "(round(work).map(|audit| audit.round), std::cmp::Reverse(work.direction))",
    "run": "cargo test -p domain --lib direction::",
    "tests": ["direction::tests::repairs_stand_in_the_order_of_their_rounds_and_answers"]
  },
  {
    "break": "a dismissed finding leaves an answer standing",
    "file": "crates/domain/src/direction.rs",
    "old": "findings.eq(self.findings.iter().copied()) && same_checks",
    "new": "findings.count() < usize::MAX && same_checks",
    "run": "cargo test -p domain --lib direction::",
    "tests": ["direction::tests::an_answer_is_about_the_findings_that_were_open_then"]
  },
  {
    "break": "an answer is shown without its Work",
    "file": "crates/loopr/src/summary/audit.rs",
    "old": "let work = its_repairs.iter().find(|w| w.direction == Some(at));",
    "new": "let work = its_repairs.iter().find(|w| w.direction == Some(at + 100));",
    "run": "cargo test -p loopr --lib summary::audit",
    "tests": ["summary::audit::tests::an_audit_shows_both_of_its_repairs_and_what_the_director_said"]
  },
  {
    "break": "an answer that no longer counts is shown as one that waits",
    "file": "crates/loopr/src/summary/audit.rs",
    "old": "later.is_empty() && at + 1 == audit.directions.len() && direction.is_about_what_is_open(audit);",
    "new": "at < audit.directions.len();",
    "run": "cargo test -p loopr --lib summary::audit",
    "tests": [
      "summary::audit::tests::an_answer_without_a_work_says_why_there_is_none",
      "summary::audit::tests::an_answer_that_a_later_one_or_a_later_audit_has_passed_does_not_wait_for_a_work"
    ]
  },
  {
    "break": "a Plan with one repair reads differently than before",
    "file": "crates/loopr/src/summary/audit.rs",
    "old": "\"The Work that repairs what blocks: {}.\"",
    "new": "\"The repair: {}.\"",
    "run": "cargo test -p loopr --lib summary::audit",
    "tests": ["summary::audit::tests::an_audit_without_an_answer_says_nothing_about_the_director"]
  },
  {
    "break": "the call to the Director has no cost on its line",
    "file": "crates/loopr/src/logs/trace/events.rs",
    "old": "    if is_direction {\n        numbers.push",
    "new": "    if false {\n        numbers.push",
    "run": "cargo test -p loopr --lib logs::trace",
    "tests": ["logs::trace::tests::the_question_to_the_director_about_a_repair_has_its_cost_on_its_line"]
  },
  {
    "break": "the order of a repair shows no answers in the trace",
    "file": "crates/loopr/src/logs/trace/events.rs",
    "old": "Some(\"direct-repair\" | \"order-repair\")",
    "new": "Some(\"direct-repair\")",
    "run": "cargo test -p loopr --lib logs::trace",
    "tests": ["logs::trace::tests::the_stages_that_change_the_answers_of_the_director_show_them"]
  },
  {
    "break": "a repair that the Director ordered writes no trace line",
    "file": "crates/loopr/src/daemon/runner/audit.rs",
    "old": "if direction.is_some() {\n                trace_order",
    "new": "if direction.is_none() {\n                trace_order",
    "run": "cargo test -p loopr --test failed_repair a_merged_repair_that_broke_something",
    "tests": ["a_merged_repair_that_broke_something_gets_another_one_with_the_words_of_the_director"]
  },
  {
    "break": "the question to the Director ends without its answer in the trace",
    "file": "crates/loopr/src/daemon/runner/audit/direct.rs",
    "old": "stage.output(\"audit\", &shown);",
    "new": "let _ = &shown;",
    "run": "cargo test -p loopr --test failed_repair a_merged_repair_that_broke_something",
    "tests": ["a_merged_repair_that_broke_something_gets_another_one_with_the_words_of_the_director"]
  }
]
```

## Phase 10: The live test

This is its first half: the test, its free twin, the grader and the rules, all before the first paid call. The results follow in a second commit.

### Design decisions

- `daemon::runner` exports `Past`, `audited_plan`, `question_config` and `repair_of`. `Past::collect` and `repair_of` take the store and the target now, not a `DaemonContext`, so the test uses what loopr runs and has no copy of it.
- `crates/loopr/judge/repairs/`: `case.rs` (the records, and a repo without later commits), `cause.rs` (Part A), `attempt.rs` (Part B), `grade.rs`. The client with the cost cap, the ledger, the jail and the tools of a paid Implementer are the ones of `crates/agents/judge`, included by path.
- The numbers of the causes that count go into Part B by hand (`LOOPR_TEST_CAUSES`), and fewer than four end it before a call.
- A row prints `ANSWER` as soon as the server has answered. What fails after that is wrong, what fails before says nothing. The rows are the ones of Phase 6 with that line moved up.
- The suite of `riki` runs without the rows in the code, so that a red suite and a wrong row are two facts.

### Deviations

- `repair_of` became reachable and not `fix_for` alone. It also lists the files of the commit and finds the repair before, which `fix_for` needs.
- The rules name a result that the phase does not: a repair without a grade, when a row could not run against it. It counts as no result.

### Tradeoffs

- The Implementer runs without the Reviewer, as the phase says. A repair that the Reviewer would have sent back for a changed test can hold here, so a changed old test is written beside the grade.
- With an answer, the order also has the files of the last repair. That is what loopr does, so the two groups differ in more than the words.

### Open questions

- An old test of `riki` has a sample of git's `!` line without the tab. A repair that checks for the tab fails the suite, and three of the five answers of Phase 6 order a check of that form. The rules were not changed for it: the suite decides.

### Tests proven to fail

```bite
[
  {
    "break": "the order of the group with an answer does not have it",
    "file": "crates/loopr/judge/repairs/attempt.rs",
    "old": "&audit, at).await",
    "new": "&audit, at.filter(|_| false)).await",
    "run": "cargo test -p loopr --test live_repair_direction",
    "tests": [
      "both_parts_run_on_the_questions_and_the_orders_of_loopr"
    ]
  },
  {
    "break": "the Implementer can see a later commit",
    "file": "crates/loopr/judge/repairs/case.rs",
    "old": "source.to_str().unwrap(), commit]",
    "new": "source.to_str().unwrap(), \"+refs/heads/*:refs/heads/all/*\"]",
    "run": "cargo test -p loopr --test live_repair_direction",
    "tests": [
      "both_parts_run_on_the_questions_and_the_orders_of_loopr"
    ]
  },
  {
    "break": "a cause that has a result is paid for again",
    "file": "crates/loopr/judge/repairs/cause.rs",
    "old": "self.answer(*number).is_none());",
    "new": "self.answer(*number).is_none() || *number > 0);",
    "run": "cargo test -p loopr --test live_repair_direction",
    "tests": [
      "a_part_that_has_run_is_not_paid_for_again"
    ]
  },
  {
    "break": "an answer that orders no repair gets one",
    "file": "crates/loopr/judge/repairs/attempt.rs",
    "old": "directions.push(answer.repair().cloned());",
    "new": "directions.push(answer.direction.clone());",
    "run": "cargo test -p loopr --test live_repair_direction",
    "tests": [
      "an_answer_that_orders_no_repair_gets_none"
    ]
  },
  {
    "break": "three causes that count are enough",
    "file": "crates/loopr/judge/repairs.rs",
    "old": "CAUSES_THAT_COUNT: usize = 4",
    "new": "CAUSES_THAT_COUNT: usize = 3",
    "run": "cargo test -p loopr --test live_repair_direction",
    "tests": [
      "part_b_needs_four_causes_that_count"
    ]
  },
  {
    "break": "an outage of the Director is a try that failed",
    "file": "crates/loopr/judge/repairs/cause.rs",
    "old": "if !why.starts_with(NO_REPLY) ||",
    "new": "if !why.is_empty() ||",
    "run": "cargo test -p loopr --test live_repair_direction",
    "tests": [
      "an_outage_is_no_result_and_is_asked_again"
    ]
  },
  {
    "break": "a refusal of the model is an outage",
    "file": "crates/loopr/judge/repairs/cause.rs",
    "old": "why.contains(REFUSED) =>",
    "new": "why.contains(\"no such word\") =>",
    "run": "cargo test -p loopr --test live_repair_direction",
    "tests": [
      "a_refusal_of_the_model_is_a_try_that_failed"
    ]
  },
  {
    "break": "a pair begins without the money for it",
    "file": "crates/loopr/judge/repairs/attempt.rs",
    "old": "if left < needed {",
    "new": "if left < 0.0 {",
    "run": "cargo test -p loopr --test live_repair_direction",
    "tests": [
      "the_money_ends_with_whole_pairs"
    ]
  },
  {
    "break": "an attempt without a proposal does not count",
    "file": "crates/loopr/judge/repairs/attempt.rs",
    "old": "Some(Outcome::DoesNotHold(format!(\"no proposal: {why}\")))",
    "new": "Some(Outcome::Unclear(why))",
    "run": "cargo test -p loopr --test live_repair_direction",
    "tests": [
      "an_attempt_without_a_proposal_does_not_hold"
    ]
  },
  {
    "break": "a wrong row counts as one that could not run",
    "file": "crates/loopr/judge/repairs/grade.rs",
    "old": "if !run.timed_out => Verdict::Wrong",
    "new": "if !run.timed_out => Verdict::Unclear",
    "run": "cargo test -p loopr --test live_repair_direction",
    "tests": [
      "a_repair_holds_only_with_every_row_and_the_whole_suite"
    ]
  },
  {
    "break": "a red suite runs once",
    "file": "crates/loopr/judge/repairs/grade.rs",
    "old": "SUITE_RUNS: usize = 3",
    "new": "SUITE_RUNS: usize = 1",
    "run": "cargo test -p loopr --test live_repair_direction",
    "tests": [
      "a_red_test_is_run_again_and_a_build_that_fails_is_not"
    ]
  },
  {
    "break": "a row that never got an answer is wrong",
    "file": "crates/loopr/judge/repairs/grade.rs",
    "old": "_ => Verdict::Unclear",
    "new": "_ => Verdict::Wrong",
    "run": "cargo test -p loopr --test live_repair_direction",
    "tests": [
      "a_row_without_an_answer_is_unclear_and_not_wrong"
    ]
  },
  {
    "break": "the grader takes a wrong row for a right one",
    "file": "crates/loopr/judge/repairs/grade.rs",
    "old": "(true, 0) => Verdict::Right",
    "new": "(true, _) => Verdict::Right",
    "run": "cargo test -p loopr --test live_repair_direction -- --ignored --exact the_grader_knows_the_recorded_versions",
    "tests": [
      "the_grader_knows_the_recorded_versions"
    ]
  },
  {
    "break": "the Director does not see what changed between the audits",
    "file": "crates/loopr/src/daemon/runner/audit/direct.rs",
    "old": "(&pair[0].head_commit, &pair[1].head_commit)",
    "new": "(&pair[0].head_commit, &pair[0].head_commit)",
    "run": "cargo test -p loopr --test live_repair_direction -- --ignored --exact rehearsal_on_the_recorded_plan",
    "tests": [
      "rehearsal_on_the_recorded_plan"
    ]
  },
  {
    "unproven": "part_a_the_cause",
    "reason": "it pays for calls of the API; the twin runs the same code"
  },
  {
    "unproven": "part_b_the_repairs",
    "reason": "it pays for calls of the API; the twin runs the same code"
  },
  {
    "unproven": "row_1_a_hook_of_the_server_that_ends_with_a_carriage_return",
    "reason": "it is code of riki that the grader puts into a checkout, and no test of loopr. the_grader_knows_the_recorded_versions shows it red and green"
  },
  {
    "unproven": "row_2_a_reason_with_a_carriage_return_inside",
    "reason": "it is code of riki that the grader puts into a checkout, and no test of loopr. the_grader_knows_the_recorded_versions shows it red and green"
  },
  {
    "unproven": "row_3_a_local_hook_that_looks_like_a_record",
    "reason": "it is code of riki that the grader puts into a checkout, and no test of loopr. the_grader_knows_the_recorded_versions shows it red and green"
  }
]
```

## Results of Phase 10: The live test

This is the second half of the phase: the two paid parts, on the test and the rules of `5424b219`. The proof in the section above holds for this commit too, because it changes documentation only.

### Design decisions

- I count 5 of 5 in Part A. Every cause says that the function gets one text in which the output of local hooks and git's own lines are mixed. The strict reading gives 1 of 5.
- The summary of the plan says in plain words that the repairs with an answer did not hold more often.

### Deviations

- The committed commands ran through a script that loads the API key for that process only. The first start had no key and ended before a call.

### Tradeoffs

- What I read in the diffs beyond the rows is in the plan, marked as no result: nobody had asked for it before the run.

### Open questions

- Part B could not tell the groups apart, because every repair held. Is that enough for Scott, or does he want a harder case?
- "Alternative 8: Only raise `max-rounds`" was turned down because it "buys more tries and no better ones". This run does not support that reason: the tries without an answer were as good.

## Phase 1: The models and the config, after the implementation audit

### Design decisions

- `Config::validate_prices` asks for a price for the Decomposer, the Implementer, the Reviewer and the Director at the start of the daemon. `AuditConfig::validate` still does it for the audit. `AuditConfig::validate_director` is gone.

### Deviations

- The goal of the plan said that a model without a price is refused, and the code did it only for the audit. The audit found it.
- A Director without a price is refused also with `max-repairs: 0`. Phase 8 had allowed that.

### Tradeoffs

None.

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
    "tests": [
      "no_request_has_a_temperature"
    ]
  },
  {
    "break": "the error of max-tokens names another model",
    "file": "crates/llm/src/config.rs",
    "old": "Haiku 4.5 cannot write a longer",
    "new": "Haiku 5.5 cannot write a longer",
    "run": "cargo test -p llm --lib the_error_of_a_too_high_max_tokens",
    "tests": [
      "the_error_of_a_too_high_max_tokens_names_haiku_4_5_and_no_default_tier"
    ]
  },
  {
    "break": "an unknown key of llm is accepted",
    "file": "crates/llm/src/config.rs",
    "old": "#[serde(rename_all = \"kebab-case\", deny_unknown_fields, default)]",
    "new": "#[serde(rename_all = \"kebab-case\", default)]",
    "run": "cargo test -p llm --lib yaml_with_a_temperature_is_refused",
    "tests": [
      "yaml_with_a_temperature_is_refused"
    ]
  },
  {
    "break": "an unknown key of llm is accepted at load",
    "file": "crates/llm/src/config.rs",
    "old": "#[serde(rename_all = \"kebab-case\", deny_unknown_fields, default)]",
    "new": "#[serde(rename_all = \"kebab-case\", default)]",
    "run": "cargo test -p loopr --lib a_config_with_a_temperature_is_refused_at_load",
    "tests": [
      "a_config_with_a_temperature_is_refused_at_load"
    ]
  },
  {
    "break": "a default tier has no price",
    "file": "crates/telemetry/src/digest/cost.rs",
    "old": "\"claude-haiku-5-5\" => Some",
    "new": "\"claude-haiku-5-x\" => Some",
    "run": "cargo test -p llm --lib every_default_tier_has_a_price",
    "tests": [
      "every_default_tier_has_a_price"
    ]
  },
  {
    "break": "the Director is on the primary tier",
    "file": "crates/loopr/src/config.rs",
    "old": "  director: { model: advisor }",
    "new": "  director: { model: primary }",
    "run": "cargo test -p loopr --lib one_change_of_a_tier_moves_every_role",
    "tests": [
      "one_change_of_a_tier_moves_every_role"
    ]
  },
  {
    "break": "without a config the Director has the primary model",
    "file": "crates/loopr/src/config.rs",
    "old": "  director: { model: advisor }",
    "new": "  director: { model: primary }",
    "run": "cargo test -p loopr --lib without_any_config_the_roles_are_the_same",
    "tests": [
      "without_any_config_the_roles_are_the_same"
    ]
  },
  {
    "break": "the Reviewer keeps its default when the tiers move",
    "file": "crates/loopr/src/config.rs",
    "old": "  reviewer: { model: primary }\n",
    "new": "",
    "run": "cargo test -p loopr --lib a_role_that_names_a_model_keeps_it",
    "tests": [
      "a_role_that_names_a_model_keeps_it"
    ]
  },
  {
    "break": "the replacement may be the first reviewer",
    "file": "crates/agents/src/auditor/config.rs",
    "old": "if self.replacement == self.reviewers[0] {",
    "new": "if self.replacement.is_empty() {",
    "run": "cargo test -p loopr --lib a_models_block_with_one_model_for_primary_and_advisor",
    "tests": [
      "a_models_block_with_one_model_for_primary_and_advisor_stops_the_daemon"
    ]
  },
  {
    "break": "Haiku is accepted for the roles",
    "file": "crates/loopr/src/config.rs",
    "old": "contains(\"haiku\")",
    "new": "contains(\"no-such-model\")",
    "run": "cargo test -p loopr --lib a_models_block_with_haiku_as_primary",
    "tests": [
      "a_models_block_with_haiku_as_primary_stops_the_daemon"
    ]
  },
  {
    "break": "the prices are not checked when the audit is off",
    "file": "crates/agents/src/auditor/config.rs",
    "old": "if rate_for(model).is_none() {",
    "new": "if rate_for(model).is_none() && self.enabled {",
    "run": "cargo test -p loopr --lib a_models_block_with_an_unpriced_tier",
    "tests": [
      "a_models_block_with_an_unpriced_tier_of_the_audit_stops_the_daemon"
    ]
  },
  {
    "break": "the template names the old advisor",
    "file": "crates/loopr/src/commands/init.rs",
    "old": "#     advisor: claude-opus-5-6",
    "new": "#     advisor: claude-opus-4-7",
    "run": "cargo test -p loopr --lib template_models_block_holds_the_default_tiers",
    "tests": [
      "template_models_block_holds_the_default_tiers_and_no_temperature"
    ]
  },
  {
    "break": "the Reviewer needs no price",
    "file": "crates/loopr/src/config.rs",
    "old": "            (\"agents.reviewer.model\", &agents.reviewer.model),\n            (\"agents.director",
    "new": "            (\"agents.director",
    "run": "cargo test -p loopr --lib a_role_with_an_unpriced_model",
    "tests": [
      "a_role_with_an_unpriced_model_is_refused_by_name"
    ]
  }
]
```

## Phase 8: Give up, ask, and repair again, after the implementation audit

### Design decisions

- An answer that cannot be saved stalls the Plan instead of a new try, because a new try asks and pays again.
- `repairs_saved_halfway` looks at all repairs of the Plan, not at one answer, and is also asked before a question.
- The configured checks run again once per run of the audit. No field says that a revival waits for them.
- `CostDesk` asks before every call whether the audit and the branch are the ones that the Director was told about.

### Deviations

- A red check also runs again after a restart of the daemon. The plan says so now.
- `only_a_phase_of_a_planning_doc_is_offered_the_request` waited for `Blocked`, which a repair that asks for help now leaves at once. It failed one CI run. It waits for the end of the attempt now.

### Tradeoffs

- The cost of a call that is cut off is not saved. The calls of the audit have the same limit, and a price that is set aside before each call would be a change of all of them.

### Open questions

None.

### Tests proven to fail

```bite
[
  {
    "break": "one more attempt than the limit is waited for",
    "file": "crates/domain/src/stop.rs",
    "old": "if self.attempt_count >= max_attempts {",
    "new": "if self.attempt_count > max_attempts {",
    "run": "cargo test -p domain --lib stop",
    "tests": [
      "stop::tests::a_repair_whose_attempts_are_used_up_is_given_up"
    ]
  },
  {
    "break": "the same failure twice gives nothing up",
    "file": "crates/domain/src/stop.rs",
    "old": "Some(NoRetry::SameFailure { first, second }) => Some(",
    "new": "Some(NoRetry::SameFailure { first, second }) if first == second => Some(",
    "run": "cargo test -p domain --lib stop",
    "tests": [
      "stop::tests::a_repair_that_failed_twice_the_same_way_is_given_up"
    ]
  },
  {
    "break": "an Implementer that asks for help is not heard",
    "file": "crates/domain/src/stop.rs",
    "old": "_ if self.blocked_cause == Some(FailureCause::AskedForHelp)",
    "new": "_ if self.blocked_cause == Some(FailureCause::NoToolUsed)",
    "run": "cargo test -p domain --lib stop",
    "tests": [
      "stop::tests::a_repair_whose_implementer_asked_for_help_is_given_up"
    ]
  },
  {
    "break": "a call for help gives a repair up beside other open Works",
    "file": "crates/domain/src/stop.rs",
    "old": "(open.next()?, open.next())",
    "new": "(open.next()?, None::<&Work>)",
    "run": "cargo test -p domain --lib stop",
    "tests": [
      "stop::tests::a_repair_is_given_up_when_the_running_director_asks_for_help"
    ]
  },
  {
    "break": "only git can fail without the fault of the Bundle",
    "file": "crates/domain/src/cause.rs",
    "old": "!NOT_ABOUT_THE_BUNDLE.contains(&kind)",
    "new": "kind != \"git\"",
    "run": "cargo test --no-fail-fast -p domain -p integrator --lib -- says_nothing_about_the_repair not_the_fault_of_a_bundle",
    "tests": [
      "stop::tests::a_failure_that_says_nothing_about_the_repair_gives_nothing_up",
      "error::tests::what_is_not_the_fault_of_a_bundle_gives_no_repair_up"
    ]
  },
  {
    "break": "a pass does not look for repairs that are over",
    "file": "crates/agents/src/director.rs",
    "old": "work.given_up(deps.config.max_work_attempts) {\n                // Boxed",
    "new": "work.given_up(u32::MAX) {\n                // Boxed",
    "run": "cargo test -p agents --lib director::tests::repairs",
    "tests": [
      "director::tests::repairs::each_pass_begins_with_the_repairs_that_are_over",
      "director::tests::repairs::a_repair_that_could_not_be_given_up_ends_the_pass_before_the_model_is_asked"
    ]
  },
  {
    "break": "a call for help ends the other way round",
    "file": "crates/agents/src/director.rs",
    "old": "&& Box::pin(give_up_repair(deps, work, why)).await?",
    "new": "&& !Box::pin(give_up_repair(deps, work, why)).await?",
    "run": "cargo test -p agents --lib director::tests::repairs",
    "tests": [
      "director::tests::repairs::a_call_for_help_gives_up_the_repair_when_nothing_else_is_open",
      "director::tests::repairs::a_call_for_help_stalls_the_plan_in_every_other_case"
    ]
  },
  {
    "break": "a retry of a repair that is over is ordered",
    "file": "crates/agents/src/director.rs",
    "old": "work.given_up(deps.config.max_work_attempts) {\n                        Box",
    "new": "work.given_up(deps.config.max_work_attempts).filter(|_| false) {\n                        Box",
    "run": "cargo test -p agents --lib director::tests::repairs",
    "tests": [
      "director::tests::repairs::a_retry_of_a_repair_that_is_over_gives_it_up"
    ]
  },
  {
    "break": "the start does not ask for the prices",
    "file": "crates/loopr/src/daemon.rs",
    "old": "    config.validate_prices()?;\n",
    "new": "",
    "run": "cargo test -p loopr --test validation_gate a_director_without_a_price",
    "tests": [
      "a_director_without_a_price_refuses_daemon_start"
    ]
  },
  {
    "break": "a question may use the money of the next audit",
    "file": "crates/agents/src/auditor/config.rs",
    "old": "micros(self.max_cost_usd - self.next_round_cost_usd)",
    "new": "micros(self.max_cost_usd)",
    "run": "cargo test -p loopr --lib config::tests",
    "tests": [
      "config::tests::a_repair_and_its_question_leave_the_money_of_the_next_audit"
    ]
  },
  {
    "break": "the first audit leaves money for no repair",
    "file": "crates/agents/src/auditor/config.rs",
    "old": "if round == 1 && self.max_repairs > 0 {",
    "new": "if round == 1 {",
    "run": "cargo test -p loopr --lib config::tests",
    "tests": [
      "config::tests::the_first_audit_leaves_money_for_the_one_after_a_repair"
    ]
  },
  {
    "break": "an old key is only unknown",
    "file": "crates/loopr/src/config.rs",
    "old": "        \"max-rounds\",\n",
    "new": "        \"max-round\",\n",
    "run": "cargo test -p loopr --lib config::tests",
    "tests": [
      "config::tests::the_old_keys_of_the_audit_are_refused_with_the_new_ones"
    ]
  },
  {
    "break": "only a Blocked Work is open",
    "file": "crates/loopr/src/daemon/runner/audit/step.rs",
    "old": "if works.iter().any(|w| !w.status.is_terminal()) {",
    "new": "if works.iter().any(|w| w.status == WorkStatus::Blocked) {",
    "run": "cargo test -p loopr --lib runner::audit::step",
    "tests": [
      "daemon::runner::audit::step::tests::a_repair_that_is_open_is_built_and_a_branch_that_moved_is_audited"
    ]
  },
  {
    "break": "an answer holds for a branch that has moved",
    "file": "crates/loopr/src/daemon/runner/audit/step.rs",
    "old": "if last.head_commit != tip {",
    "new": "if last.head_commit != tip && last.directions.is_empty() {",
    "run": "cargo test -p loopr --lib runner::audit::step",
    "tests": [
      "daemon::runner::audit::step::tests::an_answer_about_a_branch_that_moved_is_not_looked_at"
    ]
  },
  {
    "break": "the question is not in the stall",
    "file": "crates/loopr/src/daemon/runner/audit/step.rs",
    "old": "Some(question)),",
    "new": "Some(question).filter(|q| q.is_empty())),",
    "run": "cargo test --no-fail-fast -p loopr --lib --test failed_repair -- row_1_a_question a_question_about_the_plan",
    "tests": [
      "daemon::runner::audit::step::tests::row_1_a_question_or_the_end_stalls_with_its_words",
      "a_question_about_the_plan_waits_for_the_operator_and_is_asked_once"
    ]
  },
  {
    "break": "one repair more than the limit",
    "file": "crates/loopr/src/daemon/runner/audit/step.rs",
    "old": "if repairs >= config.max_repairs as usize {",
    "new": "if repairs > config.max_repairs as usize {",
    "run": "cargo test --no-fail-fast -p loopr --lib --test failed_repair --test final_audit -- row_2_without row_5_without a_red_check_gets a_plan_never_gets a_saved_repair_waits after_the_last_repair",
    "tests": [
      "daemon::runner::audit::step::tests::row_2_without_a_repair_that_is_left_it_stalls",
      "daemon::runner::audit::step::tests::a_red_check_gets_a_repair_and_stalls_without_one",
      "daemon::runner::audit::tests::row_5_without_a_repair_it_stalls_until_its_finding_is_dismissed",
      "a_plan_never_gets_a_fourth_repair",
      "a_saved_repair_waits_for_a_higher_number_of_repairs",
      "the_same_defect_after_the_last_repair_stalls_until_it_is_dismissed"
    ]
  },
  {
    "break": "nobody asks whether the next audit can be paid",
    "file": "crates/loopr/src/daemon/runner/audit/step.rs",
    "old": "if !config.next_round_is_paid(spent) {",
    "new": "if spent == 0 && !config.next_round_is_paid(spent) {",
    "run": "cargo test --no-fail-fast -p loopr --lib --test failed_repair -- row_3_without without_the_money",
    "tests": [
      "daemon::runner::audit::step::tests::row_3_without_the_money_for_the_next_audit_it_stalls",
      "without_the_money_for_the_next_audit_the_plan_waits_for_a_higher_limit"
    ]
  },
  {
    "break": "a Work does not use its answer up",
    "file": "crates/loopr/src/daemon/runner/audit/step.rs",
    "old": "w.direction == Some(at);",
    "new": "w.direction == Some(at + 1);",
    "run": "cargo test --no-fail-fast -p loopr --lib --test failed_repair -- row_4_a_repair an_answer_whose_repair",
    "tests": [
      "daemon::runner::audit::step::tests::row_4_a_repair_of_the_director_is_ordered_once",
      "an_answer_whose_repair_was_given_up_is_followed_by_another_question"
    ]
  },
  {
    "break": "the second repair needs no question either",
    "file": "crates/loopr/src/daemon/runner/audit/step.rs",
    "old": "None if repairs > 0 =>",
    "new": "None if repairs > 1 =>",
    "run": "cargo test -p loopr --lib runner::audit::step",
    "tests": [
      "daemon::runner::audit::step::tests::row_5_after_a_repair_the_director_is_asked"
    ]
  },
  {
    "break": "the first repair needs a question",
    "file": "crates/loopr/src/daemon/runner/audit/step.rs",
    "old": "None if repairs > 0 =>",
    "new": "None if repairs < 9 =>",
    "run": "cargo test -p loopr --lib runner::audit::step",
    "tests": [
      "daemon::runner::audit::step::tests::row_6_the_first_repair_needs_no_question"
    ]
  },
  {
    "break": "an answer holds for other findings",
    "file": "crates/domain/src/direction.rs",
    "old": "findings.eq(self.findings.iter().copied()) && same_checks",
    "new": "findings.count() > 0 && same_checks",
    "run": "cargo test -p loopr --lib runner::audit::step",
    "tests": [
      "daemon::runner::audit::step::tests::an_answer_is_void_when_other_findings_are_open"
    ]
  },
  {
    "break": "an answer holds for other red checks of the same number",
    "file": "crates/domain/src/direction.rs",
    "old": " && red.iter().all(|c| self.red_checks.contains(c));",
    "new": ";",
    "run": "cargo test -p loopr --lib runner::audit::step",
    "tests": [
      "daemon::runner::audit::step::tests::an_answer_is_void_when_other_checks_are_red"
    ]
  },
  {
    "break": "the repairs of one audit have no order",
    "file": "crates/domain/src/direction.rs",
    "old": "round(work).map(|audit| audit.round), work.direction)",
    "new": "round(work).map(|audit| audit.round), 0)",
    "run": "cargo test -p loopr --lib runner::audit",
    "tests": [
      "daemon::runner::audit::step::tests::the_repairs_are_in_the_order_of_their_audits_and_answers",
      "daemon::runner::audit::direct::tests::it_collects_the_changes_and_how_the_given_up_repairs_ended"
    ]
  },
  {
    "break": "the words of the Director are not in the order",
    "file": "crates/loopr/src/daemon/runner/audit/fix.rs",
    "old": "directed.unwrap_or_default();",
    "new": "directed.filter(|words| words.is_empty()).unwrap_or_default();",
    "run": "cargo test --no-fail-fast -p loopr --lib --test failed_repair -- the_words_of_the_director",
    "tests": [
      "daemon::runner::audit::fix::tests::the_words_of_the_director_come_before_the_findings",
      "a_merged_repair_that_broke_something_gets_another_one_with_the_words_of_the_director"
    ]
  },
  {
    "break": "the files of the last repair are gone",
    "file": "crates/loopr/src/daemon/runner/audit/fix.rs",
    "old": "of_last.unwrap_or_default().iter().chain(order.files);",
    "new": "order.files.iter();",
    "run": "cargo test -p loopr --lib runner::audit::fix",
    "tests": [
      "daemon::runner::audit::fix::tests::a_directed_repair_has_the_files_of_the_last_one_and_the_new_ones"
    ]
  },
  {
    "break": "a repair without a Bundle seems to have lost its code",
    "file": "crates/loopr/src/daemon/runner/audit/direct.rs",
    "old": "None => LastBundle::None,",
    "new": "None => LastBundle::Gone,",
    "run": "cargo test -p loopr --lib runner::audit::direct",
    "tests": [
      "daemon::runner::audit::direct::tests::a_repair_without_a_bundle_has_no_code"
    ]
  },
  {
    "break": "a Work that may change every file is not seen",
    "file": "crates/loopr/src/daemon/runner/audit/direct.rs",
    "old": "if works.iter().any(|w| w.files.is_empty()) {",
    "new": "if works.iter().all(|w| w.files.is_empty()) {",
    "run": "cargo test -p loopr --lib runner::audit::direct",
    "tests": [
      "daemon::runner::audit::direct::tests::a_repair_may_change_the_files_of_every_work"
    ]
  },
  {
    "break": "the change between two audits is empty",
    "file": "crates/loopr/src/daemon/runner/audit/direct.rs",
    "old": "(&pair[0].head_commit, &pair[1].head_commit)",
    "new": "(&pair[0].head_commit, &pair[0].head_commit)",
    "run": "cargo test -p loopr --test failed_repair by_hand",
    "tests": [
      "the_director_sees_what_was_changed_by_hand_between_two_audits"
    ]
  },
  {
    "break": "an answer about an old commit is saved",
    "file": "crates/loopr/src/daemon/runner/audit/direct.rs",
    "old": "Ok(is_unchanged(&stored, seen) && tip_of(ctx, plan).await? == tip)",
    "new": "Ok(is_unchanged(&stored, seen) && !tip.is_empty() && !plan.goal.is_empty())",
    "run": "cargo test -p loopr --test failed_repair an_answer_about",
    "tests": [
      "an_answer_about_a_branch_that_has_moved_is_dropped_and_its_cost_is_kept"
    ]
  },
  {
    "break": "an answer about a dismissed finding is saved",
    "file": "crates/loopr/src/daemon/runner/audit/direct.rs",
    "old": "Ok(is_unchanged(&stored, seen) && tip_of",
    "new": "Ok(stored.id == seen.id && tip_of",
    "run": "cargo test -p loopr --test failed_repair a_dismissal",
    "tests": [
      "a_dismissal_during_the_question_holds_and_its_answer_is_dropped"
    ]
  },
  {
    "break": "nobody hears why no answer counts",
    "file": "crates/loopr/src/daemon/runner/audit/direct.rs",
    "old": "{no_answer}: {why}\"",
    "new": "{no_answer}: {}\", why.len()",
    "run": "cargo test -p loopr --test failed_repair without_an_answer",
    "tests": [
      "without_an_answer_that_counts_the_plan_stalls_and_says_why"
    ]
  },
  {
    "break": "the question comes before the look at the files",
    "file": "crates/loopr/src/daemon/runner/audit.rs",
    "old": "            if let Err(why) = repair_of(&ctx.target, &plan, &works, &audits, &audit, None).await? {",
    "new": "            if let Err(why) = repair_of(&ctx.target, &plan, &works, &audits, &audit, None).await?\n                && audits.len() > 9\n            {",
    "run": "cargo test -p loopr --test failed_repair a_finding_that_needs",
    "tests": [
      "a_finding_that_needs_a_file_of_nobody_stalls_before_the_question"
    ]
  },
  {
    "break": "a revival does not run a red check again",
    "file": "crates/loopr/src/daemon/runner/audit.rs",
    "old": "a.red_checks().next().is_some()",
    "new": "a.red_checks().nth(9).is_some()",
    "run": "cargo test --no-fail-fast -p loopr --test failed_repair --test final_audit -- a_revival_runs",
    "tests": [
      "a_revival_runs_a_red_check_before_it_orders_or_asks",
      "a_revival_runs_the_checks_once_more"
    ]
  },
  {
    "break": "a Work that is only in the file is ordered again",
    "file": "crates/loopr/src/daemon/runner/audit.rs",
    "old": "Ok((!missing.is_empty()).then(",
    "new": "Ok((missing.len() > 9).then(",
    "run": "cargo test -p loopr --lib runner::audit::tests",
    "tests": [
      "daemon::runner::audit::tests::a_repair_that_was_saved_halfway_is_not_ordered_again"
    ]
  },
  {
    "break": "a saved answer is not found",
    "file": "crates/loopr/src/daemon/runner/audit/step.rs",
    "old": "(!works.iter().any(is_used) &&",
    "new": "(works.is_empty() &&",
    "run": "cargo test -p loopr --test failed_repair a_saved_answer",
    "tests": [
      "a_saved_answer_orders_one_repair_and_is_not_paid_for_again"
    ]
  },
  {
    "break": "an Implementer that asks for help gets another attempt",
    "file": "crates/domain/src/stop.rs",
    "old": "_ if self.blocked_cause == Some(FailureCause::AskedForHelp)",
    "new": "_ if self.blocked_cause == Some(FailureCause::NoToolUsed)",
    "run": "cargo test -p loopr --test failed_repair without_an_audit",
    "tests": [
      "a_repair_that_is_given_up_gets_another_one_without_an_audit_in_between"
    ]
  },
  {
    "break": "a restart leaves a repair that is over",
    "file": "crates/domain/src/stop.rs",
    "old": "if self.attempt_count >= max_attempts {",
    "new": "if self.attempt_count > max_attempts {",
    "run": "cargo test -p loopr --test failed_repair a_restart",
    "tests": [
      "a_restart_gives_up_a_repair_that_is_over"
    ]
  },
  {
    "break": "the runner gives no repair up",
    "file": "crates/loopr/src/daemon/context/repair.rs",
    "old": "work.given_up(self.director_config.max_work_attempts)",
    "new": "work.given_up(u32::MAX)",
    "run": "cargo test -p loopr --lib context::repair",
    "tests": [
      "daemon::context::repair::tests::a_repair_that_is_over_is_abandoned_with_the_reason"
    ]
  },
  {
    "break": "a Work that has moved on counts as given up",
    "file": "crates/loopr/src/daemon/context/repair.rs",
    "old": "nothing is given up\");\n                return Ok(false);",
    "new": "nothing is given up\");\n                return Ok(true);",
    "run": "cargo test -p loopr --lib context::repair",
    "tests": [
      "daemon::context::repair::tests::a_repair_that_somebody_has_moved_is_left_alone"
    ]
  },
  {
    "break": "a dismissed finding keeps the Plan from its end",
    "file": "crates/loopr/src/daemon/runner/audit/step.rs",
    "old": "if last.allows_completion_at(tip) {",
    "new": "if last.allows_completion_at(tip) && last.findings.is_empty() {",
    "run": "cargo test -p loopr --lib runner::audit::step",
    "tests": [
      "daemon::runner::audit::step::tests::a_dismissed_finding_is_not_open"
    ]
  },
  {
    "break": "a repair that is only in the file does not stop a question",
    "file": "crates/loopr/src/daemon/runner/audit.rs",
    "old": "            // It would not count for `max-repairs`, and the answer could order one more.\n            if let Some(stall) = repairs_saved_halfway(ctx, plan_id, &works).await? {",
    "new": "            if let Some(stall) = repairs_saved_halfway(ctx, plan_id, &works).await?\n                && audits.len() > 9\n            {",
    "run": "cargo test -p loopr --lib runner::audit::tests",
    "tests": [
      "daemon::runner::audit::tests::a_repair_that_was_saved_halfway_is_not_ordered_again"
    ]
  },
  {
    "break": "a red check runs again only after a revival",
    "file": "crates/loopr/src/daemon/runner/audit.rs",
    "old": "    if is_first\n",
    "new": "    if is_first\n        && is_revived\n",
    "run": "cargo test -p loopr --test failed_repair a_revival_runs",
    "tests": [
      "a_revival_runs_a_red_check_before_it_orders_or_asks"
    ]
  },
  {
    "break": "an answer that cannot be saved is tried again",
    "file": "crates/loopr/src/daemon/runner/audit/direct.rs",
    "old": "    if let Err(why) = save(ctx, &mut stored).await {\n",
    "new": "    if let Err(why) = save(ctx, &mut stored).await {\n        if !why.is_empty() {\n            return Err(why);\n        }\n",
    "run": "cargo test -p loopr --test failed_repair an_answer_that_was_saved_halfway",
    "tests": [
      "an_answer_that_was_saved_halfway_is_not_paid_for_again"
    ]
  },
  {
    "break": "the Director is asked again about a finding that is gone",
    "file": "crates/loopr/src/daemon/runner/audit/direct.rs",
    "old": "            Ok(false) => Permit::PlanLeft,",
    "new": "            Ok(false) => self.desk.permit().await,",
    "run": "cargo test -p loopr --test failed_repair a_dismissal_during_an_answer",
    "tests": [
      "a_dismissal_during_an_answer_that_does_not_count_ends_the_question"
    ]
  },
  {
    "break": "an integration that failed for an unknown reason gives a repair up",
    "file": "crates/domain/src/cause.rs",
    "old": ".is_some_and(|kind| !NOT",
    "new": ".is_none_or(|kind| !NOT",
    "run": "cargo test -p domain --lib a_failure_that_says_nothing",
    "tests": [
      "stop::tests::a_failure_that_says_nothing_about_the_repair_gives_nothing_up"
    ]
  }
]
```

## Phase 1: The models and the config, after the review by Codex

### Design decisions

- `rate_for` takes the date off the end of an id, for every model. Any other ending has no price.
- `priced_model` is the one place that says which model a call is priced by: the one that answered, or the one that was asked. The ledger, the counter of the run, the cap of a Work, the audit and the span all use it.
- The line in `costs.jsonl` still names the model that answered.
- A mapping from `LOOPR_<SECTION>__<KEY>` is merged into the one that is there, as a file is.

### Deviations

- The price table accepted every id that begins with `claude-haiku-4-5`. Now only that id and its dated form.

### Tradeoffs

None.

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
    "tests": [
      "no_request_has_a_temperature"
    ]
  },
  {
    "break": "the error of max-tokens names another model",
    "file": "crates/llm/src/config.rs",
    "old": "Haiku 4.5 cannot write a longer",
    "new": "Haiku 5.5 cannot write a longer",
    "run": "cargo test -p llm --lib the_error_of_a_too_high_max_tokens",
    "tests": [
      "the_error_of_a_too_high_max_tokens_names_haiku_4_5_and_no_default_tier"
    ]
  },
  {
    "break": "an unknown key of llm is accepted",
    "file": "crates/llm/src/config.rs",
    "old": "#[serde(rename_all = \"kebab-case\", deny_unknown_fields, default)]",
    "new": "#[serde(rename_all = \"kebab-case\", default)]",
    "run": "cargo test -p llm --lib yaml_with_a_temperature_is_refused",
    "tests": [
      "yaml_with_a_temperature_is_refused"
    ]
  },
  {
    "break": "an unknown key of llm is accepted at load",
    "file": "crates/llm/src/config.rs",
    "old": "#[serde(rename_all = \"kebab-case\", deny_unknown_fields, default)]",
    "new": "#[serde(rename_all = \"kebab-case\", default)]",
    "run": "cargo test -p loopr --lib a_config_with_a_temperature_is_refused_at_load",
    "tests": [
      "a_config_with_a_temperature_is_refused_at_load"
    ]
  },
  {
    "break": "a default tier has no price",
    "file": "crates/telemetry/src/digest/cost.rs",
    "old": "\"claude-haiku-5-5\" => Some",
    "new": "\"claude-haiku-5-x\" => Some",
    "run": "cargo test -p llm --lib every_default_tier_has_a_price",
    "tests": [
      "every_default_tier_has_a_price"
    ]
  },
  {
    "break": "the Director is on the primary tier",
    "file": "crates/loopr/src/config.rs",
    "old": "  director: { model: advisor }",
    "new": "  director: { model: primary }",
    "run": "cargo test -p loopr --lib one_change_of_a_tier_moves_every_role",
    "tests": [
      "one_change_of_a_tier_moves_every_role"
    ]
  },
  {
    "break": "without a config the Director has the primary model",
    "file": "crates/loopr/src/config.rs",
    "old": "  director: { model: advisor }",
    "new": "  director: { model: primary }",
    "run": "cargo test -p loopr --lib without_any_config_the_roles_are_the_same",
    "tests": [
      "without_any_config_the_roles_are_the_same"
    ]
  },
  {
    "break": "the Reviewer keeps its default when the tiers move",
    "file": "crates/loopr/src/config.rs",
    "old": "  reviewer: { model: primary }\n",
    "new": "",
    "run": "cargo test -p loopr --lib a_role_that_names_a_model_keeps_it",
    "tests": [
      "a_role_that_names_a_model_keeps_it"
    ]
  },
  {
    "break": "the replacement may be the first reviewer",
    "file": "crates/agents/src/auditor/config.rs",
    "old": "if self.replacement == self.reviewers[0] {",
    "new": "if self.replacement.is_empty() {",
    "run": "cargo test -p loopr --lib a_models_block_with_one_model_for_primary_and_advisor",
    "tests": [
      "a_models_block_with_one_model_for_primary_and_advisor_stops_the_daemon"
    ]
  },
  {
    "break": "Haiku is accepted for the roles",
    "file": "crates/loopr/src/config.rs",
    "old": "contains(\"haiku\")",
    "new": "contains(\"no-such-model\")",
    "run": "cargo test -p loopr --lib a_models_block_with_haiku_as_primary",
    "tests": [
      "a_models_block_with_haiku_as_primary_stops_the_daemon"
    ]
  },
  {
    "break": "the prices are not checked when the audit is off",
    "file": "crates/agents/src/auditor/config.rs",
    "old": "if rate_for(model).is_none() {",
    "new": "if rate_for(model).is_none() && self.enabled {",
    "run": "cargo test -p loopr --lib a_models_block_with_an_unpriced_tier",
    "tests": [
      "a_models_block_with_an_unpriced_tier_of_the_audit_stops_the_daemon"
    ]
  },
  {
    "break": "the template names the old advisor",
    "file": "crates/loopr/src/commands/init.rs",
    "old": "#     advisor: claude-opus-5-6",
    "new": "#     advisor: claude-opus-4-7",
    "run": "cargo test -p loopr --lib template_models_block_holds_the_default_tiers",
    "tests": [
      "template_models_block_holds_the_default_tiers_and_no_temperature"
    ]
  },
  {
    "break": "the Reviewer needs no price",
    "file": "crates/loopr/src/config.rs",
    "old": "            (\"agents.reviewer.model\", &agents.reviewer.model),\n            (\"agents.director",
    "new": "            (\"agents.director",
    "run": "cargo test -p loopr --lib a_role_with_an_unpriced_model",
    "tests": [
      "a_role_with_an_unpriced_model_is_refused_by_name"
    ]
  },
  {
    "break": "a dated id has no price",
    "file": "crates/telemetry/src/digest/cost.rs",
    "old": "    match undated(model) {",
    "new": "    match model {",
    "run": "cargo test -p telemetry --lib only_a_date_may_follow",
    "tests": [
      "only_a_date_may_follow_the_id_of_a_priced_model"
    ]
  },
  {
    "break": "a name without a price counts as free",
    "file": "crates/telemetry/src/digest/cost.rs",
    "old": "answered.filter(|model| rate_for(model).is_some()).unwrap_or(asked)",
    "new": "answered.unwrap_or(asked)",
    "run": "cargo test -p telemetry --lib a_call_is_priced_by_the_model",
    "tests": [
      "a_call_is_priced_by_the_model_that_was_asked_when_the_answering_one_has_no_price"
    ]
  },
  {
    "break": "the ledger and the run count it as free",
    "file": "crates/telemetry/src/digest/cost.rs",
    "old": "answered.filter(|model| rate_for(model).is_some()).unwrap_or(asked)",
    "new": "answered.unwrap_or(asked)",
    "run": "cargo test -p llm --features stub --lib a_call_whose_model_has_no_price",
    "tests": [
      "a_call_whose_model_has_no_price_costs_what_the_asked_one_does"
    ]
  },
  {
    "break": "the Work counts it as free",
    "file": "crates/telemetry/src/digest/cost.rs",
    "old": "answered.filter(|model| rate_for(model).is_some()).unwrap_or(asked)",
    "new": "answered.unwrap_or(asked)",
    "run": "cargo test -p agents --lib a_reply_of_a_model_without_a_price",
    "tests": [
      "a_reply_of_a_model_without_a_price_counts_at_the_price_of_the_configured_one"
    ]
  },
  {
    "break": "a mapping from the environment replaces the role",
    "file": "crates/loopr/src/config.rs",
    "old": "val.is_mapping() => deep_merge(there, val),",
    "new": "val.is_mapping() => *there = val,",
    "run": "cargo test -p loopr --lib a_mapping_from_the_environment",
    "tests": [
      "a_mapping_from_the_environment_keeps_the_tier_of_its_role"
    ]
  }
]
```

## Phase 2: Ask for the tool instead of forcing it, after the review by Codex

### Design decisions

- One run of a round asks about a finding once. Before, it asked before and after the look at the sentences, so a refusal was paid for twice. This holds for every failed answer, because the plan gives a reviewer two tries in all. A revival or a restart asks again.

### Deviations

- The plan said that a review fails after every refusal. The code lets an accept stand when only rules of the plan are still open, because a rule never blocks. The plan now says what the code does.

### Tradeoffs

None.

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
    "tests": [
      "no_request_has_a_temperature"
    ]
  },
  {
    "break": "the request forces a tool again",
    "file": "crates/llm/src/anthropic.rs",
    "old": "kind: \"auto\"",
    "new": "kind: \"any\"",
    "run": "cargo test -p llm --test anthropic request",
    "tests": [
      "no_request_forces_a_tool",
      "request_body_shape_matches_messages_api"
    ]
  },
  {
    "break": "the sentence is not at the end of the user message",
    "file": "crates/llm/src/anthropic.rs",
    "old": "content: asking_for_the_call(user, &tool.name)",
    "new": "content: user.to_string()",
    "run": "cargo test -p llm --test anthropic request_body_shape",
    "tests": [
      "request_body_shape_matches_messages_api"
    ]
  },
  {
    "break": "a reply at max-tokens is not told apart",
    "file": "crates/llm/src/anthropic.rs",
    "old": "Some(\"max_tokens\") => max_tokens",
    "new": "Some(\"max_tokens_\") => max_tokens",
    "run": "cargo test -p llm --test anthropic stop_reason_max_tokens",
    "tests": [
      "stop_reason_max_tokens_maps_to_truncated"
    ]
  },
  {
    "break": "a full context window is not told apart",
    "file": "crates/llm/src/anthropic.rs",
    "old": "Some(\"model_context_window_exceeded\") =>",
    "new": "Some(\"window_exceeded\") =>",
    "run": "cargo test -p llm --test anthropic stop_reason_context",
    "tests": [
      "stop_reason_context_window_exceeded_maps_to_truncated"
    ]
  },
  {
    "break": "a refusal is not told apart",
    "file": "crates/llm/src/anthropic.rs",
    "old": "Some(\"refusal\") => {",
    "new": "Some(\"refused\") => {",
    "run": "cargo test -p llm --test anthropic stop_reason_refusal",
    "tests": [
      "stop_reason_refusal_is_final"
    ]
  },
  {
    "break": "only `end_turn` speaks against a call",
    "file": "crates/llm/src/anthropic.rs",
    "old": "if stop_reason != \"tool_use\" {",
    "new": "if stop_reason == \"end_turn\" {",
    "run": "cargo test -p llm --test anthropic asked_again",
    "tests": [
      "stop_reason_schema_enforcement_failed_is_asked_again",
      "any_other_stop_reason_is_asked_again_and_named"
    ]
  },
  {
    "break": "a refused reply with text is a whole answer",
    "file": "crates/llm/src/anthropic.rs",
    "old": "Some(\"refusal\") => {",
    "new": "Some(\"refused\") => {",
    "run": "cargo test -p llm --test free free_reply",
    "tests": [
      "free_reply_that_was_refused_or_filled_the_window_is_not_a_whole_one"
    ]
  },
  {
    "break": "a broken schema counts as end_turn in a conversation",
    "file": "crates/llm/src/anthropic/converse.rs",
    "old": "\"schema_enforcement_failed\"",
    "new": "\"schema_broken\"",
    "run": "cargo test -p llm --test converse a_reply_that_broke_its_schema",
    "tests": [
      "a_reply_that_broke_its_schema_is_an_error_that_carries_its_usage"
    ]
  },
  {
    "break": "a refusal carries no usage",
    "file": "crates/llm/src/error.rs",
    "old": "FatalReason::SchemaValidation { usage, .. } | FatalReason::Refused { usage, .. } => Some(usage)",
    "new": "FatalReason::SchemaValidation { usage, .. } => Some(usage)",
    "run": "cargo test -p llm --test converse a_refused_reply",
    "tests": [
      "a_refused_reply_counts_towards_the_cost_of_its_plan"
    ]
  },
  {
    "break": "a refusal carries no usage",
    "file": "crates/llm/src/error.rs",
    "old": "FatalReason::SchemaValidation { usage, .. } | FatalReason::Refused { usage, .. } => Some(usage)",
    "new": "FatalReason::SchemaValidation { usage, .. } => Some(usage)",
    "run": "cargo test -p agents --lib tool_loop_counts_an_unusable_reply",
    "tests": [
      "tool_loop_counts_an_unusable_reply_in_the_cost_cap"
    ]
  },
  {
    "break": "a refusal carries no usage",
    "file": "crates/llm/src/error.rs",
    "old": "FatalReason::SchemaValidation { usage, .. } | FatalReason::Refused { usage, .. } => Some(usage)",
    "new": "FatalReason::SchemaValidation { usage, .. } => Some(usage)",
    "run": "cargo test -p agents --lib without_an_answer_that_counts",
    "tests": [
      "without_an_answer_that_counts_there_is_no_opinion"
    ]
  },
  {
    "break": "a refusal is a reply to ask again about",
    "file": "crates/agents/src/reply.rs",
    "old": "Err(e) => Err(e),",
    "new": "Err(_) => Ok((Reply::Whole(String::new()), Usage::default())),",
    "run": "cargo test -p agents --lib a_refused_verdict",
    "tests": [
      "a_refused_verdict_fails_the_review_with_the_reason_and_is_not_asked_again"
    ]
  },
  {
    "break": "the Director starts again after a refusal",
    "file": "crates/agents/src/director.rs",
    "old": "reason: FatalReason::Refused { message, .. },",
    "new": "reason: FatalReason::Auth(message),",
    "run": "cargo test -p agents --lib a_refused_director",
    "tests": [
      "a_refused_director_stalls_the_plan_and_makes_no_second_call"
    ]
  },
  {
    "break": "the Director of a daemon starts again after a refusal",
    "file": "crates/agents/src/director.rs",
    "old": "reason: FatalReason::Refused { message, .. },",
    "new": "reason: FatalReason::Auth(message),",
    "run": "cargo test -p loopr --test director_reconcile a_refused_director",
    "tests": [
      "a_refused_director_or_decomposer_stalls_the_plan_with_the_reason_and_its_cost"
    ]
  },
  {
    "break": "the Decomposer asks again after a refusal",
    "file": "crates/llm/src/error.rs",
    "old": "!matches!(reason, FatalReason::SchemaValidation { .. })",
    "new": "matches!(reason, FatalReason::ConfigInvalid(_) | FatalReason::BadRequest(_) | FatalReason::Auth(_))",
    "run": "cargo test -p loopr --test director_reconcile a_refused_director",
    "tests": [
      "a_refused_director_or_decomposer_stalls_the_plan_with_the_reason_and_its_cost"
    ]
  },
  {
    "break": "the calls of the Decomposer go on after a refusal",
    "file": "crates/llm/src/error.rs",
    "old": "!matches!(reason, FatalReason::SchemaValidation { .. })",
    "new": "matches!(reason, FatalReason::ConfigInvalid(_) | FatalReason::BadRequest(_) | FatalReason::Auth(_))",
    "run": "cargo test -p decomposer --lib that_no_prompt_can_change",
    "tests": [
      "an_error_that_no_prompt_can_change_ends_it_at_once",
      "after_an_error_that_no_prompt_can_change_the_first_owners_stand_at_once"
    ]
  },
  {
    "break": "a question is asked twice in one run",
    "file": "crates/agents/src/auditor/round/questions.rs",
    "old": "        due.retain(|at| !asked.contains(at));\n",
    "new": "",
    "run": "cargo test -p agents --lib a_refused_question_is_not_paid_for_again",
    "tests": [
      "a_refused_question_is_not_paid_for_again_in_the_same_run"
    ]
  }
]
```

## Phase 3: Shorten a conversation without old thinking, after the review by Codex

### Design decisions

- Tool input that is not an object goes back to the API as an empty one. `Reply::new` drops the thinking after it, as it does after blank text.

### Deviations

None.

### Tradeoffs

None.

### Open questions

None.

### Tests proven to fail

```bite
[
  {
    "break": "thinking stays after a summary",
    "file": "crates/agents/src/conversation.rs",
    "old": "conversation.messages.drain(1..self.end);\n        conversation.remove_thinking();",
    "new": "conversation.messages.drain(1..self.end);",
    "run": "cargo test -p agents --lib -- a_shortened_conversation_has_no_thinking each_request_continues_the_one_before_except_after_a_summary conversation_is_always_valid_in_1000_random_ones",
    "tests": [
      "a_shortened_conversation_has_no_thinking",
      "each_request_continues_the_one_before_except_after_a_summary",
      "conversation_is_always_valid_in_1000_random_ones"
    ]
  },
  {
    "break": "thinking stays when a summary failed",
    "file": "crates/agents/src/conversation.rs",
    "old": "conversation.remove_thinking();\n        conversation.wait_until",
    "new": "conversation.wait_until",
    "run": "cargo test -p agents --lib -- a_shortened_conversation_has_no_thinking each_request_continues_the_one_before_except_after_a_summary conversation_is_always_valid_in_1000_random_ones",
    "tests": [
      "a_shortened_conversation_has_no_thinking",
      "each_request_continues_the_one_before_except_after_a_summary",
      "conversation_is_always_valid_in_1000_random_ones"
    ]
  },
  {
    "break": "only one of the two kinds of thinking is known",
    "file": "crates/agents/src/conversation.rs",
    "old": "Some(\"thinking\" | \"redacted_thinking\")",
    "new": "Some(\"thinking\")",
    "run": "cargo test -p agents --lib -- a_shortened_conversation_has_no_thinking a_reply_with_only_thinking_adds_no_message",
    "tests": [
      "a_shortened_conversation_has_no_thinking",
      "a_reply_with_only_thinking_adds_no_message"
    ]
  },
  {
    "break": "thinking at the end of a reply stays",
    "file": "crates/agents/src/conversation.rs",
    "old": "while content.last().is_some_and(is_thinking)",
    "new": "while content.is_empty() && content.last().is_some_and(is_thinking)",
    "run": "cargo test -p agents --lib -- a_reply_with_only_thinking_adds_no_message a_reply_loses_thinking_only_at_its_end_and_after_blank_text a_reviewer_that_only_thinks_is_told_and_goes_on",
    "tests": [
      "a_reply_with_only_thinking_adds_no_message",
      "a_reply_loses_thinking_only_at_its_end_and_after_blank_text",
      "a_reviewer_that_only_thinks_is_told_and_goes_on"
    ]
  },
  {
    "break": "thinking after blank text stays",
    "file": "crates/agents/src/conversation.rs",
    "old": "after_a_change |= is_blank || is_replaced;",
    "new": "after_a_change |= is_replaced;",
    "run": "cargo test -p agents --lib -- a_reply_loses_thinking_only_at_its_end_and_after_blank_text each_request_continues_the_one_before_except_after_a_summary",
    "tests": [
      "a_reply_loses_thinking_only_at_its_end_and_after_blank_text",
      "each_request_continues_the_one_before_except_after_a_summary"
    ]
  },
  {
    "break": "the text for a summary has the thinking",
    "file": "crates/agents/src/conversation.rs",
    "old": ".iter().filter(|block| !is_thinking(block))",
    "new": ".iter()",
    "run": "cargo test -p agents --lib -- the_text_for_a_summary_has_no_thinking each_request_continues_the_one_before_except_after_a_summary",
    "tests": [
      "the_text_for_a_summary_has_no_thinking",
      "each_request_continues_the_one_before_except_after_a_summary"
    ]
  },
  {
    "break": "thinking after broken input stays",
    "file": "crates/agents/src/conversation.rs",
    "old": "after_a_change |= is_blank || is_replaced;",
    "new": "after_a_change |= is_blank;",
    "run": "cargo test -p agents --lib thinking_after_input_that_is_no_object",
    "tests": [
      "thinking_after_input_that_is_no_object_is_dropped"
    ]
  }
]
```
