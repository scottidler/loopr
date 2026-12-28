# llm

The network boundary for LLM API calls. Agnostic of prompt content, tool schemas, and context assembly — this crate takes fully-formed `Message` structs and talks to Anthropic (or other providers). Prompt assembly lives in `agents`; this crate is the API-bounds layer only.

## In scope

- `LlmClient` trait: swappable LLM backends, typed request/response
- `AnthropicClient` default impl: Messages API, one request and one reply per call, no retry. Errors are typed as retryable or fatal, and the caller retries
- `converse`: one call of a conversation with tools. It returns a `Turn`, the content blocks in order and the stop reason. The loop around it is `agents`' job. See "Conversations with tools"
- Streaming, for every call: `anthropic/stream.rs` puts the events together into the JSON body of a normal reply, so the code that reads replies and the trace do not know the difference. A server that answers with plain JSON works too
- The `call` lines of the trace, written in `anthropic/exchange.rs`: the request body before it is sent, and the reply or error after it. A stream that broke off leaves what had arrived
- `CallContext` (whose ids a line carries) and `StageRun` (the two `stage` lines of one run of a pipeline stage)
- Cost accounting: every call emits `tracing` spans with `input_tokens`, `output_tokens`, `cost_usd`, and the concrete model ID returned by the API
- Model tier resolution: given a tier name (`primary`, `lightweight`, `advisor`) or a literal model ID, return the concrete model to call
- The ids of the default tiers stand in `ModelTiers::default()` alone. Every role default reads it, so it is a model id and never a tier name. Each tier needs a price in `telemetry` (`digest/cost.rs`): the cost cap counts a model without one as free
- Config: `LlmConfig` composed into the top-level `Config` by `loopr`

## Out of scope

- **Prompt assembly / `ContextBuilder`.** Lives in `agents`. `llm` receives ready-to-send `Message` vectors, not raw templates or tool schemas. Rationale: `llm` cannot depend on `tools` (would re-couple network and subprocess concerns), so it cannot render tool schemas into prompts. `agents` is the first crate that sees `llm` + `tools` + `domain` + `store` simultaneously; that is where assembly belongs.
- Tool execution itself — that's `tools`
- Running a tool loop, and what to do with a cut-off reply in one: `agents`
- Retry / escalation / advisor strategy selection — that's `agents`
- Record persistence — that's `store`

## Rule

This crate owns *how we talk to an LLM*, not *what we say*. If you find yourself writing prompt templates, rendering record data, or assembling tool schemas here, move it to `agents` and call it from there.

The Architect's Round 2 finding motivates this boundary: `ContextBuilder` placed in `llm` cannot see the `tools` crate and cannot render tool schemas — which is the whole point of context assembly. Moving assembly up to `agents` resolves the visibility problem.

## Conversations with tools

- **Input that is not an object:** `ToolUse.input` then holds what the model wrote, as a JSON string when it is not JSON. The caller must not run the tool. On the wire the block goes back with `{}`, because the API wants an object.
- **Unknown blocks**, such as `thinking`, are `MessageContent::Other` and go back unchanged. A `text` or `tool_use` block that lacks a field is an error.
- **A cut-off or refused reply is not an error** in `converse`: `Turn.stop_reason` says it, and the loops of `agents` handle it. In the other two calls it is one, see "Stop reasons".
- **Cache markers:** one on the system prompt, which covers the tools too, and one on the last block of the last message. When the first message has several blocks, its first one has a marker too: the conversations of one audit start with the same block.
- **The trace** gets only the messages that are new since the last request line, and `messages_from`, the position of the first. To put a conversation together: for each line, keep the messages before `messages_from`, drop the rest, add the line's own. `CallContext.conversation` remembers a hash per message, so every attempt needs its own context. After a line that could not be written, the next one holds everything. The marker on the last message is not in these lines.
- **Default:** a client without `converse` answers `Fatal(NotSupported)`. So do test fakes; `ScriptedLlm` has `queue_turn`.

## One call of one tool

- **The API refuses a forced call** (`tool_choice` of the type `tool` or `any`) with a 400. So `complete_with_tool` sends `auto`, and asks for the call in a sentence at the end of the user message (`asking_for_the_call`). The prompts do not have to ask for it.
- **A reply without the call** is `SchemaValidation`, and the caller asks again. The same goes for a reply that calls the tool twice with different input: nobody knows which one the model means.

## Stop reasons

What `complete_with_tool` makes of a reply, also when a complete call is in it:

| Stop reason | Result |
|---|---|
| `tool_use` | the call is read |
| `max_tokens`, `model_context_window_exceeded` | `Truncated` |
| `schema_enforcement_failed` | `SchemaValidation` |
| `refusal` | `Refused`, which `is_final`: the same prompt brings the same answer |
| `end_turn` or anything else | `SchemaValidation`, and its message names the stop reason |

- `complete_free` reads the two of `Truncated` and `refusal` in the same way, although there is text in the reply. Anything else is a whole answer.
- `converse` has one error, `SchemaValidation` for `schema_enforcement_failed`.
- **Every one of these replies is paid for.** `LlmError::billed_usage` has the usage, and `MeteredLlmClient` counts it. A new error for a reply needs it too, or the cost cap does not see it.

## Strict tools

`ToolSchema.strict` makes the API hold the input of the tool to its schema. It is a choice per tool, and only the tools of `decomposer` have it. It works together with `tool_choice` `auto` (measured on 2026-12-28 with claude-sonnet-5-6). The API takes fewer schemas then, and answers any other one with a 400: `strict_faults` (`strict.rs`) knows the rules, so a crate with a strict tool checks its schema in a test. A 400 about such a schema names the tool in its error. A reply that was cut off or refused can still have another form.

What a strict tool changes in the reply (paid runs of 2026-12-27):

- **Every field has to be required.** The model leaves an optional one out: `background` was missing in 14 of 14 replies.
- **The model writes the fields in the order of the schema,** and a `Value` sorts them by name. So the request puts them in the order of `required`.
- **One reply, one call.** The model dealt its answer out to several calls, so the request has `disable_parallel_tool_use`, for every tool.
- **A quotation mark that is not escaped is no error any more.** It ends the text there, and the reply is valid and lacks the rest. The prompts forbid the mark, and nothing in code can see it.

`LlmError::is_unreadable_reply` and `is_final` say what another call can bring.

## Time limits

`read_timeout` limits the silence, before the first byte and between two chunks, to `scaled_timeout_secs(max_tokens)`. The whole call may take twice that, because pings reset the first limit. Only `message_stop` makes a streamed reply complete: a connection that closes before it is a retryable error.

## Dependencies

`domain` (for record types that travel in prompts as structured context), `telemetry` (for span emission), workspace-shared (`tokio`, `reqwest` or `ureq`, `serde`, `serde_json`, `eyre`). Added via `cargo add` at the time code needs them.

## Instrumentation

`AnthropicClient::complete_with_tool` and `complete_free` keep their existing manual `info_span!("llm.anthropic", ...)` shape: model, system_len, user_len, system_preview / user_preview (truncated to PROMPT_PREVIEW_MAX_BYTES), duration_ms, outcome (`ok` / `retryable` / `fatal` / `truncated`). Phase 4 of the Tier-1 cleanup added prompt-cache fields: `cache_creation_input_tokens`, `cache_read_input_tokens`, and `cache_hit_ratio` are recorded on every `Ok` outcome. A debug event under target `llm.anthropic.cache` mirrors the same triple so log readers can grep for cache activity without parsing span fields. `converse` has the span `llm.anthropic.converse` with the same recorded fields plus `stop_reason`, `message_count` and `tool_count`, and no preview of the messages. Never emit tool schemas, ToolCall.input, headers, or the API key into a span or event; the trace is where whole bodies go, and the API key is a header, so it is in neither.

`AnthropicClient::new` now opens `llm.anthropic.new` (`info`, `err`) carrying model + api_base_url + max_tokens. Helper functions `validate_api_base_url`, `classify_response`, `classify_free_response`, `classify_converse_response` open their own `debug` spans with `err` so an HTTP-level failure carries status + body length on the span without inlining the response body. The existing `tests/span.rs` snapshot covers the manual outer spans; the new `#[instrument]` attributes are exercised via the test suite's mock-server flows.

## See also

- [../../CLAUDE.md](../../CLAUDE.md): project-wide rules and crate map
- [../../docs/vision.md](../../docs/vision.md): architectural shape, "Models and Budgets" section
- [.otto.yml](.otto.yml): scoped CI for this crate (`otto ci` inside this dir)
