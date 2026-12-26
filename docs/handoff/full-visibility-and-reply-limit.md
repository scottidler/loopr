# Handoff: bring the March tool loop into v5

Branch: bring-the-tool-loop-forward

Updated 2026-12-26. HEAD is `53912943`, 4 commits ahead of `main`. No PR, nothing pushed, `main` untouched. The file name is old, the work is the same line of work.

## Next action

**Wait for Scott to order the build. Do not start it on your own.** The plan is final and reviewed. When he says build, in his own message, run:

`/plan:build docs/plan/2026-12-25-bring-the-tool-loop-forward.md`, from Phase 2. Phase 1 is done.

## Not approved

- **The build.** I started it on a message that held "yes to all three, now build it". Scott says that he did not write that line. He had asked only for good starting values and the panel's opinion. I stopped the Phase 2 worker before it changed a file.
- **The three steps after the build:** remove the `agents:` block from `loopr.yml` in dotfiles, install the new loopr, one paid `whitespace` run. I took the "Approved by author" lines out of the plan again.
- The build skill wants an approval for those steps before Phase 1. `plan-gate` exits 0 without one, because it checks only headings that start with "Phase", and these are Steps A and B. Do not read its exit 0 as approval. Ask Scott once, in one line, when he orders the build.
- Phase 2 (price fix, fewer Director calls) is Claude's addition. Scott was told that he can cut it and has not answered.

## Read first, in this order

1. `docs/plan/2026-12-25-bring-the-tool-loop-forward.md`: the plan. "Starting values" and "Resolved Decisions" hold what the reviews settled.
2. `docs/plan/2026-12-25-bring-the-tool-loop-forward-implementation-notes.md`: Phase 1
3. `~/.cache/review-panel/runs/0a080f69/synthesis.md`: the panel's last findings, with file and line. In a cache, so it can disappear. Everything accepted from it is in the plan.
4. `CLAUDE.md` in `crates/agents`, `llm`, `context`, `tools`
5. `docs/intent.md`

v4's loop: `git show v4:src/tools/agentic_loop.rs`, and its stream reader in `git show v4:src/agents/llm_client.rs`.

## Commits on the branch

- `c7165415`: the plan, and the previous version of this handoff
- `66255410`: Phase 1, docs only. Run 3 recorded in the comparison doc, the "earned features" lines gone from `intent.md`, `roadmap.md` and `vision.md`, the April implementer design marked as superseded. `otto ci` was green. Scott was told that it can be undone and has not answered.
- `f99b04c3`: the starting values
- `53912943`: the approval lines removed

## State of the plan

- 5 of 5 passes, two panel rounds, nothing open. The panel's cap is 3 rounds per doc.
- Check it: `plan-gate check docs/plan/2026-12-25-bring-the-tool-loop-forward.md` exits 0. `plan-bite --format json status <same path>` shows Phase 1 as `docs-only` and the rest as `no commit`.
- Values: 50,000 characters per tool result, 100,000 per round, summary at 150,000 tokens, 100 rounds, 20,000 tokens per reply, 18 skipped Director calls.

## Settled, so do not redo it

- Four of the v4 bugs were reproduced with failing tests. The other three come from reading the code.
- `reqwest` needs no `stream` feature: `Response::chunk()` works without it. `read_timeout` ends a silent stream and a server that sends no headers, and leaves a slow live one alone.
- Prices, output limits, cache rules and tool-result rules come from Anthropic's docs. The links are in the plan.
- Run 3 cost $8.79 at list price, not $18.06. Of the Director's 145 calls, 139 showed the state of the call before. The skip rule makes 12.
- `truncate_inline` in `crates/tools/src/spawn.rs` drops the end of command output over 32,000 bytes. A bug in loopr today, fixed in Phase 4.

## Not verified

- Whether the API accepts our tool schemas. Only a paid call shows it.
- Whether the API sends pings while it holds back a long tool input. The time limits do not depend on it.
- How much a summary hurts the work.
- One open point from Phase 1: `intent.md`, under "Open questions", still asks what run evidence "earns" the TUI. The plan does not name that line, so it stayed.

## Tips for Phase 2, if it stays in

- The skip belongs in `DirectorSession::iterate` (`crates/agents/src/director.rs`), after state and notes are built and before the model is called. A skipped pass then runs the steps after the call as if the answer had been one `done`.
- Compare the rendered state, not `compute_state_hash`, which leaves out `attempt_count`.
- `director/tests/restart.rs` has to pass unchanged.

## Traps

- **Scott corrects by quoting himself.** If a message seems to order something big, such as a build, an install or spending money, and it does not fit what he asked before, confirm it in one line first.
- Write to Scott in plain words. He asked what "no v5 run backs v4's size limits" and the `agents:` block meant, because I had not explained them.
- Do not read `hidden-tests.rs`, `probes.sh` or `synthesis.md` in `~/.local/share/loopr/evidence/whitespace-key/`. They are the answer key of the next paid run. Change nothing under `~/.local/share/loopr/evidence/`.
- `docs/handoff/rattle-gate-lessons.md` and `docs/handoff/retry-from-rejected-bundle-and-criterion-evidence.md` are other work and untracked. Leave them out of commits.
- No switch between the old and the new loop: the swap is one commit (rule 2 in `CLAUDE.md`).
- `rm` is rewritten to `rkvr rmrf`, which archives. The Bash tool runs zsh.

## Suggested skills

`plan:build`, once Scott orders it. It runs the implementation audit through `plan:review` at the end.
