# Planning Doc: The implementer sees the files that it reads

**Author:** Scott A. Idler (drafted with Claude)
**Date:** 2026-12-25
**Status:** Implemented
**Review Passes Completed:** 5/5 (+ one panel round, all findings dispositioned)
**Crates touched:** context, agents, loopr, tools

## Summary

Loopr cuts everything that one implementer turn returned to 4,000 characters before the next turn sees it. On the first run against one of my own repos the agent read the same files for 60 turns and never wrote a line. This doc replaces the hardcoded cut with two settings, shares the space between results, keeps earlier reads visible, and says so when something is cut. It also fixes the user config file that loopr skips today.

Guide: `docs/intent.md`. "Is it the smallest change that a failing run asked for?"

## Problem Statement

### Background

Run `whitespace-run-20261225-141650`, $4.77, Plan stalled. The full trace is in `docs/plan/2026-12-25-whitespace-comparison-run.md`, section Result.

- 60 turns in 3 attempts: 250 `read` calls, 5 `bash` calls, no `write`, no `edit`.
- A typical turn returned 47,558 characters: `src/walker.rs` 14,597, `src/config.rs` 21,009, `src/lib.rs` 10,950, `Cargo.toml` 1,002.
- The next turn showed lines 1 to 83 of 330 of `walker.rs`, and nothing of the other three.
- `python-api` had the same cut in 41 of its 88 implementer turns, over two runs. Its files are small enough that it finished anyway.

How big reads are in my repos: 2,061 Rust, Python and TypeScript files in 12 repos, measured as the `read` tool returns them (JSON, line numbers, first 500 lines).

- median 9,761 | p75 19,887 | p90 24,342 | largest 35,136
- 80% are over 4,000 characters. 20% are over 500 lines, so the `read` tool already returns them in pages.

### Problem

1. **The cut is on the wrong thing.** `run_implementer` joins all output of a turn into one string and keeps the first 4,000 bytes (`ITERATION_SUMMARY_CAP`). The field is called `actions_summary`, but it holds raw file contents, and it is the only way that they reach the agent.
2. **The first result pushes out the rest.** The cut is made from the end of the joined string.
3. **Nothing says which call produced which output.** The history holds outputs, not the path that was read. A `read` result does not name its file.
4. **The prompt forbids the way out.** `implementer/system.pmt` says "1 iteration max" for reading, "Do NOT loop back to earlier steps", "Do NOT re-read files" and "Reading a file you already read is not progress". It never says that output can be cut, or how to get the rest.
5. **It is a constant.** The number 4,000 dates from `docs/design/2026-04-21-implementer.md`, with no reason given. No config file can change it.
6. **A user setting would be ignored anyway.** `~/.config/loopr/loopr.yml` holds keys of an older loopr (`debug`, `auto_start_implementer`, `worker_pool_size`). `Config::load` skips the whole file. The only trace is a warning in the daemon log. `loopr daemon start` prints "daemon started".

### Goals

- What the agent read in the last turn is in front of it, for a normal set of files.
- A file read some turns ago stays visible while there is room and it has not changed.
- When something is cut or left out, the agent is told what, and how to get it.
- The sizes are settings, in the user file or in the target's `.loopr/config.yml`.
- A skipped user config is visible on the terminal.

### Non-Goals

Excluded:

- The Director's, reviewer's and researcher's histories. They have their own limits, and no run failed on them.
- The size of the brief, the goal, or anything else that is not tool output.

Parked:

- **Caching the history in the prompt.** Only the system prompt is cached today, so every turn pays for the history again. Trigger: a completed Work where the implementer's input is more than half of its cost.
- **Showing the text of a file that the agent just wrote.** Trigger: a run where the agent reads back a file that it wrote, more than once per Work.
- **Read output as plain text instead of JSON.** It would save about a quarter. Trigger: a run where results are cut at the default sizes.
- **Noticing repeated turns** and **blind retries.** Already parked in the comparison-run doc, with their trigger.

## Proposed Solution

### Overview

```text
turn N returns results  ->  each stored with a label ("read src/walker.rs")
prompt for turn N+1:
  latest turn     all results, up to latest-turn-chars, shared fairly
  older turns     whole results, newest first, up to older-turns-chars
  the rest        one line each: what ran, how big, "run it again if you need it"
```

Two settings under `agents.implementer`:

```yaml
agents:
  implementer:
    latest-turn-chars: 100000   # output of the last turn
    older-turns-chars: 100000   # output of all turns before it, together
```

### Why these numbers

- 100,000 for the last turn is twice the largest turn of the failed run (50,088), and holds five p75 files.
- In that run, 4,000 characters of history cost 1,333 tokens: 3 characters per token. Both settings full is about 67,000 tokens per turn. The model's window is at least 200,000.
- At Sonnet's $3 per million input tokens, a full history costs $0.20 per turn, so at most about $4 for an attempt of 20 turns. The failed attempts cost $1.05 each. That is history input alone. `budgets.per-work-cost-usd` and `per-run-cost-usd` limit it where they are set. Both are unlimited by default, and the comparison run sets the second.

### Data Model

`crates/context/src/lib.rs`. `TurnRecord` replaces `IterationSummary`. The constant goes away.

```rust
pub struct TurnRecord {
    pub iteration: u32,
    /// Short harness text: commits, dropped action arrays. Never cut. The text
    /// of a failed action is a result, because it can be long.
    pub notes: Vec<String>,
    pub results: Vec<ToolResult>,
}

pub struct ToolResult {
    /// One line, escaped: "read src/walker.rs", "bash cargo test". At most 200
    /// characters.
    pub label: String,
    /// Equal for two calls that ask for the same thing. For a `read`: path,
    /// offset and limit, with the tool's defaults (0 and 500) filled in.
    pub call: String,
    /// False for an error and for a command that timed out.
    pub succeeded: bool,
    pub output: String,
    /// Length before any cut at recording time, for the marker.
    pub original_chars: usize,
    /// Set for a successful `read`.
    pub read: Option<FileRead>,
}

pub struct FileRead {
    /// Relative to the worktree, symlinks and `..` resolved on disk.
    pub path: String,
    /// Lines of the file in the output.
    pub lines: usize,
    /// The file no longer holds what was read.
    pub changed: bool,
}

pub struct HistoryLimits { pub latest_turn_chars: usize, pub older_turns_chars: usize }
```

`ContextBuilder::build_for_implementer` takes `limits: HistoryLimits`.

What fills `changed`: `TurnLog` in `agents` hashes the file right after a successful `read`. It compares the hash with the disk before each prompt and before each correction request. Different, gone or unreadable means changed. `context` does no disk access.

- This covers `write`, `edit`, `bash`, commit hooks, symlinks, files that git ignores, files outside the scope, and a Work with no scope.
- A file whose content is back to what was read is not changed.
- **Limit:** text that came from a command, such as `cat`, is not checked. The system prompt says to use `read`.

### The rules for what is shown

All in `context`, in a new module `implementer/history.rs`, as one pure function over the turns and the limits. `context` already owns token budgeting (`crates/context/CLAUDE.md`).

1. **A read of a file that changed later loses its body.** Its label stays: "read src/walker.rs (iteration N: changed after this read, read it again if you need it)", where N is the iteration of the read. This holds inside one turn too. A correction request repeats the prompt of its turn, so its "action failed" message names the files whose text above is old by then. `write` replaces a whole file without a check, so a write made from an old copy would silently undo the edit in between.
2. **Latest turn.** If the results fit, show them whole. If not, share the space: results smaller than an equal share stay whole, and what they leave over is split among the bigger ones.
3. **A cut result loses its middle**, not its end. Test failures are at the end of an output. So are `lines_total` and `truncated` of a `read`, which the agent never saw in the failed run. The cut is on a character boundary: a tool result is JSON, so a file's content is one long line in it. The marker says how many characters are missing, and for a `read` of more than one line it says to use `offset` and `limit`. `read` cannot show part of a line, so for one line it says to use a command. The line numbers on both sides of the marker show which lines.
4. **Older turns.** Walk the results from newest to oldest. Show a result whole when it fits in what is left of `older-turns-chars`. Otherwise show its label and size only, and go on to the next one. Never show half of an older result. At most 50 such labels are listed, newest first, then a count. A turn with no results, for example after a reply that could not be parsed, does not push anything out: the reads of the turn before it are older results and stay while they fit.
5. **The same call counts once.** An older result becomes a label when a later one with the same `call` succeeded and is shown whole. If the later one failed, timed out or was cut, the older one keeps its place. This covers repeated reads and repeated test runs, which would otherwise push the files out: `bash` keeps up to 32,000 bytes per stream.
6. **Results are fenced** with `dynamic_fence`, because they hold headings and code fences.

### Prompts

`implementer/system.pmt`. It stays byte-stable, so the numbers do not appear in it. All four bans on reading get the same rule in one place, so that no contradiction stays:

- Read every file that you need in one turn. The next turn shows the output under Prior Iterations.
- Do not read a file again while its full output is shown there. Read it again when its output is no longer shown, or when it changed.
- After an `edit`, put a `read` of the file in the same action list if you still need its text.
- Use `read`, not `cat`, to look at a file, because only the output of `read` is checked for later changes.
- A result can be incomplete in two ways: it has a cut marker, or a `read` says `"truncated": true`, because `read` returns 500 lines by default. In both cases read the missing lines with `offset` and `limit`. `offset` is the number of lines to skip, so `offset: 500` starts at line 501. Do not repeat the same call.

`implementer/user.pmt` renders notes, then each result as its label and fenced output.

### Transcript and telemetry

- The transcript keeps what it has today: the uncut output of each action, in order. `write_implementer_transcript` gets it from a separate list, not from the history.
- The transcript cuts the user prompt, so it cannot show what the agent saw. `build_for_implementer` therefore records on its span, and logs once per turn at `info`: results shown whole, cut, and left out, and the characters of history.

### Config

- `ImplementerConfig` gains `latest_turn_chars` and `older_turns_chars`. Both work in `~/.config/loopr/loopr.yml`, in `.loopr/config.yml`, and as `LOOPR_AGENTS__IMPLEMENTER__LATEST_TURN_CHARS`.
- `ImplementerConfig::validate` rejects `latest-turn-chars` below 4,000. `build_context` already calls it, so a bad value stops the daemon and names the key. `older-turns-chars: 0` is allowed and means labels only.
- `loopr init` documents both in its config template.
- **A skipped user config is announced.** Whoever starts the daemon prints one line on stderr with the path and the reason. That is `ensure_daemon` (used by `daemon start`, `plan create` and other client commands) and the foreground branch in `lib.rs`. The daemon itself cannot: its output goes to `/dev/null`. Its log keeps the warning. The file is still skipped, not fatal: that was decided in `config.rs`, because the path is shared with older versions.

### Implementation Plan

#### Phase 1: The history keeps what the agent read
**Model:** opus
- `TurnRecord`, `ToolResult`, `FileUse`, `HistoryLimits` in `context`; `implementer/history.rs` with the rules above; both prompt files.
- `run_implementer` records a labelled result per action through one function, used by the main path and the corrected-action path. `dispatch_observed` returns whether in-scope files changed. Today it computes that and keeps it. Paths are made relative to the worktree, and `./` is removed, because the agent uses all three forms (`src/a.rs`, `./src/a.rs`, the full path). A stored output is cut to the larger of the two limits when it is recorded, so that a huge one does not stay in memory.
- `ImplementerConfig` gains both fields with their defaults, and `validate`.
- Remove `ITERATION_SUMMARY_CAP`, both uses, and `iteration_summary_capped_at_4000_chars`. Keep `drop_note_survives_summary_cap_in_next_prompt` in meaning: the note is shown when a result is cut.
- Update `crates/context/CLAUDE.md` and `crates/agents/CLAUDE.md`.
- Tests in `crates/agents/src/implementer/tests.rs`, through `run_implementer`. The tools read and edit files in the worktree, because `FakeTools` only answers "ok". Each file has a different marker at its start, middle and end, and the prompt must hold each body whole, under its own label:
  - `large_reads_reach_the_next_turn`: four results with the sizes of the failed run (14,597, 21,009, 10,950, 1,002). Fails today.
  - `large_reads_over_the_old_turn_size`: the same with a turn of about 90,000 characters. Fails today, and also with the constant raised to 50,000.
  - `large_reads_lead_to_an_edit`: a fake model that builds its `edit` from the middle marker of the second file, and otherwise reads the same files again. The test asserts the changed file. Fails today at the turn limit, like the run did.
  - `large_reads_survive_a_small_turn`: read, then a small `bash` turn. The third prompt still holds the bodies. Fails today.
  - a failed read that is corrected is recorded once, as a success; a corrected `bash` change drops the old reads
  - a limit of 5,000 in the config changes the next prompt
- Tests in `crates/context/src/implementer/history/tests.rs`, one per rule, each with a case that must not trigger:
  - a read before a change is a label, in an older turn and in the same turn; a read after it is whole; a failed `edit` changes nothing
  - fair share: one huge result does not remove a small one, whatever their order
  - a cut result keeps its start and end and has the marker with the original length; a result at the exact limit has none
  - the older budget: newest kept, oldest reduced to a label, and the total never over the limit
  - the same call twice: the older is a label. When the later one was cut, or failed, the older stays whole. The same path with another offset appears twice. No offset equals offset 0, limit 500
  - multi-byte text is cut without a panic
  - `older_turns_chars: 0` gives labels only; 60 left-out results give 50 labels and a count
- **Success criteria:**
  - `cargo test -p agents large_reads` runs four tests and passes.
  - `rg -c ITERATION_SUMMARY_CAP crates` prints nothing.
  - `otto ci` exits 0.

#### Phase 2: The settings and the visible warning
**Model:** sonnet
- The `loopr init` template documents both keys.
- `ensure_daemon` and the foreground branch print the skip reason, before the fork. `config.rs` gets one function that finds the reason, and both the daemon's warning and this message use it.
- Tests: both keys from the user layer; the target file wins over the user file; a value of 100 is refused; a skipped user file yields the message; a valid or a missing one yields none.
- **Success criteria:**
  - `cargo test -p loopr user_config` passes, with at least five tests.
  - With the old user config in place, `loopr daemon start` prints its path on stderr.

### After the build

Two steps for the session that owns this doc. They have no code, and they run after the implementation audit.

#### Step A: Install, and clean up the user config
It writes outside this repo.
- `cargo install --path crates/loopr --locked` from `main`.
Approved by author: replace and commit `HOME/.config/loopr/loopr.yml` in `scottidler/dotfiles` (2026-12-25)
- On the author's yes: replace the content of `HOME/.config/loopr/loopr.yml` in `scottidler/dotfiles` with the two settings and their comments, and commit it there. The file is a symlink target, so it is live at once. Its uncommitted neighbours in that repo are not touched.
- **Success criteria:**
  - `loopr daemon start` in a scratch repo prints no skip message, and the daemon's `events.log` holds no "XDG user config is not valid".

#### Step B: Run the comparison again
Approved by author: one paid `whitespace` run, capped at $20, once the fix is installed (2026-12-25)
- On the author's yes: one paid run as in `docs/plan/2026-12-25-whitespace-comparison-run.md`, Phases 1 to 4: a fresh run directory, the checksums and the jail check first, then the same goal, key, rules and $18 stop. The jail hides the home folder, so the run uses the defaults.
- **Success criteria:**
  - The fix works: the diff of the run's branches against the base is not empty. Searching the transcript for "write" proves nothing, because the system prompt's example matches in every turn.
  - The result is recorded in the comparison doc under the same rules, whatever it is.

## Acceptance Criteria

- [x] `cargo test -p agents large_reads` runs four tests and passes.
  - Observed on main: `cargo test -p agents large_reads` gives `0 passed; 0 failed; 310 filtered out`. Phase 1 adds them.
- [x] `rg -c ITERATION_SUMMARY_CAP crates` prints nothing.
  - Observed on main: 4 files, 9 matching lines.
- [x] With a user config that loopr cannot use, `loopr daemon start` prints its path on stderr and still starts.
  - Observed on main: prints only `daemon started`, exit 0. The reason is in `events.log`, one line.
- [x] A target config with `agents.implementer.latest-turn-chars: 100000` starts the daemon, and one with `100` does not and names the key.
  - Observed on main: with `100000` the daemon does not start, because the key is unknown.
- [ ] In the rerun, `git diff --stat main` of at least one Work branch in the run directory is not empty.
  - Observed on main: `git diff --stat main` is empty for all three attempts of the failed run. Needs the run of Step B.
  - Observed after Step B, 2026-12-25: **not met as written.** All branches equal the base. The cause that this doc fixes is gone: every turn showed its files whole, and attempt 3 made 5 edits in 3 files. The edits were lost, because a reply over 8,192 output tokens ends an attempt. That is a different defect. See "Result of the second run" in the comparison doc.

## Resolved Decisions

- 2026-12-25 (Scott): the limit becomes a setting, and the user config gets cleaned up.
- 2026-12-25 (Claude): `older-turns-chars` is a total of 100,000 for all older turns. The first sketch had 4,000 for each older turn. That brings the bug back one turn later: read in turn 1, run a command in turn 2, and in turn 3 the files are gone.
- 2026-12-25 (Claude): drop whole older results instead of trimming each. Half a file invites the agent to edit text that it cannot see.
- 2026-12-25 (Claude, panel): an old read of a changed file loses its body. The draft kept it with a mark. Both seats objected: `write` has no version check, so a write from the old copy undoes an edit without an error. The cost is one `read`, in the same action list as the edit.
- 2026-12-25 (Claude, panel): an older result gives way to a later same call only when the later one succeeded and is shown whole. The draft could hide the only complete copy.
- 2026-12-25 (Claude, panel): the tests check whole bodies and an edit in a file. The first three passed with the constant raised to 50,000.
- 2026-12-25 (Claude, panel): the visible warning for a skipped config stays. The Architect called it out of scope, the Staff Engineer backed it. A setting that is ignored without a word defeats the setting that Scott asked for, and `docs/intent.md` rule 4 is to keep failures visible.
- 2026-12-25 (Claude, during the build): the install and the rerun were numbered as Phases 3 and 4. They are Steps A and B now, because they have no code to build or prove. Their content and approvals did not change. The two build commits say "of 4".
- 2026-12-25 (Claude, audit): a hash of each file that was read replaced the inferred changes. The first build recorded what each action changed, and for `bash` it guessed from one digest over the files in scope. The audit found four ways past that: files that git ignores or that are out of scope, symlinks, commit hooks, and a correction request that still showed the old text, after which a corrected `write` undid an edit. The hash asks the disk, so it does not matter what changed the file. The Phase 1 bullets below "Implementation Plan" describe the first build.
- 2026-12-25 (Claude, panel): no hard check against the model's window, and no written rollback. The margin is a factor of three, and the old binary is one `cargo install` away.

## Alternatives Considered

### Alternative 1: Raise the constant to 40,000
- **Pros:** one line.
- **Cons:** the typical turn of the failed run was 47,558, so `lib.rs` would lose 60% and `Cargo.toml` would be gone. It applies to each of up to 20 turns, so the history can reach 800,000 characters, about 267,000 tokens, which is over the model's window. Still not a setting.
- **Why not chosen:** too small for one turn and too large for twenty.

### Alternative 2: One total for the whole history
- **Pros:** one setting.
- **Cons:** the last turn and older turns need different treatment: the last must show something of every result, older ones are kept whole or not at all.
- **Why not chosen:** two settings say what they do.

### Alternative 3: Put the Work's allowed files in the prompt on every turn
- **Pros:** always current, no reads needed.
- **Cons:** the files that an agent must read go beyond the ones that it may change. New files do not exist yet. Pays for all of them on every turn.
- **Why not chosen:** it covers part of the problem, at a fixed cost.

### Alternative 4: Keep the conversation as messages instead of a fresh prompt
- **Pros:** how most agents work, and the history could be cached.
- **Cons:** `docs/intent.md` requires a fresh context per turn. It also needs a limit, so it does not remove this problem.
- **Why not chosen:** a change of paradigm for a bug in a limit.

## Technical Considerations

### Dependencies

None added. `context` does not gain a dependency on `agents`: the turn types live in `context`, as `IterationSummary` did.

### Blast Radius

- This repo: four crates. `context`, `agents` and `loopr` belong together, because the type crosses the seam between `context` and `agents`, and the setting is composed in `loopr`. In `tools`, only the default limit of `read` becomes public.
- `scottidler/dotfiles`: one file, after the install. The order matters little: an older loopr skips the new file as it skips the old one.
- `loopr init` copies the prompts into a target and keeps existing copies. An old `user.pmt` names a field that is gone. The loader is strict, so rendering should fail from turn 2 on, with an error (from reading the loader, not run). No such copy was found under `~/repos` or in the evidence folder, so there is nothing to migrate.

### Performance

- Input tokens per turn rise, up to the numbers above. Fewer turns should be wasted. The rerun reports cost per turn next to the $1.05 per attempt.

### Security

- More text from the target repo is shown per turn. It is fenced, and the system prompt already treats it as data.

### Testing Strategy

- The `large_reads` tests go through `run_implementer` with the sizes of the failed run.
- Each rule has a test that fails when the rule is removed. `plan-bite` proves it per phase.
- The rerun is the test with a model.

### Rollout Plan

- Commit to `main`, `cargo install`, then the dotfiles file, then the rerun. No release.

## Risks and Mitigations

| Risk | Likelihood | Impact | Mitigation |
|---|---|---|---|
| The agent sees the files and still does not write | Low | High | The rerun shows it. The comparison doc's rules then name the next step |
| Some output is denser than 3 characters per token, and a full history overflows the window | Low | Med | 67,000 of 200,000 tokens leaves a factor of three |
| The agent writes from an old copy | Low | High | Rule 1 removes old copies, and a correction request names them. Text from a command is not checked, and the prompt says so |
| Dropped reads cost extra turns after every edit | Med | Low | The prompt says to put the read in the same action list as the edit |
| A model reads more because more is shown, and cost rises | Med | Med | The run cap in the rerun; cost per turn is reported there |

## Open Questions

None.

## References

- `docs/plan/2026-12-25-whitespace-comparison-run.md`: the failed run
- `docs/design/2026-04-21-implementer.md`: where the 4,000 comes from
- `crates/agents/src/implementer.rs`, `crates/context/src/implementer.rs`, `crates/loopr/src/config.rs`
