# ipc

Typed wire protocol between the daemon and its clients (short-lived CLI dispatch now, long-lived TUI later). Message definitions and framing live here; the actual socket transport is consumed by whoever needs to speak the protocol.

## In scope

- Message enums: `Request`, `Response`, `Event` with `#[serde(tag = "kind")]` or equivalent tagging
- `deny_unknown_fields` on every type that crosses the wire
- Framing: the bytes-on-the-wire format (length-prefixed or newline-delimited; chosen once, documented)
- Serde derives, versioning, and forward/backward compat rules
- Round-trip tests: message to bytes to message, byte stability

## A Plan from a planning doc

`plan.create_doc` is a method beside `plan.create`, because loopr never guesses from a text which of the two it is. It answers with a `PlanSummary`, whose `goal` is the title of the doc. `MAX_DOC_BYTES` is only the first check of its length: `loopr` also measures the record that the doc would make (`size.rs`).

## What a record.get returns

`RecordResult` holds the whole record. Three have more around it: a Work is `ShownWork`, with the files that are newer than its sorted paths, a Bundle is `ShownBundle`, with its `last_review`, and a Plan is `ShownPlan`, with its final audits, the last round first, the items of its `intent` (no key without one), and `left_out`, which says what did not fit into the answer.

`work.allow` answers with the Work, whether the file was added now, and how it goes on.

`plan.amend` takes `accept`, or `doc` with `reason`, and answers with the numbers of the changed items, whether anything was written, notes, and what goes on.

`plan.override` and `work.override` answer with a `PlanSummary` and a `WorkSummary`.

`ShownAudit` (`audit.rs`) is no `domain::Audit`: it is what a person needs of one, in the order in which they need it. `loopr` makes it (`summary/audit.rs`), and `summary.md`, `loopr show`, the trace and `loopr watch` all use that one.

## Out of scope

- Async I/O, socket acceptance, connection lifecycle. Those live in whoever consumes `ipc` (today that's `loopr`; later, possibly a `daemon` crate if the reactive loop grows enough to deserve one).
- LLM calls (`llm`), tool execution (`tools`), worktree lifecycle (`worktree`), persistence (`store`).
- TUI rendering. That lands in its own `tui` crate when we start building it.
- Orchestration policy (who handles which request). That's `loopr`.

## Rule

This crate must compile without `tokio`, `reqwest`, or any network/LLM dependency. Protocol definitions are pure data. If a message needs a record type, that type belongs in `domain` (the shared vocabulary) and gets referenced here.

The same principle that makes stage-to-stage seams typed Rust calls makes the daemon-client seam a typed protocol crate: seam-drift (kebab/snake mismatch, forgotten fields, renamed variants) becomes a compile error, not a runtime failure when the TUI connects.

## Dependencies

`serde` + `serde_json` (or equivalent) and `domain`. Added via `cargo add` at the time the first message needs them, not speculatively.

## See also

- [../../CLAUDE.md](../../CLAUDE.md): project-wide rules and crate map
- [../../docs/vision.md](../../docs/vision.md): architectural shape
- [.otto.yml](.otto.yml): scoped CI for this crate (`otto ci` inside this dir)
