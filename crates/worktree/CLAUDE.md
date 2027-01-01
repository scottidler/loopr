# worktree

Flat-interior per-attempt git worktree lifecycle. Infrastructure-only: primitives, not orchestration.

Every Work attempt gets a fresh worktree at `<target>/.loopr/worktrees/<work-id>-<attempt>/` on branch `loopr/wk-<work-id>-<attempt>`. The number is the Work's `attempt_count`, and there is no second one. When the names are taken, `Worktree::create` fails, and so does that attempt. No branch reuse across attempts; no rebase-on-retry. A retry can carry the rejected diff over as uncommitted changes (`Worktree::carry`); which retries do is the caller's decision.

## In scope

- `Worktree` RAII handle: owns `path` / `branch` / `work_id` / `attempt` / `repo_path` / `consumed`. `Drop` is a crash safety net; routine cleanup is explicit `.cleanup()` inside `tokio::task::spawn_blocking` (sync `git worktree remove` must not starve the tokio executor).
- `Worktree::create(repo_path, worktree_root, work_id, attempt, sha)`: provisions the worktree + branch; caller passes a pre-resolved base SHA (D10: resolved in repo context, never inside the worktree).
- `Worktree::carry(&mut self, rejected_base, rejected_head) -> Result<CarryOutcome, WorktreeError>`: applies a rejected attempt's diff to a fresh worktree as unstaged changes. HEAD never moves. Call it right after `create`: every outcome except `Carried` resets the tree to the base.
  - Outcomes: `Carried { paths }`, `Conflict { paths }`, `AlreadyOnBase`, `BaseRolledBack`.
  - `Err(NotClean { .. })`: the tree is not equal to the base. Never start an implementer in it.
  - Any other `Err`: the work could not be restored, and the tree is clean.
  - The commands override `merge.ff`, the target's hooks and rerere, so a user's git config cannot break a carry or leave traces in the target.
- `Worktree::carried_paths(&self)`: what `carry` brought, repo-relative and unquoted. Empty when nothing was carried.
- `Worktree::cleanup(self)` — removes the worktree, **keeps the branch** (integrator merges it later).
- `worktree::delete_branch(repo_path, branch)` — integrator calls this after a Tick publishes; idempotent.
- `worktree::list(repo_path, worktree_root)` — parses `git worktree list --porcelain`, filtered to paths under `worktree_root`.
- `worktree::cleanup_at(repo_path, path)` — free function for reconcile when no handle exists.
- `review_checkout`, `remove_review_checkout(s)` (`review.rs`): the detached `<work-id>-<attempt>-review` that a review makes when the worktree of the attempt is gone. `list` does not show it.
- `worktree::parse_branch(branch) -> Option<(WorkId, u32)>`: strict parser for `loopr/wk-<work-id>-<attempt>`. `attempt_number(branch)` is its second half.
- `is_current_attempt(work, bundle)`: whether the Bundle is from the attempt that the Work is on, and that attempt has not ended. `newest_bundle(bundles)`: the one of the highest attempt.
- `worktree::ensure_loopr_excludes(repo_path)` — idempotent append to `.git/info/exclude` with `# loopr-managed` marker. The records (`.loopr/taskstore/`) are among the patterns. It also hides `.taskstore/.gitignore` and `.taskstore/.version`, which the hooks that an older `loopr init` installed made in every new worktree, so that no `git status` takes them for the agent's.
- `worktree::records_ignored(repo_path)`: whether git ignores the records, because a `!` line in the target's `.gitignore` wins over the exclude file. Git says no for tracked files, so ask `records_in_git` first.
- `worktree::records_in_git(repo_path, revs)` and `records_in_change(repo_path, branch, rev)` (`records.rs`): where git has the records, or a file, a link or a submodule in the place of `.loopr` or `.loopr/taskstore`, as an `InGit`: what it is (`GitHas`) and where (`RecordsPlace`). Git deletes a whole ignored folder to write such an entry. Never ask git for `.loopr/taskstore` alone: an entry at `.loopr` gives an empty answer there. A Bundle is judged by what it adds or changes, and not by its tree. `InGit::explain` is the message to the user, and a test runs the commands in it. Records that are staged and in no commit are `RecordsPlace::Staged`, because there is nothing to commit after they are taken out. A git command that fails is an error, never a no.
- `worktree::remove_taskstore_setup(repo_path)` (`setup.rs`): takes away the hooks, the `.gitattributes` line and the merge section that an older `loopr init` installed with `taskstore`. It removes a file that is ours as a whole, or our text at its end, and names everything else in the `SetupReport`. A `.gitattributes` that is staged and not committed stays too, as `KeptReason::Staged`: the user staged it, and a merge refuses such a tree until he commits it or takes it out of the index.
- `WorktreeConfig { cleanup_policy }` + `AttemptCleanupPolicy` enum (`Immediate` / `OnWorkTerminal` / `OnRunEnd` / `Never`; default `OnWorkTerminal`). Composed into top-level `Config` by `loopr`.
- Internal git invocations via `std::process::Command` directly; they do NOT go through the lanes of the `tools` crate (infrastructure, not an LLM-facing tool). From `tools` this crate takes `env::scrubbed` and nothing else: `git worktree add` runs the target's `post-checkout` hook, whose stderr ends up in the error.

## Out of scope

- **Crash-recovery reconciliation.** Lives in the `loopr` binary (`loopr::daemon::startup::reconcile`) because it joins git state with TaskStore + `Work`-FSM mutations + live-session map. `worktree` exposes the primitives; `loopr` orchestrates.
- **No registry file.** Git's own worktree registry (`git worktree list --porcelain`) + the `loopr/wk-*` branch prefix + TaskStore is a complete, race-free reconcile path. The vision's prior `.loopr/worktree-registry.jsonl` was redundant state with its own locking / corruption surface.
- **No sibling-path layout.** Vision's prior `<target-parent>/<target-name>-work-<work-id>/` broke deployment (CI, containers, read-only parent mounts, atomic-cleanup) without adding value beyond what `ensure_loopr_excludes` already covers.
- **No `Worktree::refresh` (rebase onto new tick).** v4's API dropped: a retry spawns a new worktree at the current tip of the Plan's branch, with the next number.
- Tool execution inside the worktree — that's `tools`. Tools receive a worktree handle and run commands inside it.
- LLM calls — that's `llm`.
- Branch naming conventions beyond `loopr/wk-<work-id>-<attempt>`. Plan integration branches (`loopr/plan-<plan-id>`) are owned by `integrator`.
- Push/pull operations — loopr's push policy is "never" (see `docs/vision.md` "Git Posture").

## Rule

`Drop` is a safety net, not the routine cleanup mechanism. The Reactor in `loopr` dictates *when* to clean based on `AttemptCleanupPolicy` and executes `.cleanup()` inside `tokio::task::spawn_blocking`. The Round 1 Architect finding — "Drop guards do not execute on SIGTERM, SIGKILL, or power loss" — is addressed by `loopr::daemon::startup::reconcile`, which runs ONCE at daemon startup before the IPC listener accepts.

Design doc: [`docs/design/2026-04-21-worktree-lifecycle.md`](../../docs/design/2026-04-21-worktree-lifecycle.md) (cross-cutting; lives at repo root because it also touches the `loopr` binary).

## Dependencies

`domain` (for `WorkId`), `telemetry` (for span emission), `tools` (for the environment rule), workspace-shared (`serde`, `thiserror`, `clap`, `tracing`). Added via `cargo add`.

## Instrumentation

`Worktree::create` opens `worktree.create` at `info` with `err`. `work_id`, `repo_path`, `worktree_root`, `base_sha`, `attempt` set at span open; `branch` filled via `Span::current().record()` once the worktree exists.

`Worktree::cleanup` opens `worktree.cleanup` at `info` with `err` carrying `work_id`, `branch`, `worktree_path`, `attempt`. The free functions `worktree::list`, `worktree::cleanup_at`, `worktree::resolve_sha`, `worktree::ensure_loopr_excludes` each open spans at `info`/`debug` with their own scope keys; `list` also records `count` post-parse.

`Worktree::carry` opens `worktree.carry` at `info` with `work_id`, `branch`, `attempt`, `base_sha`, `rejected_base`, `rejected_head`; `outcome` and `paths` (a count) are filled at the end, and an `info!("worktree: carry")` repeats them. It carries NO `err` clause: a carry that fails on a clean tree is a `warn!` and the attempt goes on, and only `NotClean` is an `error!`.

Internal git wrappers (`ops::try_create`, `ops::remove_worktree`, `ops::prune`, `ops::resolve_sha`, `ops::list_porcelain`) open `worktree.ops.<op>` at `debug` with `err`. The pre-existing `Worktree::Drop` `tracing::warn!` stays as the safety-net signal.

**`delete_branch` is the one exception (caller owns severity).** Both layers -
public `worktree::delete_branch` (`info`) and internal `ops::delete_branch`
(`debug`) - carry NO `err` clause: whether a git-command failure is worth
ERROR is caller-decided (the integrator and `loopr`'s reap treat it as
best-effort and log their own WARN; startup's crash-recovery join treats it
as fatal and propagates loud). A blanket `err` on both layers used to fire
ERROR twice per tolerated failure before the caller's own WARN - the same
ERROR-hygiene defect Phase 5 fixed one layer up in `store` (see
`docs/design/2026-07-12-failure-paths-recovery-chain.md`). The Finding-12
guard in `delete_branch` (refusing a non-`loopr/` branch) stays loud: it's a
caller bug, not a tolerated race, so it hand-logs `error!` before returning
`InvalidBranchName`.

Acceptance test: `tests/instrumentation.rs::worktree_smoke_spans_create_then_cleanup` creates and cleans up a real worktree, asserts both span names and the `attempt` + `branch` fields.

**Visibility (2026-05-09 sweep).** `Worktree::create` emits a post-allocation `info!("worktree: allocated", attempt, branch, base_sha, worktree_path)`; each `ops::*` helper emits a `debug!` on its success path. The contract test `tests/worktree_visibility.rs` drives a real create against a tempdir git repo under the production telemetry subscriber and asserts the documented spans surface their required fields. Operator grep patterns: [`docs/telemetry-grep-cookbook.md`](../../docs/telemetry-grep-cookbook.md).

## See also

- [../../CLAUDE.md](../../CLAUDE.md): project-wide rules and crate map
- [../../docs/vision.md](../../docs/vision.md): "worktree" crate contract (amended 2026-04-21, a1/a2/a3/a4/a5, and 2026-12-25, a9)
- [../../docs/design/2026-04-21-worktree-lifecycle.md](../../docs/design/2026-04-21-worktree-lifecycle.md): this crate's Stage 7 design doc
- [.otto.yml](.otto.yml): scoped CI for this crate (`otto ci` inside this dir)
