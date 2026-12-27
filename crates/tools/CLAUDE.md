# tools

The subprocess-execution and capability-exposure layer. Owns the `Tool` trait, built-in tool impls, the lane classification table (`Local` / `Net` / `Heavy`), and the bwrap sandbox integration. Tools are agent-callable capabilities with typed input/output.

## In scope

- `Tool` trait with typed `Input` / `Output` / `Error` associated types
- Built-in tool impls: `Read`, `Write`, `Edit`, `Bash`, `Grep`, `Glob`, and `List`, `Tree`, `Find`. Later additions per vision.md Deferred Enhancements.
- When git exits with 0 but wrote to stderr, for example about a folder that it could not open, `list`, `tree` and `find` return a `note` with its words: the list can lack files, and the rest of it is good.
- `list`, `tree` and `find` see a folder as `git ls-files -co --exclude-standard` does, read through the `Local` lane (`builtin/listing.rs`), so ignored files, `.git` and empty folders do not show up. `.loopr` and files that are gone from the disk are dropped. A `git` that failed is an error, never a short list. At most `MAX_ENTRIES` entries, with a count of the rest.
- An output over `MAX_INLINE_OUTPUT` keeps its first and its last half, with a line that starts with `CUT_MARKER` between them. Whoever reads output line by line skips that line: what follows the marker on it is the end of a cut line.
- Lane classification: `fn classify(tool_name: &str) -> Lane` (v4-verbatim pattern)
- Lane policy: `LanePolicy` with slot limits, timeouts, sandbox-net flag
- `LaneRouter`: enforces per-lane concurrency caps via tokio semaphores
- Which path a Work may get as one that it changes (`path.rs`). `invalid_change` is for a decomposition: a folder with `/` at its end and a link that is the file itself are possible. `invalid_file` is for a request in the middle of an attempt and for `loopr work allow`: one file, no link at any place, no denied path. It asks a function what stands at a path, so it works on a checkout and on a commit. `name_below` gives a path the name that git has for it after a `write`. `is_named_in` says whether a sentence names a file or a folder above it, and says yes in doubt
- The syntax of a config file (`syntax.rs`): `write` and `edit` parse a `.json`, `.yaml`, `.yml` or `.toml` file after the write, and their output has a `note` with the error and its line. Only a new file or one that did parse before gets one, and a write never fails for it. In doubt there is none: a template, a file over 1 MiB, one nested deeper than the parser goes. JSON with comments gets a milder note. `agents` runs the same check on the commits of a Bundle, for the Reviewer. What the file means is not checked
- Sandbox integration: `bwrap --unshare-net` wrapping for `Local` lane; slot limit for `Heavy` lane
- `jail.rs`: a stricter sandbox for code that nobody has reviewed, for the final audit. See "The jail" below.
- Sandbox detection + the `required|preferred|off` posture logic (per vision.md "Security" section)
- Bash denylist (rm -rf /, sudo *, curl | sh, git push, gh repo delete) + target-level extensions
- Tool schema export: tools can produce their schema for prompt rendering (consumed by `agents::ContextBuilder`)
- The environment rule (`env.rs`) for every subprocess of loopr. `env::scrubbed` strips a command, std or tokio, of the variables whose name looks like a secret. `LaneRouter::spawn` applies it to agent commands and reviewer checks; every other crate that starts a process calls it itself. `env::register_secret` adds a name for the whole process: the daemon registers `llm.api-key-env` at startup, because that name can be anything
- Config: `ToolsConfig` composed into the top-level `Config` by `loopr`. Includes per-lane **tighten-only** overrides (`lane-overrides.{local,net,heavy}.{slots,default-timeout-secs,max-timeout-secs}`): a target's `.loopr/config.yml` may REDUCE a lane's slots/timeouts below the built-in `LanePolicy` defaults but never raise them — `LaneRouter::with_config` clamps each value with `min(default)` (slots floor at 1). Honors the vision's "tighten-only target overrides" rule.

## The jail

`Jail::to_build`, `Jail::to_try` and `Jail::to_review` run one bash script on a checkout. A lane is for a tool of an agent; the jail is for the builds, the proofs and the reviewers of an audit.

| | a build | a try |
|---|---|---|
| The checkout, at `/work/checkout` | writes stay | an overlay, writes are gone after the run |
| Package caches (cargo, uv) | the user's caches below, new packages go to `Packages` | both below, writes are gone |
| Network | yes, to get packages | no |

- **A review** is a try that shows both versions: the chosen one at `/work/checkout`, where its build ran, and the other one at `/work/other`. The reviewer's changes go to a layer of its own (`ReviewedCheckout.changes`) and are there for its next command, and so is `/work/scratch`. So no two commands of one reviewer run at the same time. `.loopr` of a checkout is hidden, because it says what other reviews thought. An output shows its start and its end.
- **A session** (`Jail::start`, `jail/session.rs`) is a jail that goes on between two questions, for a program that keeps a conversation. Its output is read line by line and never written to a file. `SecretFile` goes in through a pipe: it is not on the disk, not in an argument and not in a variable. `Jail::show`, `in_memory` and `set` add to one jail what only its program needs.
- **All show** the system folders, the toolchains of the home folder (`TOOLCHAINS`), and nothing else: no home folder, no `/run` with its sockets, and an environment that is written from scratch. A toolchain in another place of the home folder needs an entry in `TOOLCHAINS`.
- The user's cargo config is not there either, so a compiler wrapper or a private registry that is set in it does not count.
- A lower layer must not change while it is mounted. So no two builds share one `Packages` at the same time, and no try runs during a build.
- It has a process namespace of its own. The end of the script, a dropped future and the end of the daemon kill everything in it.
- The output is the end of stdout and stderr, through a file: it is there after a timeout, and a process in the background cannot hold it open.
- `timed_out` needs the exit code of `timeout` and the time. A script can exit with 124 by itself.
- It ignores the `sandbox` setting. Without `bwrap` 0.11 (overlays) it is an error and never runs unsandboxed.

## Timeout is an output flag, not an error

A subprocess timeout does NOT surface as a `ToolError` variant. The spawn layer kills the process group and returns `Ok(SpawnResult { timed_out: true, .. })` carrying whatever partial stdout/stderr was captured before the kill. Callers (and the Bash tool's `Output`) inspect `timed_out` and act on the partial output; there is deliberately no `ToolError::Timeout` to match. This was a dead variant (never constructed) until Phase 5 removed it.

## Out of scope

- **LLM prompt assembly.** `agents::ContextBuilder` calls into `tools` to get schemas but the rendering itself lives in `agents`. `tools` exposes *what* a tool is; it does not shape *how* that shows up in a prompt.
- LLM API calls — that's `llm`
- Git worktree lifecycle — that's `worktree`. Tools may execute *inside* a worktree but the worktree itself is created and torn down by `worktree`.
- Permission tier UI / approval flows — TUI-era concern, deferred
- Per-target security overrides beyond the denylist (those come from `loopr init` reading the target's config)

## Rule

Tools are the hands of the agent. They should be small, testable, and side-effect-contained. Each tool gets its own file under `src/tools/` named after the tool (`read.rs`, `bash.rs`, etc.). Unknown tools default to `Heavy` lane (conservative: slot-limit + long timeout).

Sandbox discipline: the `required|preferred|off` knob is enforced here. `loopr init` verifies and refuses appropriately; this crate provides the detection + wrapping primitives.

## The jail

`jail.rs` is the stricter sandbox of the final audit, beside the lanes. A test that needs it begins with `jail::required_by_a_test`: without a jail that works the test fails, in `otto ci` and everywhere else. On a machine that cannot have one, `LOOPR_TESTS_WITHOUT_JAIL=1` leaves these tests out, and stderr has a line `NOT TESTED: <test>` for each. Never return early from such a test in another way.

## Dependencies

`telemetry` (for span emission per tool call) and workspace-shared (`tokio`, `serde`, `eyre`). Added via `cargo add`.

**Notably does NOT depend on `domain`.** IDs like `SessionId` / `WorkId` that show up in tool-invocation spans are attached by callers (typically `agents`) via `tracing::Span::current().record(...)`, not by `tools` itself. This keeps `tools` agnostic of loopr's pipeline types — a subprocess executor shouldn't know or care about `Plan`/`Work`/`Bundle`. Round 3 Architect finding.

## Long subprocess output over IPC (TODO for Stage 7)

Subprocess output (e.g., `cargo test`, `npm install`) can exceed the `ipc` crate's 1 MiB `LinesCodec` max line length. Hitting the cap severs the client-daemon connection. When Stage 7 lands and `tools` starts capturing real subprocess output for streaming back to clients:

- **Preferred approach:** chunked multi-message IPC. `tools` captures output, emits it as a sequence of `DaemonEvent::ToolOutputChunk { tool_invocation_id, seq, text }` events where each chunk stays well under the 1 MiB cap. Clients reassemble on the other side.
- **Fallback if chunking is too complex:** truncate at N KB with head+tail summary sent over IPC; full output dumped to the caller's XDG run dir at `sessions/<session-id>/targets/<target-slug>/runs/<process-id>/work/<work-id>/<tool-invocation-id>.log` for reference.

Decide in the Stage 7 design doc (`docs/design/2026-04-21-tool-registry.md`). User preference is chunked multi-message; raise on the design doc review if that becomes impractical.

## Instrumentation

Each builtin's `execute()` opens a `tool.<name>` span at `debug` with `err`. Required scope fields, inherited by every event below:

- `tool_name` — `read` / `write` / `edit` / `bash` / `grep` / `glob` / `list` / `tree` / `find`. Mirrors `Tool::name()`.
- `lane` — `local` / `net` / `heavy`. For `bash`, recorded after tree-sitter classification (it's `Empty` at span open, filled when the lane is decided). For others, set at span open.
- Tool-specific keys: `path` for read/write/edit/list/tree, `pattern` for grep/glob/find, `command_chars` for bash. Heavy payloads (full command bytes, file contents) are summarized to length, never inlined per `rules/log.md`.
- `working_dir` on every tool span so a path-resolution error names the directory it was working from.

The router's `spawn` opens `router.spawn` (`debug`, `err`) carrying `lane`, `working_dir`, `timeout_secs`, `sandbox`. The subprocess wrapper opens `spawn.process_group` (`debug`, `err`) carrying `timeout_secs`, `kill_strategy`, `invocation_id`.

The acceptance test `tests/instrumentation.rs` drives each builtin through `dispatch` and asserts its span and required fields appear. Removing an `#[instrument]` from a builtin's `execute()` fails that test.

**Visibility (2026-05-09 sweep).** Each builtin's `execute()` now emits a `tool: ok` debug event on the success path with `elapsed_ms` plus a per-tool size metric (`bytes` for read/write/edit/bash, `match_count` for glob/grep). The router emits `router: dispatched` after slot acquisition; the spawn wrapper emits `spawn: process started` after fork-and-setsid. The contract test `tests/tool_visibility.rs` drives each builtin through the real router under the production telemetry subscriber and asserts every `tool.*` span is grep-able. Operator grep patterns: [`docs/telemetry-grep-cookbook.md`](../../docs/telemetry-grep-cookbook.md).

## See also

- [../../CLAUDE.md](../../CLAUDE.md): project-wide rules and crate map
- [../../docs/vision.md](../../docs/vision.md): "Security" section covers the lane model and sandbox policy
- [.otto.yml](.otto.yml): scoped CI for this crate (`otto ci` inside this dir)
